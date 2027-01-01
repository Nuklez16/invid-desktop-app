//! Who may use the API: a program that shows the key, and never a web page.
use crate::{key::ApiKey, ops::Refusal};
use hyper::{HeaderMap, StatusCode, header};
use std::net::IpAddr;

pub struct Guard {
    pub key: ApiKey,
    /// Other computers were let in (`--allow-remote`).
    pub remote: bool,
    /// A name for this computer to take (`--allow-host`).
    pub name: Option<String>,
}

impl Guard {
    pub fn check(&self, headers: &HeaderMap) -> Result<(), Refusal> {
        // Browsers send it, and nothing here is for them.
        if headers.contains_key(header::ORIGIN) {
            return Err(Refusal::new(
                StatusCode::FORBIDDEN,
                "origin",
                "Web pages can't use this API.",
            ));
        }
        let mut hosts = headers.get_all(header::HOST).iter();
        let host = hosts.next().and_then(|h| h.to_str().ok());
        if hosts.next().is_some() || !host.is_some_and(|h| self.here(h)) {
            return Err(Refusal::new(
                StatusCode::FORBIDDEN,
                "host",
                "Use this API at its IP address or localhost, or start invid-bot with --allow-host.",
            ));
        }
        let mut shown = headers.get_all(header::AUTHORIZATION).iter();
        let key = shown.next().and_then(|v| {
            let (scheme, key) = v.as_bytes().split_at_checked(7)?;
            scheme.eq_ignore_ascii_case(b"Bearer ").then_some(key)
        });
        if shown.next().is_some() || !key.is_some_and(|key| self.key.is(key)) {
            return Err(Refusal::new(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Send the API key: Authorization: Bearer <key>. It is in the state folder.",
            ));
        }
        Ok(())
    }

    /// A web page can have its own name lead here, but not an IP address or
    /// localhost.
    fn here(&self, host: &str) -> bool {
        let name = match host.strip_prefix('[') {
            Some(rest) => match rest.split_once(']') {
                Some((ip, port)) if port.is_empty() || is_port(port) => ip,
                _ => return false,
            },
            None => match host.split_once(':') {
                Some((name, _)) if is_port(&host[name.len()..]) => name,
                Some(_) => return false,
                None => host,
            },
        };
        let named = |known: &str| name.eq_ignore_ascii_case(known);
        named("localhost")
            || self.name.as_deref().is_some_and(named)
            || (name.parse::<IpAddr>()).is_ok_and(|ip| ip.is_loopback() || self.remote)
    }
}

fn is_port(text: &str) -> bool {
    (text.strip_prefix(':')).is_some_and(|p| p.parse::<u16>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(guard: &Guard, headers: &[(&'static str, &str)]) -> Result<(), &'static str> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(*name, value.parse().unwrap());
        }
        guard.check(&map).map_err(|r| r.code)
    }

    #[test]
    fn only_a_local_program_with_the_key_gets_in() {
        let mut guard = Guard {
            key: ApiKey::make().unwrap(),
            remote: false,
            name: None,
        };
        let right = format!("Bearer {}", guard.key.text());
        let wrong = format!("Bearer {}", ApiKey::make().unwrap().text());
        let bare = guard.key.text().to_owned();
        let host = ("host", "127.0.0.1:7087");
        assert_eq!(asked(&guard, &[host, ("authorization", &right)]), Ok(()));
        let lower = right.replace("Bearer", "bearer");
        assert_eq!(asked(&guard, &[host, ("authorization", &lower)]), Ok(()));
        for shown in [&wrong[..], &bare, "", "Bearer ", "Bearer"] {
            let asked = asked(&guard, &[host, ("authorization", shown)]);
            assert_eq!(asked, Err("unauthorized"), "{shown}");
        }
        assert_eq!(asked(&guard, &[host]), Err("unauthorized"));
        let twice = [host, ("authorization", &right), ("authorization", &wrong)];
        assert_eq!(asked(&guard, &twice), Err("unauthorized"));
        for origin in ["null", "http://127.0.0.1:7087", ""] {
            let page = [host, ("authorization", &right), ("origin", origin)];
            assert_eq!(asked(&guard, &page), Err("origin"));
        }
        let at = |guard: &Guard, h: &str| asked(guard, &[("host", h), ("authorization", &right)]);
        for ok in [
            "localhost",
            "LOCALHOST:1",
            "127.0.0.1",
            "127.9.9.9:80",
            "[::1]:7087",
            "[::1]",
        ] {
            assert_eq!(at(&guard, ok), Ok(()), "{ok}");
        }
        let elsewhere = [
            "",
            "evil.example",
            "localhost.evil.example",
            "127.0.0.1.evil.example:7087",
            "192.168.1.4:7087",
            "0.0.0.0",
            "[::1",
            "[::1]x",
            "localhost:x",
            "::1",
        ];
        for bad in elsewhere {
            assert_eq!(at(&guard, bad), Err("host"), "{bad}");
        }
        assert_eq!(asked(&guard, &[("authorization", &right)]), Err("host"));
        let two = [host, ("host", "evil.example"), ("authorization", &right)];
        assert_eq!(asked(&guard, &two), Err("host"));
        guard.remote = true;
        assert_eq!(at(&guard, "192.168.1.4:7087"), Ok(()));
        assert_eq!(at(&guard, "evil.example:7087"), Err("host"));
        guard.name = Some("bot".into());
        assert_eq!(at(&guard, "Bot:7087"), Ok(()));
        assert_eq!(at(&guard, "bot.evil.example"), Err("host"));
    }
}
