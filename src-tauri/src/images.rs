//! Pictures from the web for Channel info. A channel's description can link
//! to images, and the person can choose to show one. The page's CSP allows
//! no remote images, so the picture is fetched here and handed to the page,
//! which shows it from a blob: address.
//!
//! The address comes from a voice server's channel description, so it is
//! treated as hostile: http or https only, no user name or password, at most
//! MAX_REDIRECTS redirects each checked the same way, and never a host on the
//! person's own computer or network (a description must not be able to make
//! the app probe it). Host names are resolved by `PublicOnly`, which refuses
//! a name with any non-public address and gives reqwest only the addresses it
//! checked, so a name cannot resolve to a public address for the check and a
//! private one for the connection. No proxy, cookies, credentials or Referer;
//! the body is capped at MAX_BYTES and must be a PNG, JPEG, GIF or WebP by its
//! first bytes, whatever its Content-Type says.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde::Serialize;
use tauri::Url;
use tauri_plugin_http::reqwest;

use crate::links::web_link;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// For the whole fetch, redirects included.
const TIMEOUT: Duration = Duration::from_secs(15);
const USER_AGENT: &str = "Mozilla/5.0";
/// Enough of the start of a file to tell the four formats apart.
const SNIFF_LEN: usize = 12;

/// A fetched picture: its type, from its first bytes, and the bytes in base64.
#[derive(Serialize)]
pub struct Picture {
    #[serde(rename = "type")]
    kind: &'static str,
    data: String,
}

/// Whether an address is out on the internet: not this computer, the local
/// network, link-local, unspecified, multicast or otherwise reserved. IPv6
/// addresses that carry an IPv4 address (mapped, compatible, NAT64, 6to4) are
/// judged by that address.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(a == 0 // "this network", 0.0.0.0 included
        || a == 10
        || a == 127
        || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19)) // benchmarking
        || a >= 224) // multicast, reserved and broadcast
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    let embedded = |high: u16, low: u16| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low));
    match segments {
        // Unspecified, loopback and IPv4-compatible (::a.b.c.d).
        [0, 0, 0, 0, 0, 0, high, low] => high != 0 && is_public_v4(embedded(high, low)),
        // IPv4-mapped (::ffff:a.b.c.d) and NAT64 (64:ff9b::a.b.c.d).
        [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => {
            is_public_v4(embedded(high, low))
        }
        // 6to4.
        [0x2002, high, low, ..] => is_public_v4(embedded(high, low)),
        [first, ..] => {
            !(first & 0xff00 == 0xff00 // multicast
                || first & 0xfe00 == 0xfc00 // unique local
                || first & 0xffc0 == 0xfe80 // link-local
                || first & 0xffc0 == 0xfec0) // site-local, deprecated
        }
    }
}

/// `url` if it may be fetched: a web link (see links.rs) whose host, when it
/// is an IP address, is public. Host names are checked when they resolve.
pub fn checked_hop(url: Url) -> Option<Url> {
    let url = web_link(url.as_str())?;
    // The parser has already rewritten other spellings of an IPv4 address
    // (0x7f.1, 2130706433) as dotted decimal, and puts IPv6 in brackets.
    let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']');
    let public = host.parse::<IpAddr>().map_or(true, is_public);
    public.then_some(url)
}

/// Where a redirect from `from` to `location` leads, if it may be followed.
pub fn redirect_target(from: &Url, location: &str) -> Option<Url> {
    checked_hop(from.join(location).ok()?)
}

/// The type of an image from its first bytes: PNG, JPEG, GIF or WebP. Nothing
/// else, SVG least of all, is ever shown.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= SNIFF_LEN && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Resolves host names for the picture fetch, refusing any name with an
/// address that is not public. reqwest connects only to what this returns.
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if addrs.is_empty() || !addrs.iter().all(|addr| is_public(addr.ip())) {
                return Err("That address is not on the internet.".into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

async fn fetch(url: Url) -> Result<Picture, String> {
    let failed = |_| "The picture could not be loaded.".to_string();
    let client = reqwest::Client::builder()
        .dns_resolver(Arc::new(PublicOnly))
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .no_proxy()
        .user_agent(USER_AGENT)
        .build()
        .map_err(failed)?;

    let mut url = checked_hop(url).ok_or("Unsupported link")?;
    let mut response = None;
    for _ in 0..=MAX_REDIRECTS {
        let answer = client
            .get(url.clone())
            .header(reqwest::header::ACCEPT, "image/png,image/jpeg,image/gif,image/webp")
            .send()
            .await
            .map_err(failed)?;
        if !answer.status().is_redirection() {
            response = Some(answer);
            break;
        }
        let location = answer.headers().get(reqwest::header::LOCATION).and_then(|value| value.to_str().ok());
        url = location.and_then(|location| redirect_target(&url, location)).ok_or("Unsupported link")?;
    }
    let mut response = response.ok_or("Too many redirects")?;
    if !response.status().is_success() {
        return Err(format!("The server answered {}.", response.status().as_u16()));
    }
    if response.content_length().is_some_and(|length| length > MAX_BYTES as u64) {
        return Err("The picture is too large.".into());
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err("The picture is too large.".into());
        }
        bytes.extend_from_slice(&chunk);
        // Stop early when the start is already not a picture.
        if bytes.len() >= SNIFF_LEN && sniff(&bytes).is_none() {
            break;
        }
    }
    let kind = sniff(&bytes).ok_or("That is not a picture.")?;
    Ok(Picture { kind, data: base64::engine::general_purpose::STANDARD.encode(&bytes) })
}

/// Fetches a picture linked from a channel's description. See the module
/// comment for what is refused.
#[tauri::command]
pub async fn load_image(url: String) -> Result<Picture, String> {
    let url = Url::parse(&url).map_err(|_| "Unsupported link".to_string())?;
    tokio::time::timeout(TIMEOUT, fetch(url))
        .await
        .unwrap_or_else(|_| Err("The picture took too long to load.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn public_addresses() {
        for text in ["1.1.1.1", "8.8.8.8", "93.184.216.34", "172.32.0.1", "100.128.0.1", "2606:4700::1111", "::ffff:8.8.8.8", "64:ff9b::808:808", "2002:808:808::1"] {
            assert!(is_public(ip(text)), "{text}");
        }
    }

    #[test]
    fn local_and_reserved_addresses() {
        for text in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "198.18.0.1",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "fec0::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
            "::ffff:0.0.0.0",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:c0a8:101::1",
        ] {
            assert!(!is_public(ip(text)), "{text}");
        }
    }

    #[test]
    fn hops_must_be_public_web_links() {
        let hop = |text: &str| checked_hop(Url::parse(text).unwrap());
        assert!(hop("https://example.com/a.png").is_some());
        assert!(hop("http://93.184.216.34/a.png").is_some());
        assert!(hop("http://127.0.0.1:8080/a.png").is_none());
        assert!(hop("http://[::1]/a.png").is_none());
        assert!(hop("http://[::ffff:7f00:1]/a.png").is_none());
        assert!(hop("http://0x7f.1/a.png").is_none(), "other spellings of 127.0.0.1");
        assert!(hop("http://2130706433/a.png").is_none());
        assert!(hop("http://192.168.1.1/a.png").is_none());
        assert!(hop("https://user:pw@example.com/a.png").is_none());
        assert!(hop("file:///etc/passwd").is_none());
        assert!(hop("ftp://example.com/a.png").is_none());
    }

    #[test]
    fn redirects_are_checked() {
        let from = Url::parse("https://example.com/images/a.png").unwrap();
        assert_eq!(redirect_target(&from, "b.png").unwrap().as_str(), "https://example.com/images/b.png");
        assert_eq!(redirect_target(&from, "//cdn.example.net/c.png").unwrap().as_str(), "https://cdn.example.net/c.png");
        assert_eq!(redirect_target(&from, "http://example.org/d.png").unwrap().as_str(), "http://example.org/d.png");
        assert!(redirect_target(&from, "http://localhost.invalid@127.0.0.1/").is_none());
        assert!(redirect_target(&from, "http://10.0.0.1/").is_none());
        assert!(redirect_target(&from, "http://[fe80::1]/").is_none());
        assert!(redirect_target(&from, "file:///etc/passwd").is_none());
        assert!(redirect_target(&from, "javascript:alert(1)").is_none());
        assert!(redirect_target(&from, "https://user@example.com/").is_none());
    }

    #[test]
    fn sniffs_the_four_formats() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), Some("image/png"));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0, 0, 0x10]), Some("image/jpeg"));
        assert_eq!(sniff(b"GIF89a\x01\0\x01\0"), Some("image/gif"));
        assert_eq!(sniff(b"GIF87a\x01\0\x01\0"), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\x24\0\0\0WEBPVP8 "), Some("image/webp"));
    }

    #[test]
    fn refuses_everything_else() {
        for bytes in [
            &b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"[..],
            b"<?xml version=\"1.0\"?><svg/>",
            b"<!DOCTYPE html><html>",
            b"RIFF\x24\0\0\0WAVEfmt ",
            b"RIFF",
            b"\x89PNG",
            b"GIF8",
            b"",
        ] {
            assert_eq!(sniff(bytes), None, "{:?}", String::from_utf8_lossy(bytes));
        }
    }
}
