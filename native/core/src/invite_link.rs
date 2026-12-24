//! Short invite links: `https://voice.invid.au/invite/<code>`, which the
//! website keeps in place of an `invid://` link (docs/adr/0010). The site is
//! asked what one stands for, and from there it is that link and nothing
//! else. Only Invid's own hosts are ever asked, whatever a pasted text names.
use crate::{
    account::{Error, site_api},
    invite::Link,
    migration::NativeProfile,
    text::now_ms,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use std::collections::HashMap;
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

/// The key of the secret sent for a link whose answer hasn't come: a `?` and
/// what the link stands for, where a finished one has its url.
fn pending(token: &str, endpoint: &str, fingerprint: &str) -> String {
    slot(token, &format!("?{endpoint}\0{fingerprint}"))
}

/// Whether a key of the kept invites is a short link's.
pub(crate) fn is_kept(key: &str) -> bool {
    key.starts_with(KEPT)
}

fn has_room(kept: &HashMap<String, String>) -> bool {
    kept.keys().filter(|key| is_kept(key)).count() < KEPT_MAX
}

/// The website, or what stands in for it in tests.
trait Site: Sync {
    /// As `site_api`.
    fn ask(
        &self,
        host: &str,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<&Value>,
    ) -> impl Future<Output = Result<(u16, Value), Error>> + Send;
}

struct Web;
impl Site for Web {
    async fn ask(
        &self,
        host: &str,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Error> {
        site_api(host, method, path, bearer, body).await
    }
}

/// What came of asking for a link.
enum Asked {
    /// The link, and its secret if it is this app's.
    Made(String, Option<String>),
    /// Refused: no link was made.
    Refused(u16),
    /// There may be one: no answer, or not one that says.
    Unknown(LinkError),
}

async fn ask_for(web: &impl Site, body: &Value) -> Asked {
    let path = "/api/voice/invites";
    match web.ask(site().1, "POST", path, None, Some(body)).await {
        Ok((200 | 201, body)) => match made(&body) {
            Some((url, secret)) => Asked::Made(url, secret),
            None => Asked::Unknown(LinkError::Unavailable),
        },
        Ok((status @ 400..500, _)) => Asked::Refused(status),
        Ok((status, _)) => Asked::Unknown(failed(status)),
        Err(_) => Asked::Unknown(LinkError::Unavailable),
    }
}

impl NativeProfile {
    /// The short link for one of a server's invites, which ends at `ends`
    /// (ms). The same invite gets the same one each time. Its secret, which
    /// takes it down, is kept with the invites (sealed).
    pub async fn short_link(&self, link: &Link, ends: Option<u64>) -> Result<String, LinkError> {
        self.short_link_from(&Web, link, ends).await
    }

    async fn short_link_from(
        &self,
        web: &impl Site,
        link: &Link,
        ends: Option<u64>,
    ) -> Result<String, LinkError> {
        let (endpoint, fingerprint) = (link.endpoint(), link.hex());
        let mut body = json!({"address":endpoint,"fingerprint":fingerprint,"token":link.token()});
        if let Some(ends) = ends {
            body["expiresAt"] = ends.into();
        }
        // The secret is made here and kept before the site is asked, so that
        // a lost answer doesn't leave a link nobody can take down. After such
        // an answer the same one is sent again.
        let key = pending(link.token(), &endpoint, &fingerprint);
        let fresh = crate::e2ee::random::<32>().map(|bytes| B64.encode(bytes));
        let (mut secret, mut created) = (None, false);
        let saved = self.change_invites(|kept| {
            if let Some(before) = kept.get(&key) {
                secret = Some(before.clone());
            } else if let Ok(fresh) = fresh
                && has_room(kept)
            {
                kept.insert(key.clone(), fresh.clone());
                (secret, created) = (Some(fresh), true);
            }
        });
        // One that can't be kept is not sent: the site then makes its own.
        if let (Ok(()), Some(secret)) = (saved, secret) {
            body["secret"] = secret.into();
        }
        match ask_for(web, &body).await {
            Asked::Made(url, secret) => {
                // Not kept, the link still works; it then ends by itself.
                let _ = self.change_invites(|kept| {
                    kept.remove(&key);
                    if let Some(secret) = secret
                        && has_room(kept)
                    {
                        kept.insert(slot(link.token(), &url), secret);
                    }
                });
                Ok(url)
            }
            Asked::Refused(status) => {
                if created {
                    let _ = self.change_invites(|kept| {
                        kept.remove(&key);
                    });
                }
                Err(failed(status))
            }
            Asked::Unknown(why) => Err(why),
        }
    }

    /// Takes down the short links made here for these invites, which are
    /// over. One the site can't be told about now is kept for another time.
    pub async fn drop_short_links(&self, tokens: &[String]) {
        self.drop_short_links_from(&Web, tokens).await;
    }

    async fn drop_short_links_from(&self, web: &impl Site, tokens: &[String]) {
        let Ok(kept) = self.kept_invites() else {
            return;
        };
        for (mut key, mut secret) in kept {
            let Some((token, url)) = key.strip_prefix(KEPT).and_then(|k| k.split_once('\0')) else {
                continue;
            };
            if !tokens.iter().any(|t| t == token) {
                continue;
            }
            let mut url = url.to_owned();
            if let Some((endpoint, fingerprint)) =
                url.strip_prefix('?').and_then(|u| u.split_once('\0'))
            {
                // Its answer was lost. Asked again with the same secret, the
                // site says which link that made, if it did.
                let body = json!({"address":endpoint,"fingerprint":fingerprint,"token":token,
                    "secret":secret,"expiresAt":now_ms() + 3_600_000});
                match ask_for(web, &body).await {
                    Asked::Made(made, Some(theirs)) => {
                        let finished = slot(token, &made);
                        let _ = self.change_invites(|kept| {
                            kept.remove(&key);
                            kept.insert(finished.clone(), theirs.clone());
                        });
                        (key, secret, url) = (finished, theirs, made);
                    }
                    Asked::Unknown(_) | Asked::Refused(429) => continue,
                    // Someone else's link, or none.
                    Asked::Made(_, None) | Asked::Refused(_) => {
                        let _ = self.change_invites(|kept| {
                            kept.remove(&key);
                        });
                        continue;
                    }
                }
            }
            let gone = match Short::parse(&url) {
                Some(short) => {
                    let path = format!("/api/voice/invites/{}", *short.code);
                    let answer = web
                        .ask(short.site, "DELETE", &path, Some(&secret), None)
                        .await;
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
    use crate::invite::tests::{FP, TOKEN, profile};
    use std::sync::Mutex;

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

    /// What the site does with a request.
    #[derive(Clone, Copy, PartialEq)]
    enum Mood {
        Fine,
        /// Does it, but the answer is lost on the way.
        Mute,
        Down,
        Refuses(u16),
        /// An older site, which makes every secret itself.
        Ignores,
    }

    /// The site: what each link stands for, its code and its secret.
    struct Fake {
        mood: Mutex<Mood>,
        links: Mutex<Vec<(String, String, Option<String>)>>,
        /// The secrets it was sent, and None where there was none.
        sent: Mutex<Vec<Option<String>>>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                mood: Mutex::new(Mood::Fine),
                links: Mutex::default(),
                sent: Mutex::default(),
            }
        }

        fn mood(&self, mood: Mood) {
            *self.mood.lock().unwrap() = mood;
        }

        fn codes(&self) -> Vec<String> {
            let links = self.links.lock().unwrap();
            links.iter().map(|(_, code, _)| code.clone()).collect()
        }

        fn sent(&self) -> Vec<Option<String>> {
            std::mem::take(&mut self.sent.lock().unwrap())
        }

        fn post(&self, body: &Value, ignores: bool) -> (u16, Value) {
            let secret = body["secret"].as_str().map(str::to_owned);
            self.sent.lock().unwrap().push(secret.clone());
            if let Some(secret) = &secret {
                assert_eq!(secret.len(), 43);
                assert_eq!(B64.decode(secret).unwrap().len(), 32);
            }
            let secret = secret.filter(|_| !ignores);
            let what = format!(
                "{} {} {}",
                body["address"], body["fingerprint"], body["token"]
            );
            let mut links = self.links.lock().unwrap();
            let url = |code: &str| format!("https://{}/invite/{code}", site().0);
            if let Some((_, code, theirs)) = links.iter().find(|(w, ..)| *w == what) {
                return match theirs {
                    Some(s) if secret.as_ref() == Some(s) => (
                        201,
                        json!({"success":true,"code":code,"url":url(code),"secret":s}),
                    ),
                    _ => (200, json!({"success":true,"code":code,"url":url(code)})),
                };
            }
            let code = format!("code{}", self.sent.lock().unwrap().len());
            let secret = secret.unwrap_or_else(|| "s".repeat(43));
            links.push((what, code.clone(), Some(secret.clone())));
            (
                201,
                json!({"success":true,"code":code,"url":url(&code),"secret":secret}),
            )
        }
    }

    impl Site for Fake {
        async fn ask(
            &self,
            host: &str,
            method: &str,
            path: &str,
            bearer: Option<&str>,
            body: Option<&Value>,
        ) -> Result<(u16, Value), Error> {
            assert_eq!(host, site().1);
            let mood = *self.mood.lock().unwrap();
            match mood {
                Mood::Down => return Err(Error::Network),
                Mood::Refuses(status) => return Ok((status, Value::Null)),
                _ => {}
            }
            let answer = if method == "POST" {
                assert_eq!((path, bearer), ("/api/voice/invites", None));
                self.post(body.unwrap(), mood == Mood::Ignores)
            } else {
                assert_eq!(method, "DELETE");
                let mut links = self.links.lock().unwrap();
                let at = links.iter().position(|(_, code, secret)| {
                    path.ends_with(code.as_str()) && secret.as_deref() == bearer
                });
                match at {
                    Some(at) => {
                        links.remove(at);
                        (200, json!({"success":true}))
                    }
                    None => (404, Value::Null),
                }
            };
            match mood {
                Mood::Mute => Err(Error::Network),
                _ => Ok(answer),
            }
        }
    }

    fn invite() -> Link {
        Link::new("voice.example.org", 9987, FP, TOKEN).unwrap()
    }

    /// The keys kept, after the token: a url, or `?` for one still pending.
    fn keys(profile: &NativeProfile) -> Vec<String> {
        let start = slot(TOKEN, "");
        let kept = profile.kept_invites().unwrap();
        let mut keys: Vec<_> = (kept.keys())
            .map(|key| key.strip_prefix(&start).unwrap().to_owned())
            .map(|key| {
                if key.starts_with('?') {
                    "?".into()
                } else {
                    key
                }
            })
            .collect();
        keys.sort();
        keys
    }

    #[test]
    fn a_pending_key_is_never_taken_for_a_link() {
        for host in ["voice.example.org", "2001:db8::7"] {
            let link = Link::new(host, 9000, FP, TOKEN).unwrap();
            let key = pending(TOKEN, &link.endpoint(), &link.hex());
            assert!(is_kept(&key));
            let (_, rest) = key.strip_prefix(KEPT).unwrap().split_once('\0').unwrap();
            assert!(Short::parse(rest).is_none(), "{rest}");
            let what = rest.strip_prefix('?').unwrap().split_once('\0');
            assert_eq!(what, Some((&*link.endpoint(), &*link.hex())));
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn a_lost_answer_is_asked_for_again_with_the_same_secret() {
        let dir = tempfile::tempdir().unwrap();
        let app = profile(dir.path());
        let web = Fake::new();
        let link = invite();
        web.mood(Mood::Mute);
        let lost = app.short_link_from(&web, &link, None).await;
        assert_eq!(lost, Err(LinkError::Unavailable));
        assert_eq!((web.codes().len(), keys(&app)), (1, vec!["?".to_owned()]));
        // Neither trouble at the site nor a refusal of a later try loses it.
        for (mood, why) in [
            (Mood::Down, LinkError::Unavailable),
            (Mood::Refuses(503), LinkError::Unavailable),
            (Mood::Refuses(200), LinkError::Unavailable),
            (Mood::Refuses(429), LinkError::Busy),
        ] {
            web.mood(mood);
            assert_eq!(app.short_link_from(&web, &link, None).await, Err(why));
            assert_eq!(keys(&app), ["?"]);
        }
        // Over a restart of the app, too.
        drop(app);
        let app = NativeProfile::open(dir.path()).unwrap();
        web.mood(Mood::Fine);
        let url = app.short_link_from(&web, &link, None).await.unwrap();
        assert_eq!(keys(&app), std::slice::from_ref(&url));
        let sent = web.sent();
        assert!(sent.len() == 2 && sent[0].is_some() && sent[0] == sent[1]);
        // Copied again it is the same link, and its secret stays.
        assert_eq!(app.short_link_from(&web, &link, None).await, Ok(url));
        assert_eq!(keys(&app).len(), 1);
        app.drop_short_links_from(&web, &[TOKEN.into()]).await;
        assert!(web.codes().is_empty() && keys(&app).is_empty());
        // A first try that is refused leaves nothing.
        web.mood(Mood::Refuses(400));
        app.short_link_from(&web, &link, None).await.unwrap_err();
        assert!(keys(&app).is_empty());
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn a_link_whose_answer_was_lost_is_taken_down_with_its_invite() {
        let dir = tempfile::tempdir().unwrap();
        let app = profile(dir.path());
        let web = Fake::new();
        let tokens = [TOKEN.to_owned()];
        web.mood(Mood::Mute);
        app.short_link_from(&web, &invite(), None)
            .await
            .unwrap_err();
        // Another invite's being over is nothing to it.
        web.mood(Mood::Fine);
        app.drop_short_links_from(&web, &["other".into()]).await;
        assert_eq!((web.codes().len(), keys(&app).len()), (1, 1));
        for mood in [Mood::Down, Mood::Refuses(429), Mood::Refuses(503)] {
            web.mood(mood);
            app.drop_short_links_from(&web, &tokens).await;
            assert_eq!(keys(&app), ["?"]);
        }
        web.mood(Mood::Fine);
        app.drop_short_links_from(&web, &tokens).await;
        assert!(web.codes().is_empty() && keys(&app).is_empty());
        // One the site never got is made and taken down at once.
        web.mood(Mood::Down);
        app.short_link_from(&web, &invite(), None)
            .await
            .unwrap_err();
        web.mood(Mood::Fine);
        app.drop_short_links_from(&web, &tokens).await;
        assert!(web.codes().is_empty() && keys(&app).is_empty());
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn someone_elses_link_is_left_to_them() {
        let dir = tempfile::tempdir().unwrap();
        let app = profile(dir.path());
        let web = Fake::new();
        let theirs = json!({"address":invite().endpoint(),"fingerprint":invite().hex(),
            "token":TOKEN,"secret":"A".repeat(43)});
        web.post(&theirs, false);
        let url = app.short_link_from(&web, &invite(), None).await.unwrap();
        assert!(Short::parse(&url).is_some() && keys(&app).is_empty());
        // Nor is it taken down where that answer was lost.
        web.mood(Mood::Mute);
        app.short_link_from(&web, &invite(), None)
            .await
            .unwrap_err();
        assert_eq!(keys(&app), ["?"]);
        web.mood(Mood::Fine);
        app.drop_short_links_from(&web, &[TOKEN.into()]).await;
        assert_eq!((web.codes().len(), keys(&app).len()), (1, 0));
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn a_site_that_makes_its_own_secrets_works_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let app = profile(dir.path());
        let web = Fake::new();
        web.mood(Mood::Ignores);
        let url = app.short_link_from(&web, &invite(), None).await.unwrap();
        let kept = app.kept_invites().unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[&slot(TOKEN, &url)], "s".repeat(43));
        // Asked again it gives none, and the one kept stays.
        app.short_link_from(&web, &invite(), None).await.unwrap();
        assert_eq!(app.kept_invites().unwrap(), kept);
        app.drop_short_links_from(&web, &[TOKEN.into()]).await;
        assert!(web.codes().is_empty() && keys(&app).is_empty());
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn with_no_room_for_a_secret_none_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let app = profile(dir.path());
        let web = Fake::new();
        app.change_invites(|kept| {
            for n in 0..KEPT_MAX {
                kept.insert(slot("full", &n.to_string()), "x".into());
            }
        })
        .unwrap();
        app.short_link_from(&web, &invite(), None).await.unwrap();
        assert_eq!(web.sent(), [None]);
        assert_eq!(app.kept_invites().unwrap().len(), KEPT_MAX);
    }
}
