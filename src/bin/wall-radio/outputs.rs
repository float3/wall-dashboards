//! The sinks of this session, from `pactl`.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

const REFRESH: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    pub name: String,
    pub label: String,
    pub state: String,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub sinks: Vec<Sink>,
    pub error: Option<String>,
}

/// Refreshed by a thread of its own, so that a hanging sound server cannot
/// hang the web page.
#[derive(Clone, Default)]
pub struct Outputs(Arc<Mutex<Snapshot>>);

impl Outputs {
    pub fn watch() -> Outputs {
        let outputs = Outputs::default();
        let handle = outputs.clone();
        thread::spawn(move || loop {
            handle.set(list());
            thread::sleep(REFRESH);
        });
        outputs
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0.lock().unwrap().clone()
    }

    pub fn set(&self, result: Result<Vec<Sink>, String>) {
        let (sinks, error) = match result {
            Ok(sinks) => (sinks, None),
            Err(err) => (Vec::new(), Some(err)),
        };
        *self.0.lock().unwrap() = Snapshot { sinks, error };
    }
}

fn list() -> Result<Vec<Sink>, String> {
    let long = pactl(&["--format=json", "list", "sinks"])?;
    if let Some(sinks) = parse_json(&long) {
        return Ok(sinks);
    }
    // The names alone are enough to play on.
    Ok(parse_short(&pactl(&["list", "short", "sinks"])?))
}

fn pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl")
        .args(args)
        // pactl writes numbers the locale's way, which breaks its own JSON.
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run pactl: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let reason = String::from_utf8_lossy(&out.stderr);
    Err(format!("pactl: {}", reason.trim()))
}

fn parse_json(text: &str) -> Option<Vec<Sink>> {
    let body: Value = serde_json::from_str(text).ok()?;
    let sink = |raw: &Value| {
        let name = raw["name"].as_str()?.to_string();
        Some(Sink {
            label: raw["description"].as_str().unwrap_or(&name).to_string(),
            state: raw["state"].as_str().unwrap_or("").to_lowercase(),
            name,
        })
    };
    Some(body.as_array()?.iter().filter_map(sink).collect())
}

fn parse_short(text: &str) -> Vec<Sink> {
    let sink = |line: &str| {
        let parts: Vec<&str> = line.split('\t').collect();
        let name = parts.get(1)?.to_string();
        Some(Sink {
            label: name.clone(),
            state: parts.get(4).unwrap_or(&"").to_lowercase(),
            name,
        })
    };
    text.lines().filter_map(sink).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json() {
        let text =
            r#"[{"index":1,"state":"RUNNING","name":"usb","description":"USB Audio"},{"x":1}]"#;
        let expected = Sink {
            name: "usb".to_string(),
            label: "USB Audio".to_string(),
            state: "running".to_string(),
        };
        assert_eq!(parse_json(text), Some(vec![expected]));
        assert_eq!(parse_json("not json"), None);
    }

    #[test]
    fn reads_the_short_list() {
        let sinks = parse_short("1\tusb\tPipeWire\ts16le 2ch 48000Hz\tIDLE\nrubbish\n");
        assert_eq!(sinks.len(), 1);
        assert_eq!(sinks[0].name, "usb");
        assert_eq!(sinks[0].state, "idle");
    }
}
