//! What mpv says over its JSON IPC socket.

use serde_json::Value;

use crate::player::Shared;
use crate::station;

#[derive(Debug, PartialEq)]
pub enum Change {
    /// The stream's ICY title, or that it has none.
    Title(Option<String>),
    Audible,
    Silent,
}

/// mpv's answer to a subscription is an event with the current value, so this
/// is all that ever has to be asked.
const SUBSCRIBE: &str = concat!(
    r#"{"command":["observe_property",1,"metadata"]}"#,
    "\n",
    r#"{"command":["observe_property",2,"core-idle"]}"#,
    "\n",
);

/// A line mpv sent, if it is about something observed above.
fn parse(line: &str) -> Option<Change> {
    let event: Value = serde_json::from_str(line).ok()?;
    if event["event"] != "property-change" {
        return None;
    }
    match event["name"].as_str()? {
        "metadata" => Some(Change::Title(title(&event["data"]))),
        "core-idle" => match event["data"].as_bool() {
            Some(false) => Some(Change::Audible),
            _ => Some(Change::Silent),
        },
        _ => None,
    }
}

fn title(metadata: &Value) -> Option<String> {
    let tags = metadata.as_object()?;
    let (_, value) = tags
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("icy-title"))?;
    station::clean(value.as_str()?)
}

#[cfg(unix)]
mod link {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::thread::{self, JoinHandle};

    /// An open conversation with one mpv. Dropping it waits until nothing
    /// more can reach the status.
    pub struct Link {
        stream: UnixStream,
        reader: Option<JoinHandle<()>>,
    }

    pub fn connect(socket: &Path, status: Shared) -> std::io::Result<Link> {
        let mut stream = UnixStream::connect(socket)?;
        stream.write_all(SUBSCRIBE.as_bytes())?;
        let lines = BufReader::new(stream.try_clone()?).lines();
        let reader = thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if let Some(change) = parse(&line) {
                    status.lock().unwrap().heard(change);
                }
            }
        });
        Ok(Link {
            stream,
            reader: Some(reader),
        })
    }

    impl Drop for Link {
        fn drop(&mut self) {
            let _ = self.stream.shutdown(Shutdown::Both);
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
        }
    }
}

/// Only so that the crate builds where it is not meant to run.
#[cfg(not(unix))]
mod link {
    use super::*;

    pub struct Link;

    pub fn connect(_socket: &std::path::Path, _status: Shared) -> std::io::Result<Link> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

pub use link::connect;

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str, data: &str) -> Option<Change> {
        parse(&format!(
            r#"{{"event":"property-change","id":1,"name":"{name}","data":{data}}}"#
        ))
    }

    #[test]
    fn reads_titles() {
        let title = |text: &str| Some(Change::Title(Some(text.to_string())));
        assert_eq!(
            change("metadata", r#"{"icy-name":"X","icy-title":"A - B"}"#),
            title("A - B")
        );
        assert_eq!(change("metadata", r#"{"ICY-Title":"<b>\n"}"#), title("<b>"));
        assert_eq!(
            change("metadata", r#"{"icy-title":" "}"#),
            Some(Change::Title(None))
        );
        assert_eq!(change("metadata", "null"), Some(Change::Title(None)));
    }

    #[test]
    fn reads_whether_it_plays() {
        assert_eq!(change("core-idle", "false"), Some(Change::Audible));
        assert_eq!(change("core-idle", "true"), Some(Change::Silent));
        assert_eq!(change("core-idle", "null"), Some(Change::Silent));
    }

    #[test]
    fn ignores_the_rest() {
        assert_eq!(change("volume", "5"), None);
        assert_eq!(parse(r#"{"event":"file-loaded"}"#), None);
        assert_eq!(
            parse(r#"{"request_id":0,"error":"success","data":null}"#),
            None
        );
        assert_eq!(parse("not json"), None);
    }

    #[cfg(unix)]
    #[test]
    fn follows_a_socket() {
        use crate::player::Phase;
        use crate::testing::TempDir;
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::time::{Duration, Instant};

        let dir = TempDir::new();
        let path = dir.path().join("mpv.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let status = Shared::default();
        let link = connect(&path, status.clone()).unwrap();
        let (mut mpv, _) = listener.accept().unwrap();
        let mut asked = BufReader::new(mpv.try_clone().unwrap()).lines();
        assert!(asked.next().unwrap().unwrap().contains("metadata"));
        assert!(asked.next().unwrap().unwrap().contains("core-idle"));

        let events = concat!(
            r#"{"event":"property-change","name":"metadata","data":{"icy-title":"A"}}"#,
            "\n",
            r#"{"event":"property-change","name":"core-idle","data":false}"#,
            "\n"
        );
        mpv.write_all(events.as_bytes()).unwrap();
        let began = Instant::now();
        while status.lock().unwrap().phase != Phase::Playing {
            assert!(began.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(status.lock().unwrap().title.as_deref(), Some("A"));
        // The other end is still open; this must not wait for it.
        drop(link);
    }
}
