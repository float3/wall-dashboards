//! The values a station is made of, and what makes each one acceptable.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const URL_MAX: usize = 2048;
const OUTPUT_MAX: usize = 256;
const LINE_MAX: usize = 200;

/// An FM frequency in hundredths of a MHz, the 87.5 to 108.0 band only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frequency(u16);

impl Frequency {
    const MIN: u16 = 8750;
    const MAX: u16 = 10800;

    pub fn from_mhz(mhz: f64) -> Result<Frequency, String> {
        let hundredths = (mhz * 100.0).round();
        if hundredths >= f64::from(Self::MIN) && hundredths <= f64::from(Self::MAX) {
            return Ok(Frequency(hundredths as u16));
        }
        Err("the frequency must be between 87.5 and 108.0 MHz".to_string())
    }

    pub fn parse(text: &str) -> Result<Frequency, String> {
        let mhz = text
            .trim()
            .parse()
            .map_err(|_| "the frequency must be a number of MHz".to_string())?;
        Frequency::from_mhz(mhz)
    }
}

impl fmt::Display for Frequency {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0 % 100)
    }
}

impl Serialize for Frequency {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Frequency {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f64),
            Text(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Number(mhz) => Frequency::from_mhz(mhz),
            Raw::Text(text) => Frequency::parse(&text),
        }
        .map_err(serde::de::Error::custom)
    }
}

/// What playback depends on: a change here means a new mpv, anything else
/// about a station does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    /// A sink name; the session's default sink when absent.
    pub output: Option<String>,
}

pub fn check_source(url: &str, output: Option<&str>) -> Result<(), String> {
    check_url(url)?;
    output.map_or(Ok(()), check_output)
}

/// The URL is handed to mpv, which would also open local files and its own
/// pseudo-protocols; a radio stream is only ever a web address.
fn check_url(url: &str) -> Result<(), String> {
    if url.len() > URL_MAX {
        return Err("the stream URL is too long".to_string());
    }
    if url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\') {
        return Err("the stream URL contains a character that is not allowed".to_string());
    }
    match host(url) {
        Some(name) if !name.is_empty() => Ok(()),
        _ => Err("the stream URL must be an http:// or https:// address".to_string()),
    }
}

/// Everything between the scheme and the path, of an http or https URL.
pub fn authority(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    rest.split(['/', '?', '#']).next()
}

/// The host in a URL, without credentials, port or brackets.
pub fn host(url: &str) -> Option<&str> {
    let authority = authority(url)?;
    let place = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    Some(bare_host(place))
}

/// `host:port` or `[v6]:port` down to the host.
pub fn bare_host(text: &str) -> &str {
    if let Some(rest) = text.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    text.split(':').next().unwrap_or("")
}

/// PulseAudio sink names; the value becomes part of an mpv option.
pub fn check_output(name: &str) -> Result<(), String> {
    let good = |c: char| c.is_ascii_alphanumeric() || "._-:+".contains(c);
    if !name.is_empty() && name.len() <= OUTPUT_MAX && name.chars().all(good) {
        return Ok(());
    }
    Err("the output name is not valid".to_string())
}

/// One line of text from a person or a stranger's stream: no control
/// characters, bounded, and absent rather than empty.
pub fn clean(text: &str) -> Option<String> {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LINE_MAX)
        .collect();
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies() {
        assert_eq!(Frequency::parse(" 91.3 ").unwrap().to_string(), "91.30");
        assert_eq!(Frequency::parse("108").unwrap().to_string(), "108.00");
        for bad in ["", "87.4", "108.01", "nan", "inf", "-90", "x"] {
            assert!(Frequency::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn urls() {
        for good in [
            "http://a.example",
            "HTTPS://a.example:9130/live.mp3?x=1",
            "http://user:pw@10.0.0.1/",
            "http://[::1]:8000/x",
        ] {
            assert!(check_url(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "a.example",
            "--script=x.lua",
            "file:///etc/passwd",
            "edl://http://a.example",
            "javascript://a.example/%0aalert(1)",
            "http://",
            "http:///path",
            "http://user@/",
            "http://:80/",
            "http://[]/",
            "http://a.example/a b",
            "http://a.example/\n",
            "http://a.example\\@b.example/",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert!(check_url(&format!("http://a/{}", "x".repeat(URL_MAX))).is_err());
    }

    #[test]
    fn outputs() {
        assert!(check_output("alsa_output.usb-X_Y-00.analog-stereo").is_ok());
        for bad in ["", "a b", "a,b", "a/b", "a=b", "é"] {
            assert!(check_output(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn text() {
        assert_eq!(clean(" a\nb\u{1b} ").unwrap(), "a b");
        assert_eq!(clean(" \t "), None);
        assert_eq!(clean(&"é".repeat(999)).unwrap().chars().count(), LINE_MAX);
    }
}
