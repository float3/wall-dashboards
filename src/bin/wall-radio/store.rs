//! What the web page changes, kept in one JSON file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::station::{self, Frequency, Source};
use wall_dashboards::now;

const RECENT_MAX: usize = 8;
const FILE: &str = "radio.json";
/// What homeradio called a station nobody named.
const UNNAMED: &str = "Unnamed stream";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub frequency: Option<Frequency>,
    #[serde(default)]
    pub output: Option<String>,
    pub enabled: bool,
}

impl Saved {
    pub fn source(&self) -> Source {
        Source {
            url: self.url.clone(),
            output: self.output.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recent {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    pub saved_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub stations: Vec<Saved>,
    /// What the transmitter on each output is tuned to.
    #[serde(default)]
    pub outputs: BTreeMap<String, Frequency>,
    #[serde(default)]
    pub recent: Vec<Recent>,
}

impl State {
    pub fn remember(&mut self, station: &Saved) {
        self.recent
            .retain(|r| r.url != station.url || r.output != station.output);
        let entry = Recent {
            url: station.url.clone(),
            name: station.name.clone(),
            output: station.output.clone(),
            saved_at: now() as u64,
        };
        self.recent.insert(0, entry);
        self.recent.truncate(RECENT_MAX);
    }

    /// Drop whatever the rules do not allow, however it got into the file.
    fn checked(mut self) -> State {
        let good = |url: &str, output: &Option<String>| {
            let result = station::check_source(url, output.as_deref());
            if let Err(err) = &result {
                eprintln!("left out a saved station: {err}");
            }
            result.is_ok()
        };
        self.stations.retain(|s| good(&s.url, &s.output));
        self.recent.retain(|r| good(&r.url, &r.output));
        self.outputs
            .retain(|name, _| station::check_output(name).is_ok());
        self
    }
}

/// Written beside the target and renamed over it, so a power cut leaves either
/// the old file or the new one.
pub fn write_atomic(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Store {
        Store {
            path: dir.join(FILE),
        }
    }

    /// The saved state, or homeradio's when there is none yet. A file that
    /// does not parse is an error rather than an empty start, which would
    /// overwrite it on the next save.
    pub fn load(&self, homeradio: Option<&Path>) -> Result<State, String> {
        if self.path.exists() {
            return Ok(read_json::<State>(&self.path)?.checked());
        }
        let Some(old) = homeradio.filter(|p| p.exists()) else {
            return Ok(State::default());
        };
        let state = from_homeradio(&read_json(old)?).checked();
        self.save(&state)?;
        eprintln!(
            "imported {} stations from {}",
            state.stations.len(),
            old.display()
        );
        Ok(state)
    }

    pub fn save(&self, state: &State) -> Result<(), String> {
        write_atomic(&self.path, state)
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))
}

/// homeradio's config.json. An entry that does not fit is left out.
fn from_homeradio(old: &Value) -> State {
    let list = |key: &str| old[key].as_array().cloned().unwrap_or_default();
    let text = |item: &Value, key: &str| {
        let text = item[key].as_str().unwrap_or("").trim();
        (!text.is_empty()).then(|| text.to_string())
    };
    let name = |item: &Value| {
        let name = station::clean(item["name"].as_str().unwrap_or(""));
        name.filter(|n| n != UNNAMED)
    };
    let frequency = |value: &Value| match value {
        Value::Number(n) => Frequency::from_mhz(n.as_f64()?).ok(),
        Value::String(s) => Frequency::parse(s).ok(),
        _ => None,
    };

    let mut state = State::default();
    for (index, item) in list("streams").iter().enumerate() {
        let (Some(url), Some(output)) = (text(item, "url"), text(item, "device_name")) else {
            continue;
        };
        if let Some(frequency) = frequency(&item["fm_frequency"]) {
            state.outputs.entry(output.clone()).or_insert(frequency);
        }
        state.stations.push(Saved {
            id: text(item, "id").unwrap_or_else(|| format!("imported-{index}")),
            url,
            name: name(item),
            frequency: None,
            output: Some(output),
            enabled: item["enabled"].as_bool().unwrap_or(false),
        });
    }

    for (output, value) in old["sink_frequencies"].as_object().into_iter().flatten() {
        if let Some(frequency) = frequency(value) {
            state.outputs.insert(output.clone(), frequency);
        }
    }

    for item in list("recent_links").iter().take(RECENT_MAX) {
        let Some(url) = text(item, "url") else {
            continue;
        };
        state.recent.push(Recent {
            url,
            name: name(item),
            output: text(item, "device_name"),
            saved_at: item["saved_at"].as_u64().unwrap_or(0),
        });
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use serde_json::json;

    fn saved(url: &str) -> Saved {
        Saved {
            id: "1".to_string(),
            url: url.to_string(),
            name: Some("A".to_string()),
            frequency: Some(Frequency::parse("91.3").unwrap()),
            output: None,
            enabled: true,
        }
    }

    #[test]
    fn survives_a_restart() {
        let dir = TempDir::new();
        let mut state = State::default();
        state.stations.push(saved("http://a.example/"));
        state
            .outputs
            .insert("usb".to_string(), Frequency::parse("87.5").unwrap());
        state.remember(&saved("http://a.example/"));
        let store = Store::new(dir.path());
        store.save(&state).unwrap();
        assert_eq!(store.load(None).unwrap(), state);
    }

    #[test]
    fn drops_what_is_not_allowed() {
        let dir = TempDir::new();
        let mut state = State::default();
        state.stations.push(saved("file:///etc/passwd"));
        state.stations.push(saved("http://a.example/"));
        let store = Store::new(dir.path());
        store.save(&state).unwrap();
        assert_eq!(
            store.load(None).unwrap().stations,
            [saved("http://a.example/")]
        );
    }

    #[test]
    fn keeps_a_broken_file() {
        let dir = TempDir::new();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "{").unwrap();
        assert!(Store::new(dir.path()).load(None).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
    }

    #[test]
    fn recent_is_bounded_and_unique() {
        let mut state = State::default();
        for n in 0..20 {
            state.remember(&saved(&format!("http://a.example/{n}")));
        }
        state.remember(&saved("http://a.example/15"));
        assert_eq!(state.recent.len(), RECENT_MAX);
        assert_eq!(state.recent[0].url, "http://a.example/15");
        assert_eq!(state.recent[1].url, "http://a.example/19");
    }

    #[test]
    fn imports_homeradio_once() {
        let dir = TempDir::new();
        let old = dir.path().join("config.json");
        let long = format!("https://a.example/{}", "x".repeat(400));
        let body = json!({
            "streams": [
                {"id": "x", "name": "r/a/d/i/o", "url": "https://a.example/main.mp3",
                 "device_name": "usb", "enabled": true},
                {"name": "Unnamed stream", "url": long, "device_name": "pci",
                 "fm_frequency": "99.5"},
                {"name": "bad", "url": "file:///etc/passwd", "device_name": "usb"},
                "nonsense",
            ],
            "sink_frequencies": {"usb": "87.50", "bad": "5"},
            "recent_links": [{"name": "R", "url": "https://a.example/r", "device_name": "usb",
                              "saved_at": 5}],
        });
        std::fs::write(&old, body.to_string()).unwrap();

        let store = Store::new(dir.path());
        let state = store.load(Some(&old)).unwrap();
        assert_eq!(state.stations.len(), 2);
        assert_eq!(state.stations[0].id, "x");
        assert_eq!(state.stations[0].name.as_deref(), Some("r/a/d/i/o"));
        assert!(state.stations[0].enabled);
        assert_eq!(state.stations[1].url, long);
        assert_eq!(state.stations[1].name, None);
        assert!(!state.stations[1].enabled);
        assert_eq!(state.outputs["usb"].to_string(), "87.50");
        assert_eq!(state.outputs["pci"].to_string(), "99.50");
        assert_eq!(state.outputs.len(), 2);
        assert_eq!(state.recent[0].saved_at, 5);

        std::fs::write(&old, "{}").unwrap();
        assert_eq!(store.load(Some(&old)).unwrap(), state);
    }
}
