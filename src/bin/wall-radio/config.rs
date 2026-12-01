//! Settings from whoever deploys this: one JSON file, named on the command
//! line. Nothing here is ever written back; what the web page changes goes to
//! the state file in `store`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::station::{self, Frequency};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    #[serde(default = "Config::default_listen")]
    pub listen: String,
    #[serde(default = "Config::default_port")]
    pub port: u16,
    /// Names, beyond this machine's own, that a browser may reach the page by.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Ask radio-browser.info for names and frequencies nobody configured.
    #[serde(default = "Config::yes")]
    pub lookup: bool,
    /// A homeradio config.json, read once if there is no state file yet.
    #[serde(default)]
    pub import_homeradio: Option<PathBuf>,
    #[serde(default)]
    pub stations: BTreeMap<String, Declared>,
}

/// A station from the config file: shown on the page, but not editable there.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Declared {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub frequency: Option<Frequency>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default = "Config::yes")]
    pub autoplay: bool,
}

impl Config {
    fn default_listen() -> String {
        "127.0.0.1".to_string()
    }
    fn default_port() -> u16 {
        5000
    }
    fn yes() -> bool {
        true
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("cannot use {}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let cfg: Config = serde_json::from_str(text).map_err(|e| e.to_string())?;
        for (key, declared) in &cfg.stations {
            station::check_source(&declared.url, declared.output.as_deref())
                .map_err(|e| format!("station {key}: {e}"))?;
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localhost_by_default() {
        let cfg = Config::parse("{}").unwrap();
        assert_eq!(cfg.listen, "127.0.0.1");
        assert!(cfg.stations.is_empty());
    }

    #[test]
    fn reads_a_station() {
        let cfg = Config::parse(
            r#"{"stations": {"r": {"url": "https://a.example/x", "frequency": 87.5, "name": null}}}"#,
        )
        .unwrap();
        assert_eq!(cfg.stations["r"].frequency.unwrap().to_string(), "87.50");
        assert!(cfg.stations["r"].autoplay);
    }

    #[test]
    fn refuses_bad_stations() {
        for station in [
            r#"{"url": "file:///etc/passwd"}"#,
            r#"{"url": "https://a.example/", "output": "a,b"}"#,
            r#"{"url": "https://a.example/", "frequency": 5}"#,
        ] {
            assert!(Config::parse(&format!(r#"{{"stations": {{"r": {station}}}}}"#)).is_err());
        }
    }
}
