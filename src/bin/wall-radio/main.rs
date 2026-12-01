//! Plays internet radio on the sinks of one user's audio session.
//!
//! Runs in that user's systemd instance, next to PipeWire. The panel service
//! asks it over HTTP what is playing and has no part in the audio itself.

// The socket to mpv is Unix only, and with it whatever only that uses.
#![cfg_attr(not(unix), allow(dead_code, clippy::drop_non_drop))]

mod config;
mod guard;
mod ipc;
mod lookup;
mod outputs;
mod player;
mod service;
mod station;
mod store;
#[cfg(test)]
mod testing;
mod web;

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use config::Config;
use guard::{Guard, Origin};
use lookup::Lookup;
use outputs::Outputs;
use player::{Player, Setup};
use service::Service;
use store::Store;
use web::{Method, Request};

const RESTART_DELAY: Duration = Duration::from_secs(3);
const LOOKUP_EVERY: Duration = Duration::from_secs(60);
/// So that one slow client does not keep the others waiting.
const WEB_THREADS: usize = 4;

/// A directory systemd made for the unit, or one under the current directory.
fn directory(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(|| PathBuf::from(fallback), PathBuf::from)
}

fn run() -> Result<(), String> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("usage: wall-radio <config.json>")?;
    let cfg = Config::load(&PathBuf::from(path))?;

    let state_dir = directory("STATE_DIRECTORY", "wall-radio-state");
    let sockets = directory("RUNTIME_DIRECTORY", "wall-radio-state/run");
    for dir in [&state_dir, &sockets] {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }

    // Before anything plays: a second instance must not get that far.
    let server = tiny_http::Server::http((cfg.listen.as_str(), cfg.port))
        .map_err(|e| format!("cannot listen on {}:{}: {e}", cfg.listen, cfg.port))?;

    let store = Store::new(&state_dir);
    let saved = store.load(cfg.import_homeradio.as_deref())?;
    let player = Player::new(Setup {
        mpv: "mpv".into(),
        sockets,
        restart_delay: RESTART_DELAY,
    });
    let lookup = if cfg.lookup {
        Lookup::start(&state_dir)
    } else {
        Lookup::off()
    };
    let guard = Guard::new(&cfg.allowed_hosts);
    let service = Service::start(cfg.stations, saved, store, player, lookup, Outputs::watch());

    let shared = Arc::new((server, service, guard));
    for _ in 0..WEB_THREADS {
        let shared = shared.clone();
        thread::spawn(move || {
            let (server, service, guard) = &*shared;
            for request in server.incoming_requests() {
                handle(request, service, guard);
            }
        });
    }
    loop {
        thread::sleep(LOOKUP_EVERY);
        shared.1.look_up();
    }
}

fn handle(mut raw: tiny_http::Request, service: &Service, guard: &Guard) {
    let header = |raw: &tiny_http::Request, name: &'static str| {
        raw.headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.to_string())
    };
    let request = Request {
        method: match raw.method() {
            tiny_http::Method::Get => Method::Get,
            tiny_http::Method::Post => Method::Post,
            _ => Method::Other,
        },
        path: raw.url().split('?').next().unwrap_or("").to_string(),
        from: Origin {
            host: header(&raw, "Host").unwrap_or_default(),
            origin: header(&raw, "Origin"),
            fetch_site: header(&raw, "Sec-Fetch-Site"),
            content_type: header(&raw, "Content-Type").unwrap_or_default(),
        },
        body: {
            // Cut short or not UTF-8, it fails to parse and is refused.
            let mut body = Vec::new();
            let _ = raw.as_reader().take(web::BODY_MAX).read_to_end(&mut body);
            String::from_utf8(body).unwrap_or_default()
        },
    };

    let reply = web::answer(service, guard, &request);
    let mut response = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
    for (name, value) in [
        ("Content-Type", reply.kind),
        ("Cache-Control", "no-store"),
        ("Content-Security-Policy", web::POLICY),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
    ] {
        response.add_header(tiny_http::Header::from_bytes(name, value).unwrap());
    }
    let _ = raw.respond(response);
}

fn main() {
    if let Err(err) = run() {
        eprintln!("{err}");
        std::process::exit(2);
    }
}
