//! Short invite links: `https://voice.invid.au/invite/<code>`, which the
//! website keeps in place of an `invid://` link (docs/adr/0010). The site is
//! asked what one stands for, and from there it is that link and nothing
//! else. Only Invid's own hosts are ever asked, whatever a pasted text names.
use crate::{account::site_api, invite::Link, migration::NativeProfile};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// The one host whose invite pages are read, and the site that is asked
/// about them. The same path on `invid.au` is not an invite link.
const VOICE: (&str, &str) = ("voice.invid.au", "invid.au");
/// The development site, which is both.
const DEV: (&str, &str) = ("dev.invid.au", "dev.invid.au");
/// Whether this build makes its links on the development site: one built with
/// INVID_LINK_SITE=dev.invid.au.
const FOR_DEV: bool = option_env!("INVID_LINK_SITE").is_some();

/// Where links are made, and on which host they must then be.
fn site() -> (&'static str, &'static str) {
    if FOR_DEV { DEV } else { VOICE }
}

/// Released builds don't know the development site.
fn pages(dev: bool) -> &'static [(&'static str, &'static str)] {
    if dev { &[VOICE, DEV] } else { &[VOICE] }
}

/// The longest text read as a short link.
const MAX: usize = 512;

/// A short link: the site that keeps it, and its code. The code lets people
/// in as the invite does, so Debug leaves it out.
#[derive(Clone, PartialEq, Eq)]
pub struct Short {
    site: &'static str,
    code: Zeroizing<String>,
}

impl std::fmt::Debug for Short {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Short({})", self.site)
    }
}

/// The host's entry and what follows `/invite/`, for an address of an invite
/// page. `dev` also takes the development site's.
fn page(text: &str, dev: bool) -> Option<(&'static str, &str)> {
    let text = text.trim();
    let strip = |text: &'_ str, start: &str| {
        (text.get(..start.len())).is_some_and(|t| t.eq_ignore_ascii_case(start))
    };
    let rest = ["https://", "http://"]
        .into_iter()
        .find(|scheme| strip(text, scheme))
        .map_or(text, |scheme| &text[scheme.len()..]);
    let (host, path) = rest.split_once('/')?;
    let (_, site) = pages(dev)
        .iter()
        .find(|(page, _)| host.eq_ignore_ascii_case(page))?;
    Some((site, path.strip_prefix("invite/")?))
}

/// Whether a text is meant as a short link, well formed or not.
pub fn is_short(text: &str) -> bool {
    page(text, FOR_DEV).is_some()
}

impl Short {
    /// Reads a short link, with or without `https://`. What a chat or a
    /// tracker adds after a `?` or `#` is left out.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX {
            return None;
        }
        let (site, rest) = page(text, FOR_DEV)?;
        let code = rest.split(['?', '#']).next()?;
        let code = code.strip_suffix('/').unwrap_or(code);
        is_code(code).then(|| Self {
            site,
            code: Zeroizing::new(code.to_owned()),
        })
    }
}

/// The site makes 8 characters; others are left to it to refuse.
fn is_code(text: &str) -> bool {
    (4..=32).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Why the site gave no link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// It has no such link, or no longer.
    Gone,
    /// Too many asked from this network lately.
    Busy,
    /// It can't be reached, or answered something else.
    Unavailable,
}

fn failed(status: u16) -> LinkError {
    match status {
        404 => LinkError::Gone,
        429 => LinkError::Busy,
        _ => LinkError::Unavailable,
    }
}

/// The link a short one stands for.
pub async fn resolve(short: &Short) -> Result<Link, LinkError> {
    let path = format!("/api/voice/invites/{}", *short.code);
    let answer = site_api(short.site, "GET", &path, None, None).await;
    let (status, body) = answer.map_err(|_| LinkError::Unavailable)?;
    if status != 200 {
        return Err(failed(status));
    }
    read(&body).ok_or(LinkError::Unavailable)
}

fn read(body: &Value) -> Option<Link> {
    let text = |key: &str| body[key].as_str();
    // Held to the same rules as a link someone sent.
    let (address, fp, token) = (text("address")?, text("fingerprint")?, text("token")?);
    let address = address.replace('[', "%5B").replace(']', "%5D");
    Link::parse(&format!("invid://join?a={address}&fp={fp}&t={token}"))
}

/// What the site answers when it makes a link, if it can be handed out: its
/// address is one this app reads back.
fn made(body: &Value) -> Option<(String, Option<String>)> {
    let url = body["url"]
        .as_str()
        .filter(|url| url.starts_with("https://"))?;
    let (host, _) = site();
    let ours = (url["https://".len()..].split_once('/')).is_some_and(|(at, _)| at == host);
    (ours && Short::parse(url).is_some()).then_some(())?;
    Some((url.to_owned(), body["secret"].as_str().map(str::to_owned)))
}

/// What is kept of a short link made here, to take it down again.
const KEPT: &str = "\0link\0";
/// The most kept. Past it a link still works, and ends by itself.
const KEPT_MAX: usize = 500;

fn slot(token: &str, url: &str) -> String {
    format!("{KEPT}{token}\0{url}")
}

/// Whether a key of the kept invites is a short link's.
pub(crate) fn is_kept(key: &str) -> bool {
    key.starts_with(KEPT)
}

impl NativeProfile {
    /// The short link for one of a server's invites, which ends at `ends`
    /// (ms). The same invite gets the same one each time. Its secret, given
    /// to whoever asked first, is kept with the invites (sealed).
    pub async fn short_link(&self, link: &Link, ends: Option<u64>) -> Result<String, LinkError> {
        let mut body =
            json!({"address":link.endpoint(),"fingerprint":link.hex(),"token":link.token()});
        if let Some(ends) = ends {
            body["expiresAt"] = ends.into();
        }
        let answer = site_api(site().1, "POST", "/api/voice/invites", None, Some(&body)).await;
        let (status, body) = answer.map_err(|_| LinkError::Unavailable)?;
        if !matches!(status, 200 | 201) {
            return Err(failed(status));
        }
        let (url, secret) = made(&body).ok_or(LinkError::Unavailable)?;
        if let Some(secret) = secret {
            // Not kept, the link still works; it then ends by itself.
            let _ = self.change_invites(|kept| {
                if kept.keys().filter(|key| is_kept(key)).count() < KEPT_MAX {
                    kept.insert(slot(link.token(), &url), secret);
                }
            });
        }
        Ok(url)
    }

    /// Takes down the short links made here for these invites, which are
    /// over. One the site can't be told about now is kept for another time.
    pub async fn drop_short_links(&self, tokens: &[String]) {
        let Ok(kept) = self.kept_invites() else {
            return;
        };
        for (key, secret) in kept {
            let Some((token, url)) = key.strip_prefix(KEPT).and_then(|k| k.split_once('\0')) else {
                continue;
            };
            if !tokens.iter().any(|t| t == token) {
                continue;
            }
            let gone = match Short::parse(url) {
                Some(short) => {
                    let path = format!("/api/voice/invites/{}", *short.code);
                    let answer = site_api(short.site, "DELETE", &path, Some(&secret), None).await;
                    // A refusal would be the same again; the site itself
                    // being in trouble would not.
                    matches!(answer, Ok((status, _)) if status != 429 && status < 500)
                }
                None => true,
            };
            if gone {
                let _ = self.change_invites(|kept| {
                    kept.remove(&key);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invite::tests::{FP, TOKEN};

    #[test]
    fn short_links_are_read_from_invids_hosts_alone() {
        for (text, site) in [
            ("https://voice.invid.au/invite/hT7kQm4x", "invid.au"),
            (" voice.invid.au/invite/hT7kQm4x ", "invid.au"),
            ("HTTPS://Voice.Invid.AU/invite/hT7kQm4x/", "invid.au"),
            (
                "http://voice.invid.au/invite/hT7kQm4x?utm_source=x",
                "invid.au",
            ),
            ("voice.invid.au/invite/hT7kQm4x#top", "invid.au"),
        ] {
            assert!(is_short(text), "{text}");
            let short = Short::parse(text).unwrap();
            assert_eq!(
                (short.site, short.code.as_str()),
                (site, "hT7kQm4x"),
                "{text}"
            );
            assert!(!format!("{short:?}").contains("hT7k"));
        }
        // Never another host, however it is dressed up.
        for text in [
            // The main site has no such pages.
            "https://invid.au/invite/hT7kQm4x",
            "invid.au/invite/hT7kQm4x",
            "https://www.invid.au/invite/hT7kQm4x",
            "https://evil.example/invite/hT7kQm4x",
            "https://voice.invid.au.evil.example/invite/hT7kQm4x",
            "https://evil.example/voice.invid.au/invite/hT7kQm4x",
            "https://voice.invid.au@evil.example/invite/hT7kQm4x",
            "https://voice.invid.au:8443/invite/hT7kQm4x",
            "https://evil.example?voice.invid.au/invite/hT7kQm4x",
            "https://evil.example\\@voice.invid.au/invite/hT7kQm4x",
            "ftp://voice.invid.au/invite/hT7kQm4x",
            "https://https://voice.invid.au/invite/hT7kQm4x",
            "https://invid.com.au/invite/hT7kQm4x",
            "voice.invid.au",
            "voice.invid.au:9987",
            "https://invid.au/teams/invite/hT7kQm4x",
            "https://invid.au/Invite/hT7kQm4x",
            "é://voice.invid.au",
            "",
        ] {
            assert!(!is_short(text) && Short::parse(text).is_none(), "{text}");
        }
        // The development site only in a build made for it.
        let dev = "https://dev.invid.au/invite/hT7kQm4x";
        assert_eq!(page(dev, true), Some(("dev.invid.au", "hT7kQm4x")));
        assert_eq!(page(dev, false), None);
        // Meant as one, but broken: said so, and not asked for.
        for text in [
            "voice.invid.au/invite/",
            "voice.invid.au/invite/abc",
            "voice.invid.au/invite/hT7k Qm4x",
            "voice.invid.au/invite/hT7kQm4x/more",
            "voice.invid.au/invite/../api/x",
            "voice.invid.au/invite/hT7k%2Fx",
        ] {
            assert!(is_short(text) && Short::parse(text).is_none(), "{text}");
        }
        let long = format!("voice.invid.au/invite/hT7kQm4x?{}", "a".repeat(MAX));
        assert!(Short::parse(&long).is_none());
    }

    #[test]
    fn what_the_site_answers_is_held_to_the_rules_of_a_link() {
        for (host, port) in [("voice.example.org", 9987), ("2001:db8::7", 9000)] {
            let link = Link::new(host, port, FP, TOKEN).unwrap();
            let body = json!({"success":true,"address":link.endpoint(),"fingerprint":link.hex(),"token":TOKEN});
            assert_eq!(read(&body), Some(link));
        }
        let good = json!({"address":"home:9987","fingerprint":"ab".repeat(32),"token":TOKEN});
        assert!(read(&good).is_some());
        for (key, value) in [
            ("address", json!("home/x")),
            ("address", json!("home&t=x")),
            ("address", json!(null)),
            ("fingerprint", json!("ab")),
            ("token", json!("short")),
            ("token", json!(format!("{TOKEN}&t={TOKEN}"))),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            assert_eq!(read(&bad), None, "{bad}");
        }
        assert_eq!(read(&Value::Null), None);
    }

    #[test]
    fn only_a_link_the_app_reads_back_is_handed_out() {
        let url = format!("https://{}/invite/hT7kQm4x", site().0);
        let answer = |url: &str| made(&json!({"url":url,"secret":"s"}));
        assert_eq!(answer(&url), Some((url.clone(), Some("s".into()))));
        assert_eq!(made(&json!({"url":url})), Some((url, None)));
        for bad in [
            "",
            "http://voice.invid.au/invite/hT7kQm4x",
            "https://invid.au/invite/hT7kQm4x",
            "https://evil.example/invite/hT7kQm4x",
            "voice.invid.au/invite/hT7kQm4x",
        ] {
            assert_eq!(answer(bad), None, "{bad}");
        }
    }
}
