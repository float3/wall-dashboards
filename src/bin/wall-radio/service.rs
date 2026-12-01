//! Which stations there are, and what the page may do to them.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Declared;
use crate::lookup::Lookup;
use crate::outputs::Outputs;
use crate::player::{Player, Status};
use crate::station::{self, Frequency, Source};
use crate::store::{Saved, State, Store};
use wall_dashboards::now;

/// Each one is a process, started on the word of whoever reaches the port.
const STATIONS_MAX: usize = 32;

/// Saved ids never contain a colon, so the two kinds cannot be confused.
const DECLARED_PREFIX: &str = "declared:";

#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// The request does not make sense, or is not allowed.
    Invalid(String),
    Missing,
    /// Sound, but it could not be written down, so it was not done either.
    Unsaved(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Refusal::Invalid(reason) | Refusal::Unsaved(reason) => f.write_str(reason),
            Refusal::Missing => f.write_str("there is no such station"),
        }
    }
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::Invalid(reason.into())
}

/// A station as the page sends it. No id is a new one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    #[serde(default)]
    pub id: Option<String>,
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub frequency: Option<Frequency>,
    #[serde(default)]
    pub output: Option<String>,
    pub enabled: bool,
}

/// Whether a declared station plays. Not saved: a restart returns to what the
/// config says.
struct Fixed {
    station: Declared,
    enabled: bool,
}

impl Fixed {
    fn source(&self) -> Source {
        Source {
            url: self.station.url.clone(),
            output: self.station.output.clone(),
        }
    }
}

struct Stations {
    declared: BTreeMap<String, Fixed>,
    saved: State,
}

impl Stations {
    /// The station, other than `id`, that already plays this.
    fn same(&self, source: &Source, id: Option<&str>) -> bool {
        self.declared.values().any(|f| f.source() == *source)
            || self
                .saved
                .stations
                .iter()
                .any(|s| Some(s.id.as_str()) != id && s.source() == *source)
    }
}

pub struct Service {
    stations: Mutex<Stations>,
    store: Store,
    pub player: Player,
    pub lookup: Lookup,
    pub outputs: Outputs,
}

impl Service {
    /// Starts everything that is meant to play. A saved station that has since
    /// been declared as well is dropped, or it would play twice.
    pub fn start(
        declared: BTreeMap<String, Declared>,
        mut saved: State,
        store: Store,
        player: Player,
        lookup: Lookup,
        outputs: Outputs,
    ) -> Service {
        let declared: BTreeMap<String, Fixed> = declared
            .into_iter()
            .map(|(key, station)| {
                let enabled = station.autoplay;
                let id = format!("{DECLARED_PREFIX}{key}");
                (id, Fixed { station, enabled })
            })
            .collect();
        saved
            .stations
            .retain(|s| !declared.values().any(|f| f.source() == s.source()));

        for (id, fixed) in declared.iter().filter(|(_, f)| f.enabled) {
            player.play(id, fixed.source());
        }
        for station in saved.stations.iter().filter(|s| s.enabled) {
            player.play(&station.id, station.source());
        }
        let service = Service {
            stations: Mutex::new(Stations { declared, saved }),
            store,
            player,
            lookup,
            outputs,
        };
        service.look_up();
        service
    }

    fn lock(&self) -> MutexGuard<'_, Stations> {
        self.stations.lock().unwrap()
    }

    /// Ask about every station that lacks something and has no fresh answer.
    pub fn look_up(&self) {
        let stations = self.lock();
        for Fixed { station, .. } in stations.declared.values() {
            if station.name.is_none() || station.frequency.is_none() {
                self.lookup.want(&station.url);
            }
        }
        for station in &stations.saved.stations {
            if station.name.is_none() || station.frequency.is_none() {
                self.lookup.want(&station.url);
            }
        }
    }

    /// Change the saved state on disk first, and only then in memory. The lock
    /// is held until the player has followed, so that two requests cannot
    /// reach it in the other order.
    fn change<T>(
        &self,
        stations: &mut Stations,
        edit: impl FnOnce(&mut State) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut next = stations.saved.clone();
        let result = edit(&mut next)?;
        self.store.save(&next).map_err(Refusal::Unsaved)?;
        stations.saved = next;
        Ok(result)
    }

    fn follow(&self, id: &str, source: Source, enabled: bool) {
        if enabled {
            self.player.play(id, source);
        } else {
            self.player.stop(id);
        }
    }

    pub fn save(&self, edit: Edit) -> Result<(), Refusal> {
        let url = edit.url.trim().to_string();
        let filled = |text: Option<String>| text.and_then(|t| station::clean(&t));
        let output = filled(edit.output);
        station::check_source(&url, output.as_deref()).map_err(invalid)?;
        let id = edit.id.filter(|id| !id.is_empty());
        if id
            .as_ref()
            .is_some_and(|id| id.starts_with(DECLARED_PREFIX))
        {
            return Err(invalid("this station is set in the configuration"));
        }

        let mut stations = self.lock();
        let source = Source {
            url: url.clone(),
            output: output.clone(),
        };
        let mut saved = Saved {
            id: String::new(),
            url,
            name: filled(edit.name),
            frequency: edit.frequency,
            output,
            enabled: edit.enabled,
        };
        match &id {
            Some(id) => {
                if stations.same(&source, Some(id)) {
                    return Err(invalid("another station already plays this there"));
                }
                saved.id = id.clone();
            }
            // Adding the same thing again, or playing a recent one, means the
            // station that is already there. What was left empty stays.
            None => {
                let twin = stations
                    .saved
                    .stations
                    .iter()
                    .find(|s| s.source() == source)
                    .cloned();
                if twin.is_none() && stations.same(&source, None) {
                    return Err(invalid("the configuration already plays this there"));
                }
                match twin {
                    Some(twin) => {
                        saved.id = twin.id;
                        saved.name = saved.name.or(twin.name);
                        saved.frequency = saved.frequency.or(twin.frequency);
                    }
                    None => saved.id = new_id(&stations.saved),
                }
            }
        }

        let saved = self.change(&mut stations, |state| {
            let full = state.stations.len() >= STATIONS_MAX;
            match state.stations.iter_mut().find(|s| s.id == saved.id) {
                Some(slot) => *slot = saved.clone(),
                None if id.is_some() => return Err(Refusal::Missing),
                None if full => return Err(invalid("there are too many stations already")),
                None => state.stations.push(saved.clone()),
            }
            state.remember(&saved);
            Ok(saved)
        })?;
        self.follow(&saved.id, saved.source(), saved.enabled);
        drop(stations);
        self.look_up();
        Ok(())
    }

    pub fn enable(&self, id: &str, enabled: bool) -> Result<(), Refusal> {
        let mut stations = self.lock();
        if let Some(fixed) = stations.declared.get_mut(id) {
            fixed.enabled = enabled;
            let source = fixed.source();
            self.follow(id, source, enabled);
            return Ok(());
        }
        let source = self.change(&mut stations, |state| {
            let station = state.stations.iter_mut().find(|s| s.id == id);
            let station = station.ok_or(Refusal::Missing)?;
            station.enabled = enabled;
            Ok(station.source())
        })?;
        self.follow(id, source, enabled);
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<(), Refusal> {
        let mut stations = self.lock();
        if stations.declared.contains_key(id) {
            return Err(invalid("this station is set in the configuration"));
        }
        self.change(&mut stations, |state| {
            let before = state.stations.len();
            state.stations.retain(|s| s.id != id);
            if state.stations.len() == before {
                return Err(Refusal::Missing);
            }
            Ok(())
        })?;
        self.player.stop(id);
        Ok(())
    }

    /// What the transmitter on an output is tuned to; nothing forgets it.
    pub fn tune(&self, output: &str, frequency: Option<Frequency>) -> Result<(), Refusal> {
        station::check_output(output).map_err(invalid)?;
        self.change(&mut self.lock(), |state| {
            let known = state.outputs.contains_key(output);
            if frequency.is_some() && !known && state.outputs.len() >= STATIONS_MAX {
                return Err(invalid("there are too many outputs already"));
            }
            match frequency {
                Some(frequency) => state.outputs.insert(output.to_string(), frequency),
                None => state.outputs.remove(output),
            };
            Ok(())
        })
    }

    /// Everything, as `/api/state` gives it.
    pub fn view(&self) -> Value {
        let stations = self.lock();
        let tuned = &stations.saved.outputs;
        let declared = stations.declared.iter().map(|(id, fixed)| Row {
            id,
            declared: true,
            url: &fixed.station.url,
            name: &fixed.station.name,
            frequency: fixed.station.frequency,
            output: &fixed.station.output,
            enabled: fixed.enabled,
        });
        let saved = stations.saved.stations.iter().map(|s| Row {
            id: &s.id,
            declared: false,
            url: &s.url,
            name: &s.name,
            frequency: s.frequency,
            output: &s.output,
            enabled: s.enabled,
        });
        let rows: Vec<Shown> = declared
            .chain(saved)
            .map(|row| self.show(row, tuned))
            .collect();

        let snapshot = self.outputs.snapshot();
        let outputs: Vec<Value> = snapshot
            .sinks
            .iter()
            .map(|sink| {
                json!({
                    "name": sink.name,
                    "label": sink.label,
                    "state": sink.state,
                    "frequency": tuned.get(&sink.name),
                })
            })
            .collect();
        json!({
            "stations": rows,
            "outputs": outputs,
            "outputError": snapshot.error,
            "recent": stations.saved.recent,
            "pactl": on_path("pactl").is_some(),
            "mpv": on_path("mpv").is_some(),
        })
    }

    /// The station's own fields win. Then the output's: a transmitter is
    /// tuned to what it is tuned to, whatever the station is known for.
    fn show<'a>(&self, row: Row<'a>, tuned: &BTreeMap<String, Frequency>) -> Shown<'a> {
        let found = self.lookup.get(row.url);
        let on_output = row.output.as_ref().and_then(|o| tuned.get(o)).copied();
        let (frequency, frequency_source) = match (row.frequency, on_output, found.frequency) {
            (Some(f), _, _) => (Some(f), Some(FrequencySource::Station)),
            (None, Some(f), _) => (Some(f), Some(FrequencySource::Output)),
            (None, None, Some(f)) => (Some(f), Some(FrequencySource::RadioBrowser)),
            (None, None, None) => (None, None),
        };
        let name = row.name.clone().or(found.name);
        let host = || station::host(row.url).unwrap_or("station").to_string();
        Shown {
            name: name.unwrap_or_else(host),
            frequency,
            frequency_source,
            own_name: row.name,
            own_frequency: row.frequency,
            runtime: self.player.status(row.id),
            id: row.id,
            declared: row.declared,
            url: row.url,
            output: row.output,
            enabled: row.enabled,
        }
    }
}

/// A station of either kind.
struct Row<'a> {
    id: &'a str,
    declared: bool,
    url: &'a str,
    name: &'a Option<String>,
    frequency: Option<Frequency>,
    output: &'a Option<String>,
    enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum FrequencySource {
    Station,
    Output,
    RadioBrowser,
}

/// A station as drawn. `own` is what was set on it, for the form.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown<'a> {
    id: &'a str,
    declared: bool,
    url: &'a str,
    name: String,
    own_name: &'a Option<String>,
    frequency: Option<Frequency>,
    frequency_source: Option<FrequencySource>,
    own_frequency: Option<Frequency>,
    output: &'a Option<String>,
    enabled: bool,
    runtime: Status,
}

fn new_id(state: &State) -> String {
    let seed = (now() * 1000.0) as u64;
    (seed..)
        .map(|n| format!("{n:x}"))
        .find(|id| state.stations.iter().all(|s| s.id != *id))
        .unwrap_or_default()
}

pub fn on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|file| file.is_file())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::Config;
    use crate::lookup::Found;
    use crate::outputs::Sink;
    use crate::player::Phase;
    use crate::player::Setup;
    use crate::testing::TempDir;
    use std::time::Duration;

    /// With an mpv that does not exist: whether a station is meant to play
    /// shows in it failing rather than being stopped.
    pub fn service(dir: &TempDir, declared: &str) -> Service {
        let cfg = Config::parse(&format!(r#"{{"stations": {{{declared}}}}}"#)).unwrap();
        let store = Store::new(dir.path());
        let saved = store.load(None).unwrap();
        let player = Player::new(Setup {
            mpv: "/nonexistent/mpv".into(),
            sockets: dir.path().to_path_buf(),
            restart_delay: Duration::from_secs(30),
        });
        let outputs = Outputs::default();
        outputs.set(Ok(vec![Sink {
            name: "usb".to_string(),
            label: "USB".to_string(),
            state: "idle".to_string(),
        }]));
        Service::start(cfg.stations, saved, store, player, Lookup::off(), outputs)
    }

    const DECLARED: &str = r#""r": {"url": "http://d.example/", "output": "usb"}"#;
    const DECLARED_ID: &str = "declared:r";

    fn edit(id: Option<&str>, url: &str, output: Option<&str>) -> Edit {
        Edit {
            id: id.map(str::to_string),
            url: url.to_string(),
            name: None,
            frequency: None,
            output: output.map(str::to_string),
            enabled: true,
        }
    }

    fn mhz(text: &str) -> Option<Frequency> {
        Frequency::parse(text).ok()
    }

    fn only_id(service: &Service) -> String {
        let stations = service.lock();
        assert_eq!(stations.saved.stations.len(), 1);
        stations.saved.stations[0].id.clone()
    }

    fn meant_to_play(service: &Service, id: &str) -> bool {
        service.player.status(id).started_at > 0 || {
            // The worker may not have got round to its first attempt.
            std::thread::sleep(Duration::from_millis(200));
            service.player.status(id).phase != Phase::Stopped
        }
    }

    #[test]
    fn declared_stations_cannot_be_edited() {
        let dir = TempDir::new();
        let service = service(&dir, DECLARED);
        let view = service.view();
        assert_eq!(view["stations"][0]["id"], DECLARED_ID);
        assert_eq!(view["stations"][0]["declared"], true);
        assert!(meant_to_play(&service, DECLARED_ID));

        let refused = service.save(edit(Some(DECLARED_ID), "http://x.example/", None));
        assert!(matches!(refused, Err(Refusal::Invalid(_))));
        assert!(matches!(
            service.delete(DECLARED_ID),
            Err(Refusal::Invalid(_))
        ));
        let twice = service.save(edit(None, "http://d.example/", Some("usb")));
        assert!(matches!(twice, Err(Refusal::Invalid(_))));

        service.enable(DECLARED_ID, false).unwrap();
        assert_eq!(service.player.status(DECLARED_ID).phase, Phase::Stopped);
        assert_eq!(service.view()["stations"][0]["enabled"], false);
    }

    #[test]
    fn a_restart_restores_what_played() {
        let dir = TempDir::new();
        let first = service(&dir, "");
        first
            .save(edit(None, "http://a.example/", Some("usb")))
            .unwrap();
        first.save(edit(None, "http://b.example/", None)).unwrap();
        let ids: Vec<String> = {
            let stations = first.lock();
            let ids = stations.saved.stations.iter().map(|s| s.id.clone());
            ids.collect()
        };
        first.enable(&ids[1], false).unwrap();
        drop(first);

        let second = service(&dir, "");
        assert!(meant_to_play(&second, &ids[0]));
        assert!(!meant_to_play(&second, &ids[1]));
    }

    #[test]
    fn stopping_a_declared_station_does_not_outlive_the_service() {
        let dir = TempDir::new();
        let first = service(&dir, DECLARED);
        first.enable(DECLARED_ID, false).unwrap();
        drop(first);
        assert!(meant_to_play(&service(&dir, DECLARED), DECLARED_ID));
    }

    #[test]
    fn a_station_that_became_declared_plays_once() {
        let dir = TempDir::new();
        let first = service(&dir, "");
        first
            .save(edit(None, "http://d.example/", Some("usb")))
            .unwrap();
        drop(first);
        let second = service(&dir, DECLARED);
        assert_eq!(second.view()["stations"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn edits_and_deletes() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        let mut first = edit(None, " http://a.example/ ", Some(""));
        first.name = Some("  ".to_string());
        service.save(first).unwrap();
        let id = only_id(&service);
        assert_eq!(service.view()["stations"][0]["name"], "a.example");
        assert_eq!(service.view()["stations"][0]["output"], Value::Null);

        let mut named = edit(Some(&id), "http://a.example/", Some("usb"));
        named.name = Some("A".to_string());
        named.frequency = mhz("91.3");
        service.save(named).unwrap();
        assert_eq!(only_id(&service), id);

        // Playing it again from the recent list loses none of that.
        service
            .save(edit(None, "http://a.example/", Some("usb")))
            .unwrap();
        assert_eq!(only_id(&service), id);
        assert_eq!(service.view()["stations"][0]["name"], "A");
        assert_eq!(service.view()["stations"][0]["frequency"], "91.30");

        // But leaving a field empty in the form clears it.
        service
            .save(edit(Some(&id), "http://a.example/", Some("usb")))
            .unwrap();
        assert_eq!(service.view()["stations"][0]["frequency"], Value::Null);

        service.delete(&id).unwrap();
        assert_eq!(service.player.status(&id).phase, Phase::Stopped);
        assert_eq!(service.delete(&id), Err(Refusal::Missing));
        assert_eq!(service.enable(&id, true), Err(Refusal::Missing));
        let gone = service.save(edit(Some(&id), "http://a.example/", None));
        assert_eq!(gone, Err(Refusal::Missing));
    }

    #[test]
    fn refuses_what_mpv_must_not_see() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        for (url, output) in [
            ("file:///etc/passwd", None),
            ("--script=/tmp/x.lua", None),
            ("http://a.example/", Some("usb,foo=bar")),
        ] {
            let refused = service.save(edit(None, url, output));
            assert!(matches!(refused, Err(Refusal::Invalid(_))), "{url}");
        }
        assert!(service.lock().saved.stations.is_empty());
    }

    #[test]
    fn one_station_per_source() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        service
            .save(edit(None, "http://a.example/", Some("usb")))
            .unwrap();
        let id = only_id(&service);
        service
            .save(edit(None, "http://b.example/", Some("usb")))
            .unwrap();
        let refused = service.save(edit(Some(&id), "http://b.example/", Some("usb")));
        assert!(matches!(refused, Err(Refusal::Invalid(_))));
    }

    #[test]
    fn bounds_how_many_there_are() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        for n in 0..STATIONS_MAX {
            let mut idle = edit(None, &format!("http://a.example/{n}"), None);
            idle.enabled = false;
            service.save(idle).unwrap();
        }
        let refused = service.save(edit(None, "http://b.example/", None));
        assert!(matches!(refused, Err(Refusal::Invalid(_))));
    }

    #[test]
    fn the_nearest_frequency_wins() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        let shown = || {
            let view = service.view();
            let station = &view["stations"][0];
            (
                station["frequency"].clone(),
                station["frequencySource"].clone(),
            )
        };
        service
            .save(edit(None, "http://a.example/", Some("usb")))
            .unwrap();
        assert_eq!(shown(), (Value::Null, Value::Null));

        let found = Found {
            name: Some("Looked up".to_string()),
            frequency: mhz("91.3"),
        };
        service.lookup.put("http://a.example/", found);
        assert_eq!(shown(), (json!("91.30"), json!("radio-browser")));
        assert_eq!(service.view()["stations"][0]["name"], "Looked up");
        assert_eq!(service.view()["stations"][0]["ownName"], Value::Null);

        service.tune("usb", mhz("87.5")).unwrap();
        assert_eq!(shown(), (json!("87.50"), json!("output")));
        assert_eq!(service.view()["outputs"][0]["frequency"], "87.50");

        let mut own = edit(Some(&only_id(&service)), "http://a.example/", Some("usb"));
        own.frequency = mhz("100.1");
        own.name = Some("Own".to_string());
        service.save(own).unwrap();
        assert_eq!(shown(), (json!("100.10"), json!("station")));
        assert_eq!(service.view()["stations"][0]["name"], "Own");

        service.tune("usb", None).unwrap();
        assert_eq!(service.view()["outputs"][0]["frequency"], Value::Null);
        assert!(service.tune("a/b", mhz("90")).is_err());
    }

    #[test]
    fn what_cannot_be_saved_is_not_done() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        std::fs::remove_dir_all(dir.path()).unwrap();
        let refused = service.save(edit(None, "http://a.example/", None));
        assert!(matches!(refused, Err(Refusal::Unsaved(_))));
        assert!(service.lock().saved.stations.is_empty());
    }
}
