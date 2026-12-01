//! The radio panel: what plays on which output.
//!
//! The playing is done by `wall-radio`, in the session of the user that owns
//! the sound hardware. This service only asks it over HTTP, and hands the page
//! the fields it draws. Stream URLs stay out, since some carry credentials.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::config::Radio;
use crate::feed::{self, Feed};

pub fn spawn(cfg: Radio) -> Arc<Feed> {
    let handle = Arc::new(Feed::new(cfg.poll_seconds));
    let feed = handle.clone();
    std::thread::spawn(move || {
        let url = format!("{}/api/state", cfg.url.trim_end_matches('/'));
        feed::poll_forever(feed, move || url.clone(), |body| shape(&body));
    });
    handle
}

fn row(station: &Value) -> Value {
    json!({
        "name": station["name"],
        "frequency": station["frequency"],
        "frequencySource": station["frequencySource"],
        "status": station["runtime"]["status"],
        "title": station["runtime"]["title"],
        "error": station["runtime"]["lastError"],
    })
}

/// Stations grouped by output: the sinks that exist first, then any a station
/// names that is not there, or the default output. Null if this is not the
/// radio service's answer at all.
fn shape(body: &Value) -> Value {
    let (Some(stations), Some(sinks)) = (body["stations"].as_array(), body["outputs"].as_array())
    else {
        return Value::Null;
    };
    let on = |output: &Value| -> Vec<Value> {
        stations
            .iter()
            .filter(|s| s["output"] == *output)
            .map(row)
            .collect()
    };

    let mut outputs = Vec::new();
    let mut seen = Vec::new();
    for sink in sinks {
        outputs.push(json!({
            "label": sink["label"],
            "frequency": sink["frequency"],
            "present": true,
            "stations": on(&sink["name"]),
        }));
        seen.push(&sink["name"]);
    }

    for station in stations {
        let name = &station["output"];
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        outputs.push(json!({
            "label": name.as_str().unwrap_or("Default output"),
            "frequency": null,
            "present": name.is_null(),
            "stations": on(name),
        }));
    }
    json!({"outputs": outputs, "error": body["outputError"]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_stations_by_output() {
        let body = json!({
            "outputs": [
                {"name": "usb", "label": "USB", "frequency": "87.50"},
                {"name": "pci", "label": "PCI", "frequency": null},
            ],
            "stations": [
                {"name": "A", "output": "usb", "url": "http://secret/",
                 "runtime": {"status": "playing", "title": "T"}},
                {"name": "B", "output": "gone", "runtime": {"status": "restarting"}},
                {"name": "C", "output": null, "runtime": {"status": "stopped"}},
            ],
        });
        let shaped = shape(&body);
        let outputs = shaped["outputs"].as_array().unwrap();
        assert_eq!(outputs.len(), 4);
        assert_eq!(outputs[0]["stations"][0]["title"], "T");
        assert_eq!(outputs[1]["stations"], json!([]));
        assert_eq!(outputs[2]["label"], "gone");
        assert_eq!(outputs[2]["present"], false);
        assert_eq!(outputs[3]["label"], "Default output");
        assert_eq!(outputs[3]["present"], true);
        assert!(!shaped.to_string().contains("secret"));
    }

    #[test]
    fn rejects_a_foreign_answer() {
        assert!(shape(&json!({"hello": 1})).is_null());
        assert!(shape(&json!([])).is_null());
    }
}
