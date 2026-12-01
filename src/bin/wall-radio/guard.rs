//! There is no login: whoever reaches the port may use the radio. What must
//! not work is a web page elsewhere driving it through a visitor's browser, by
//! sending a request here or by rebinding its own name to this address. So
//! the Host has to be one of ours and anything but a read same-origin.

use std::net::IpAddr;

use crate::station::bare_host;

pub struct Guard {
    hosts: Vec<String>,
}

/// The parts of a request that say where it came from.
#[derive(Default)]
pub struct Origin {
    pub host: String,
    pub origin: Option<String>,
    pub fetch_site: Option<String>,
    pub content_type: String,
}

impl Guard {
    pub fn new(extra: &[String]) -> Guard {
        let mut hosts = vec!["localhost".to_string()];
        if let Ok(own) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            let own = own.trim().to_lowercase();
            hosts.push(format!("{own}.local"));
            hosts.push(own);
        }
        hosts.extend(extra.iter().map(|h| h.trim().to_lowercase()));
        hosts.retain(|h| !h.is_empty());
        Guard { hosts }
    }

    /// A name that can be rebound has to be known. A bare address cannot be.
    pub fn read(&self, from: &Origin) -> Result<(), &'static str> {
        let host = bare_host(&from.host).to_lowercase();
        if host.parse::<IpAddr>().is_ok() || self.hosts.contains(&host) {
            return Ok(());
        }
        Err("unknown host")
    }

    /// The JSON type alone stops a plain form, and makes a browser ask first
    /// before any cross-site script may send it.
    pub fn write(&self, from: &Origin) -> Result<(), &'static str> {
        self.read(from)?;
        if !matches!(
            from.fetch_site.as_deref(),
            None | Some("same-origin" | "none")
        ) {
            return Err("cross-site request");
        }
        if let Some(origin) = &from.origin {
            let authority = origin.split_once("://").map_or("", |(_, rest)| rest);
            if !authority.eq_ignore_ascii_case(&from.host) {
                return Err("cross-site request");
            }
        }
        let kind = from.content_type.split(';').next().unwrap_or("").trim();
        if !kind.eq_ignore_ascii_case("application/json") {
            return Err("the request must be application/json");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> Guard {
        Guard::new(&["Radio.lan".to_string()])
    }

    fn json(host: &str) -> Origin {
        Origin {
            host: host.to_string(),
            content_type: "application/json; charset=utf-8".to_string(),
            ..Origin::default()
        }
    }

    #[test]
    fn knows_its_hosts() {
        for host in [
            "localhost:5000",
            "127.0.0.1:5000",
            "[::1]:5000",
            "192.168.1.5",
            "RADIO.lan",
        ] {
            assert!(guard().read(&json(host)).is_ok(), "{host}");
        }
        for host in [
            "",
            "evil.example",
            "localhost.evil.example",
            "127.0.0.1.evil.example",
        ] {
            assert!(guard().read(&json(host)).is_err(), "{host}");
            assert!(guard().write(&json(host)).is_err(), "{host}");
        }
    }

    #[test]
    fn lets_its_own_page_write() {
        let mut from = json("192.168.1.5:5000");
        from.origin = Some("http://192.168.1.5:5000".to_string());
        from.fetch_site = Some("same-origin".to_string());
        assert!(guard().write(&from).is_ok());
        // Not a browser at all.
        assert!(guard().write(&json("localhost:5000")).is_ok());
    }

    #[test]
    fn refuses_other_sites() {
        for origin in [
            "http://evil.example",
            "null",
            "http://localhost:5001",
            "http://localhost:5000.evil.example",
            "",
        ] {
            let mut from = json("localhost:5000");
            from.origin = Some(origin.to_string());
            assert!(guard().write(&from).is_err(), "{origin}");
        }
        for site in ["cross-site", "same-site", ""] {
            let mut from = json("localhost:5000");
            from.fetch_site = Some(site.to_string());
            assert!(guard().write(&from).is_err(), "{site}");
        }
        let mut rebound = json("evil.example");
        rebound.origin = Some("http://evil.example".to_string());
        rebound.fetch_site = Some("same-origin".to_string());
        assert!(guard().write(&rebound).is_err());
    }

    #[test]
    fn refuses_form_types() {
        for kind in [
            "",
            "text/plain",
            "application/x-www-form-urlencoded",
            "text/plain; application/json",
        ] {
            let mut from = json("localhost:5000");
            from.content_type = kind.to_string();
            assert!(guard().write(&from).is_err(), "{kind}");
        }
    }
}
