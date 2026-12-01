//! The page and its API.

use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::guard::{Guard, Origin};
use crate::service::{Edit, Refusal, Service};
use crate::station::Frequency;

const PAGE: &str = include_str!("../../../pages/wall-radio.html");
const SCRIPT: &str = include_str!(concat!(env!("OUT_DIR"), "/wall-radio.js"));

pub const BODY_MAX: u64 = 16 * 1024;

/// Only this page's own script runs, it talks only to this service, and no
/// other page may frame it to steal clicks.
pub const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; \
                          connect-src 'self'; base-uri 'none'; form-action 'none'; \
                          frame-ancestors 'none'";

const HTML: &str = "text/html; charset=utf-8";
const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
const JSON: &str = "application/json";
const TEXT: &str = "text/plain; charset=utf-8";

const OK: u16 = 200;
const BAD_REQUEST: u16 = 400;
const FORBIDDEN: u16 = 403;
const NOT_FOUND: u16 = 404;
const SERVER_ERROR: u16 = 500;

#[derive(Clone, Copy, PartialEq)]
pub enum Method {
    Get,
    Post,
    Other,
}

pub struct Request {
    pub method: Method,
    pub path: String,
    pub from: Origin,
    pub body: String,
}

pub struct Reply {
    pub status: u16,
    pub kind: &'static str,
    pub body: String,
}

impl Reply {
    fn ok(kind: &'static str, body: impl Into<String>) -> Reply {
        Reply {
            status: OK,
            kind,
            body: body.into(),
        }
    }

    fn error(status: u16, reason: &str) -> Reply {
        Reply {
            status,
            kind: TEXT,
            body: format!("{reason}\n"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enable {
    id: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tune {
    output: String,
    frequency: Option<Frequency>,
}

fn parse<T: DeserializeOwned>(body: &str) -> Result<T, Refusal> {
    serde_json::from_str(body).map_err(|e| Refusal::Invalid(e.to_string()))
}

pub fn answer(service: &Service, guard: &Guard, request: &Request) -> Reply {
    let allowed = match request.method {
        Method::Get => guard.read(&request.from),
        Method::Post => guard.write(&request.from),
        Method::Other => Err("method not allowed"),
    };
    if let Err(reason) = allowed {
        return Reply::error(FORBIDDEN, reason);
    }

    let body = &request.body;
    let done = match (request.method, request.path.as_str()) {
        (Method::Get, "/") => return Reply::ok(HTML, PAGE),
        (Method::Get, "/wall-radio.js") => return Reply::ok(JAVASCRIPT, SCRIPT),
        (Method::Get, "/api/state") => Ok(()),
        (Method::Post, "/api/station") => parse::<Edit>(body).and_then(|e| service.save(e)),
        (Method::Post, "/api/enable") => {
            parse::<Enable>(body).and_then(|e| service.enable(&e.id, e.enabled))
        }
        (Method::Post, "/api/delete") => parse::<Delete>(body).and_then(|d| service.delete(&d.id)),
        (Method::Post, "/api/output") => {
            parse::<Tune>(body).and_then(|t| service.tune(&t.output, t.frequency))
        }
        _ => return Reply::error(NOT_FOUND, "not found"),
    };
    match done {
        Ok(()) => Reply::ok(JSON, service.view().to_string()),
        Err(refusal) => {
            let status = match refusal {
                Refusal::Invalid(_) => BAD_REQUEST,
                Refusal::Missing => NOT_FOUND,
                Refusal::Unsaved(_) => SERVER_ERROR,
            };
            Reply::error(status, &refusal.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::tests::service;
    use crate::testing::TempDir;
    use serde_json::Value;

    fn request(method: Method, path: &str, body: &str) -> Request {
        Request {
            method,
            path: path.to_string(),
            from: Origin {
                host: "localhost:5000".to_string(),
                content_type: "application/json".to_string(),
                ..Origin::default()
            },
            body: body.to_string(),
        }
    }

    const ADD: &str = r#"{"url": "http://a.example/", "name": "<img src=x>", "enabled": false}"#;

    #[test]
    fn serves_and_changes() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        let guard = Guard::new(&[]);
        let get = |path| answer(&service, &guard, &request(Method::Get, path, ""));
        let post = |path, body: &str| answer(&service, &guard, &request(Method::Post, path, body));

        assert_eq!(get("/").kind, HTML);
        assert_eq!(get("/wall-radio.js").kind, JAVASCRIPT);
        assert_eq!(get("/nothing").status, NOT_FOUND);

        let reply = post("/api/station", ADD);
        assert_eq!(reply.status, OK);
        // Served as JSON, never as markup; the page only makes text of it.
        assert_eq!(reply.kind, JSON);
        let state: Value = serde_json::from_str(&reply.body).unwrap();
        assert_eq!(state["stations"][0]["name"], "<img src=x>");
        let id = state["stations"][0]["id"].as_str().unwrap().to_string();

        let tune = r#"{"output": "usb", "frequency": "87.5"}"#;
        assert_eq!(post("/api/output", tune).status, OK);
        let off = format!(r#"{{"id": "{id}", "enabled": false}}"#);
        assert_eq!(post("/api/enable", &off).status, OK);
        let delete = format!(r#"{{"id": "{id}"}}"#);
        assert_eq!(post("/api/delete", &delete).status, OK);
        assert_eq!(post("/api/delete", &delete).status, NOT_FOUND);
    }

    #[test]
    fn refuses_nonsense() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        let guard = Guard::new(&[]);
        for body in [
            "",
            "[]",
            "{}",
            r#"{"url": "http://a.example/", "enabled": true, "x": 1}"#,
            r#"{"url": "file:///x", "enabled": true}"#,
            r#"{"url": "http://a.example/", "frequency": "1", "enabled": true}"#,
        ] {
            let reply = answer(
                &service,
                &guard,
                &request(Method::Post, "/api/station", body),
            );
            assert_eq!(reply.status, BAD_REQUEST, "{body}");
        }
    }

    #[test]
    fn a_foreign_page_changes_nothing() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        let guard = Guard::new(&[]);
        let refuse = |request: &Request| {
            assert_eq!(answer(&service, &guard, request).status, FORBIDDEN);
        };

        let mut origin = request(Method::Post, "/api/station", ADD);
        origin.from.origin = Some("http://evil.example".to_string());
        refuse(&origin);

        let mut form = request(Method::Post, "/api/station", ADD);
        form.from.content_type = "text/plain".to_string();
        refuse(&form);

        let mut rebound = request(Method::Get, "/api/state", "");
        rebound.from.host = "evil.example".to_string();
        refuse(&rebound);

        refuse(&request(Method::Other, "/api/station", ADD));
        assert_eq!(service.view()["stations"], Value::Array(Vec::new()));
    }

    #[test]
    fn a_get_changes_nothing() {
        let dir = TempDir::new();
        let service = service(&dir, "");
        let get = request(Method::Get, "/api/station", ADD);
        assert_eq!(answer(&service, &Guard::new(&[]), &get).status, NOT_FOUND);
    }

    /// Station names and titles are strangers' text: the pages may not build
    /// markup from strings.
    #[test]
    fn pages_write_text_nodes() {
        for page in [
            PAGE,
            SCRIPT,
            include_str!(concat!(env!("OUT_DIR"), "/radio.html")),
        ] {
            for sink in [
                "innerHTML",
                "outerHTML",
                "insertAdjacentHTML",
                "document.write",
            ] {
                assert!(!page.contains(sink), "{sink}");
            }
        }
    }
}
