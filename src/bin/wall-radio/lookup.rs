//! Names and frequencies nobody configured, from radio-browser.info.
//!
//! Asked by stream URL on a thread of its own and cached on disk; playback
//! never waits for it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::station::{self, Frequency};
use crate::store::write_atomic;
use wall_dashboards::{get_json, now};

const API: &str = "https://all.api.radio-browser.info/json/stations/byurl?url=";
const FILE: &str = "radio-browser.json";
const DAY: f64 = 86400.0;
const FOUND_TTL: f64 = 30.0 * DAY;
const UNKNOWN_TTL: f64 = DAY;
const RETRY: f64 = 600.0;
const CACHE_MAX: usize = 256;
/// Between questions, so that a full list of stations stays polite.
const PAUSE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub name: Option<String>,
    pub frequency: Option<Frequency>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    until: f64,
    found: Found,
}

type Cache = Arc<Mutex<BTreeMap<String, Entry>>>;

pub struct Lookup {
    cache: Cache,
    /// Absent when lookups are turned off.
    ask: Option<Sender<String>>,
}

impl Lookup {
    pub fn off() -> Lookup {
        Lookup {
            cache: Cache::default(),
            ask: None,
        }
    }

    pub fn start(dir: &Path) -> Lookup {
        let path = dir.join(FILE);
        // Only a cache: one that does not parse is simply asked for again.
        let stored = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let cache: Cache = Arc::new(Mutex::new(stored));
        let (ask, wanted) = channel::<String>();
        let handle = cache.clone();
        thread::spawn(move || {
            for url in wanted {
                if stale(&handle, &url) {
                    answer(&handle, &path, url);
                    thread::sleep(PAUSE);
                }
            }
        });
        Lookup {
            cache,
            ask: Some(ask),
        }
    }

    /// Queue a question unless there is a fresh answer. Returns at once.
    pub fn want(&self, url: &str) {
        let Some(ask) = &self.ask else {
            return;
        };
        if is_public(url) && stale(&self.cache, url) {
            let _ = ask.send(url.to_string());
        }
    }

    /// The last answer, even past its time: the next one may never come.
    pub fn get(&self, url: &str) -> Found {
        let cache = self.cache.lock().unwrap();
        cache.get(url).map(|e| e.found.clone()).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn put(&self, url: &str, found: Found) {
        let entry = Entry {
            until: f64::MAX,
            found,
        };
        self.cache.lock().unwrap().insert(url.to_string(), entry);
    }
}

fn stale(cache: &Cache, url: &str) -> bool {
    let cache = cache.lock().unwrap();
    cache.get(url).is_none_or(|entry| entry.until < now())
}

fn answer(cache: &Cache, path: &Path, url: String) {
    let result = get_json(&format!("{API}{}", percent(&url)));
    let mut cache = cache.lock().unwrap();
    let (found, ttl) = match result {
        Ok(body) => {
            let found = read(&body, &url);
            let known = found.name.is_some();
            (found, if known { FOUND_TTL } else { UNKNOWN_TTL })
        }
        Err(err) => {
            eprintln!("radio-browser: {err}");
            let last = cache.get(&url).map(|e| e.found.clone());
            (last.unwrap_or_default(), RETRY)
        }
    };

    if cache.len() >= CACHE_MAX {
        cache.clear();
    }
    let until = now() + ttl;
    cache.insert(url, Entry { until, found });
    if let Err(err) = write_atomic(path, &*cache) {
        eprintln!("{err}");
    }
}

/// Only an address anybody could know goes to a stranger's server: no
/// credentials, no query that may hold a token, nothing on the local network.
/// Every address literal counts as local, since public stations have names.
fn is_public(url: &str) -> bool {
    let authority = station::authority(url).unwrap_or("");
    if authority.contains('@') || url.contains(['?', '#']) {
        return false;
    }
    let host = station::host(url).unwrap_or("").to_lowercase();
    let host = host.trim_end_matches('.');
    let local = [
        ".local",
        ".lan",
        ".home",
        ".box",
        ".internal",
        ".home.arpa",
        ".localhost",
    ];
    host.contains('.')
        && !local.iter().any(|suffix| host.ends_with(suffix))
        && host.parse::<std::net::Ipv4Addr>().is_err()
}

fn percent(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

fn read(body: &Value, url: &str) -> Found {
    let matches = |s: &&Value| s["url"] == url || s["url_resolved"] == url;
    let Some(entry) = body.as_array().and_then(|l| l.iter().find(matches)) else {
        return Found::default();
    };
    let name = station::clean(entry["name"].as_str().unwrap_or(""));
    let tags = entry["tags"].as_str().unwrap_or("");
    let frequency = stated(name.iter().map(String::as_str).chain(tags.split(',')));
    Found { name, frequency }
}

/// The FM frequency the texts state, if they state exactly one. radio-browser
/// has no field for it, so a number counts only next to its unit: "FM 91.3",
/// "91.3 FM" or "91.3 MHz". A bare "91.3" may be anything, and a whole number
/// beside "FM" is as likely part of a name.
fn stated<'a>(texts: impl Iterator<Item = &'a str>) -> Option<Frequency> {
    let all: Vec<Frequency> = texts.flat_map(stated_in).collect();
    let first = *all.first()?;
    all.iter().all(|f| *f == first).then_some(first)
}

fn stated_in(text: &str) -> Vec<Frequency> {
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    let numeric = |c: char| c.is_ascii_digit() || c == '.' || c == ',';
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let start = at;
        while at < chars.len() && numeric(chars[at]) {
            at += 1;
        }
        if at == start {
            at += 1;
            continue;
        }

        let number: String = chars[start..at].iter().collect();
        let number = number.trim_matches([',', '.']).replace(',', ".");
        let before = word_before(&chars[..start]);
        let after = word_after(&chars[at..]);
        let fm = number.contains('.') && (after == "fm" || before == "fm");
        if fm || after == "mhz" {
            found.extend(Frequency::parse(&number).ok());
        }
    }
    found
}

fn word_after(chars: &[char]) -> String {
    let rest = chars.strip_prefix(&[' ']).unwrap_or(chars);
    rest.iter().take_while(|c| c.is_alphabetic()).collect()
}

fn word_before(chars: &[char]) -> String {
    let rest = chars.strip_suffix(&[' ']).unwrap_or(chars);
    let letters = rest.iter().rev().take_while(|c| c.is_alphabetic()).count();
    rest[rest.len() - letters..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(text: &str) -> Option<String> {
        stated([text].into_iter()).map(|f| f.to_string())
    }

    #[test]
    fn takes_a_clear_frequency() {
        for (text, expected) in [
            ("Radio X 91.3 FM", "91.30"),
            ("Radio X 91.3FM", "91.30"),
            ("FM 102,7 Radio X", "102.70"),
            ("FM91.3", "91.30"),
            ("Radio X (98 MHz)", "98.00"),
            ("98.50MHz", "98.50"),
            ("FM 91.3 - 91.3 MHz", "91.30"),
        ] {
            assert_eq!(one(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn never_guesses() {
        for text in [
            "Radio X",
            "Bravo 91.3",
            "Radio 100 FM",
            "FM 100",
            "AM 1008",
            "1008 kHz",
            "Radio X 91.3 FM / 92.5 FM",
            "128.0 FM",
            "91.3 FMA",
            "191.3 FM",
            "91.3.2 FM",
            "91.3 kbit, 80s FM",
        ] {
            assert_eq!(one(text), None, "{text}");
        }
    }

    #[test]
    fn tags_count_but_must_agree() {
        let body = |name: &str| json!([{"name": name, "url": "http://a/", "tags": "pop,98.5 fm"}]);
        let found = read(&body("X"), "http://a/");
        assert_eq!(found.frequency.unwrap().to_string(), "98.50");
        assert_eq!(read(&body("X 91.3 FM"), "http://a/").frequency, None);
    }

    #[test]
    fn matches_the_exact_url() {
        let body = json!([
            {"name": "Other", "url": "http://b.example/"},
            {"name": " A\n", "url": "x", "url_resolved": "http://a.example/"},
        ]);
        assert_eq!(read(&body, "http://a.example/").name.unwrap(), "A");
        assert_eq!(read(&body, "http://c.example/"), Found::default());
        assert_eq!(read(&json!({"error": 1}), "x"), Found::default());
    }

    #[test]
    fn keeps_private_addresses_to_itself() {
        assert!(is_public("https://relay.a.example/main.mp3"));
        for url in [
            "http://user:pw@a.example/",
            "http://a.example/?token=1",
            "http://localhost/",
            "http://nas/x",
            "http://nas.local/x",
            "http://nas.LAN./x",
            "http://10.0.0.1/x",
            "http://[fe80::1]/x",
        ] {
            assert!(!is_public(url), "{url}");
        }
    }

    #[test]
    fn asks_only_when_stale() {
        let (ask, wanted) = channel();
        let lookup = Lookup {
            cache: Cache::default(),
            ask: Some(ask),
        };
        lookup.want("http://a.example/");
        assert_eq!(wanted.try_recv().unwrap(), "http://a.example/");
        lookup.put("http://a.example/", Found::default());
        lookup.want("http://a.example/");
        lookup.want("http://10.0.0.1/");
        assert!(wanted.try_recv().is_err());
    }

    #[test]
    fn escapes_the_question() {
        assert_eq!(percent("http://a/é&b"), "http%3A%2F%2Fa%2F%C3%A9%26b");
    }
}
