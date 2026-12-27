//! Invite links (the server feature `invite`): the `invid://join?…` link
//! itself, what a server says about an invite, and the token kept for a
//! server joined with one.
//!
//! A link comes from anyone: a web page, another program, a message. It is
//! read strictly or not at all, and nothing is joined before the person
//! agrees. The certificate it names is accepted for it, and so is one a
//! public authority vouches for: those are replaced every few weeks.
use crate::{
    DEFAULT_PORT, Servers,
    community::{display, plain_id, user_id},
    migration::{NativeProfile, exists, read},
};
use invid_devices::protection::protect;
use serde_json::Value;
use std::{collections::HashMap, io, num::NonZeroU16};
use zeroize::Zeroizing;

/// The longest link read: a 253-character name, a port, a certificate and
/// a token fit well inside it.
pub const LINK_MAX: usize = 1024;
/// How long an invite may last, in hours, as the server takes it.
pub const HOURS: [u32; 6] = [1, 6, 12, 24, 168, 720];
/// The most uses an invite can be limited to.
pub const USES_MAX: u32 = 1000;
/// The creator of invites made in the server's web panel. No account has it.
pub const PANEL: u64 = 0;
/// The most invites a server lists.
const LISTED: usize = 1000;

/// Where an invite leads: a server's address, the certificate it had then,
/// and the token that lets the person in. Debug leaves the token out.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    pub host: String,
    pub port: u16,
    /// The SHA-256 of the server's certificate.
    pub fingerprint: [u8; 32],
    token: Zeroizing<String>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Link({})", self.address())
    }
}

/// A token as the server makes them: 16 bytes in URL-safe base64.
fn is_token(text: &str) -> bool {
    text.len() == 22
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn fingerprint(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// `%5B` as `[`. None for a broken escape or anything that isn't plain ASCII.
fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        let b = if b == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            b
        };
        out.push(b.is_ascii_graphic().then_some(char::from(b))?);
    }
    Some(out)
}

/// Whether a text is meant as an Invid link, well formed or not.
pub fn is_link(text: &str) -> bool {
    let text = text.trim_start().as_bytes();
    text.len() >= 6 && text[..6].eq_ignore_ascii_case(b"invid:")
}

impl Link {
    pub fn new(host: &str, port: u16, fingerprint: [u8; 32], token: &str) -> Option<Self> {
        let host = host.to_ascii_lowercase();
        crate::valid_endpoint(&host)?;
        (port != 0 && is_token(token)).then(|| Self {
            host,
            port,
            fingerprint,
            token: Zeroizing::new(token.to_owned()),
        })
    }

    /// Reads `invid://join?a=<host[:port]>&fp=<64 hex>&t=<token>`, with each
    /// part exactly once and nothing else. Some systems add a slash after
    /// `join`, which is allowed.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > LINK_MAX || !text.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let (scheme, rest) = text.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("invid") {
            return None;
        }
        let (action, query) = rest.split_once('?')?;
        if !matches!(action, "join" | "join/") {
            return None;
        }
        let (mut address, mut certificate, mut token) = (None, None, None);
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=')?;
            let slot = match key {
                "a" => &mut address,
                "fp" => &mut certificate,
                "t" => &mut token,
                _ => return None,
            };
            if slot.replace(value).is_some() {
                return None;
            }
        }
        let (host, port) = crate::parse_endpoint(&unescape(address?)?)?;
        Self::new(&host, port, fingerprint(certificate?)?, token?)
    }

    /// The link as it is shared.
    pub fn url(&self) -> String {
        // An IPv6 address's brackets don't belong in a query as they are.
        let mut address = if self.host.contains(':') {
            format!("%5B{}%5D", self.host)
        } else {
            self.host.clone()
        };
        if self.port != DEFAULT_PORT {
            address.push_str(&format!(":{}", self.port));
        }
        format!(
            "invid://join?a={address}&fp={}&t={}",
            self.hex(),
            self.token()
        )
    }

    /// The certificate as links have it.
    pub(crate) fn hex(&self) -> String {
        (self.fingerprint.iter())
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// `host:port` with an IPv6 address in brackets, as the website keeps it.
    pub(crate) fn endpoint(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => self.address(),
        }
    }

    /// `host:port`, as bookmarks are named.
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// Whether the address only works on this computer or its network, so
    /// the link is no use to anyone elsewhere.
    pub fn is_local(&self) -> bool {
        is_local(&self.host)
    }

    /// Whether it leads to the server of the bookmark at its address: one
    /// known by its identity, with nothing in the link against what the
    /// bookmark trusts. Told without asking any server.
    pub fn leads_to(&self, bookmark: &crate::discovery::BookmarkInfo) -> bool {
        let shown: Vec<_> = (self.fingerprint.iter())
            .map(|b| format!("{b:02X}"))
            .collect();
        bookmark.address == self.address()
            && bookmark.server_id.is_some()
            && (bookmark.pin.as_ref()).is_none_or(|pin| *pin == shown.join(":"))
    }
}

/// An invite as the server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub token: String,
    pub creator: u64,
    /// The creator's account name, for someone the member list lacks.
    pub creator_name: String,
    /// The channel it leads to, or None.
    pub channel: Option<String>,
    pub created_at: u64,
    /// When it ends, in ms since the epoch, or None for never.
    pub expires_at: Option<u64>,
    /// None for no limit.
    pub max_uses: Option<u32>,
    pub uses: u32,
    pub revoked: bool,
    /// Why it does not work for now, if so.
    pub paused: Option<Pause>,
}

/// Why nobody can use an invite until its maker could make it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    /// Its maker is banned.
    Banned,
    /// Its maker may no longer make invites.
    Permission,
    /// A reason this version doesn't know.
    Other,
}

/// Whether an invite still lets new people in, and why not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Live,
    /// Those who came with it can still come back.
    UsedUp,
    /// Lets nobody in, those who came with it included, but may work again.
    Paused(Pause),
    Expired,
    Revoked,
}

impl Invite {
    pub(crate) fn read(v: &Value) -> Option<Self> {
        let count = |v: &Value| v.as_u64().map(|n| n.min(u64::from(u32::MAX)) as u32);
        let creator = match &v["creator"]["id"] {
            id if *id == PANEL => PANEL,
            id => user_id(id)?,
        };
        Some(Self {
            token: v["token"].as_str().filter(|t| is_token(t))?.to_owned(),
            creator,
            creator_name: match creator {
                PANEL => "The web panel".into(),
                _ => display(&v["creator"]["username"], 64),
            },
            channel: plain_id(&v["channelId"], 128),
            created_at: v["createdAt"].as_u64()?,
            expires_at: v["expiresAt"].as_u64(),
            max_uses: count(&v["maxUses"]),
            uses: count(&v["uses"]).unwrap_or(0),
            revoked: v["revoked"] == true,
            paused: v["paused"].as_str().map(|why| match why {
                "banned" => Pause::Banned,
                "permission" => Pause::Permission,
                _ => Pause::Other,
            }),
        })
    }

    pub fn state(&self, now_ms: u64) -> State {
        if self.revoked {
            State::Revoked
        } else if self.expires_at.is_some_and(|at| at <= now_ms) {
            State::Expired
        } else if let Some(why) = self.paused {
            State::Paused(why)
        } else if self.max_uses.is_some_and(|max| self.uses >= max) {
            State::UsedUp
        } else {
            State::Live
        }
    }
}

pub(crate) fn invites(value: &Value) -> Vec<Invite> {
    (value.as_array().into_iter().flatten())
        .filter_map(Invite::read)
        .take(LISTED)
        .collect()
}

/// The public address a server's owner set (the feature `server.address`),
/// for people to reach it by from anywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicAddress {
    pub host: String,
    pub port: u16,
}

impl PublicAddress {
    /// Reads `{ "host", "port" }`; None for one that no link could carry.
    pub(crate) fn read(v: &Value) -> Option<Self> {
        let host = v["host"].as_str()?.to_ascii_lowercase();
        crate::valid_endpoint(&host)?;
        let port = v["port"].as_u64().and_then(|p| u16::try_from(p).ok())?;
        (port != 0).then_some(Self { host, port })
    }
}

/// How people reach a server: what a link names besides the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reached {
    pub host: String,
    pub port: u16,
    pub fingerprint: [u8; 32],
}

impl Reached {
    /// The same server at the public address it gave, if it gave one.
    pub(crate) fn at(&self, public: Option<&PublicAddress>) -> Self {
        match public {
            Some(PublicAddress { host, port }) => Self {
                host: host.clone(),
                port: *port,
                fingerprint: self.fingerprint,
            },
            None => self.clone(),
        }
    }

    /// The link for one of this server's invites.
    pub fn link(&self, token: &str) -> Option<Link> {
        Link::new(&self.host, self.port, self.fingerprint, token)
    }

    /// As `Link::is_local`.
    pub fn is_local(&self) -> bool {
        is_local(&self.host)
    }
}

/// Endings of names that only a home or office network answers for.
const LOCAL_NAMES: [&str; 5] = [".local", ".localhost", ".lan", ".internal", ".home.arpa"];

/// Whether a host can't be reached from the internet, by how it is written:
/// a public name for a private address isn't told from any other.
fn is_local(host: &str) -> bool {
    use std::net::IpAddr;
    // An IPv4 address may be written as an IPv6 one.
    match host.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => {
            // The last is what providers and VPNs share out behind their own
            // address (100.64.0.0/10).
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || (a == 100 && b & 0xc0 == 64)
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_unspecified()
        }
        Err(_) => {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            !name.contains('.') || LOCAL_NAMES.iter().any(|end| name.ends_with(end))
        }
    }
}

/// Why a link can't be used to join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinError {
    /// The server shows another certificate than the link's, and no public
    /// authority vouches for it. Never settled by asking the person.
    Changed,
    /// The link's certificate or identity is not the one a bookmark trusts
    /// for this server. The bookmark is right until the person says so.
    Distrusted,
    /// The list holds as many servers as it can.
    Full,
    Failed(crate::discovery::Failure),
}

impl From<crate::discovery::Failure> for JoinError {
    fn from(failure: crate::discovery::Failure) -> Self {
        use crate::discovery::Failure;
        match failure {
            Failure::Changed(_) | Failure::Untrusted(_) | Failure::Identity(_) => Self::Changed,
            other => Self::Failed(other),
        }
    }
}

/// The certificate a link's server showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Certificate {
    /// The link's, which nobody else vouches for: it is pinned.
    Private,
    /// The link's, and a public authority vouches for it. It is not pinned:
    /// the next one the server gets would look like an attack.
    Public,
    /// Not the link's, but a public authority vouches for it: held to what a
    /// server added by its address is, and not to the link's.
    Renewed,
}

/// What a link's server said about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub link: Link,
    /// The server's own name.
    pub name: String,
    pub online: u32,
    /// The server takes a member to an invite's channel and counts no use.
    pub member_invites: bool,
    /// The bookmark this server already has, by address.
    pub saved: Option<String>,
    pub(crate) id: String,
    pub(crate) certificate: Certificate,
}

impl Preview {
    /// The address connected to: the bookmark's, else the link's.
    pub fn address(&self) -> String {
        self.saved.clone().unwrap_or_else(|| self.link.address())
    }

    pub fn server_id(&self) -> &str {
        &self.id
    }

    /// One made up, for previews and tests of the dialog.
    pub fn made_up(link: Link, name: &str, online: u32) -> Self {
        Self {
            link,
            name: name.into(),
            online,
            member_invites: true,
            saved: None,
            id: "preview".into(),
            certificate: Certificate::Private,
        }
    }
}

/// How a link is used with the saved servers.
pub(crate) struct Invited {
    /// The list to connect with: this server held to the link's certificate,
    /// unless it was renewed.
    pub(crate) servers: Servers,
    pub(crate) index: usize,
    /// The list to save once the server has let the person in.
    pub(crate) keep: Servers,
}

impl Servers {
    /// The list for joining the server that calls itself `id` with a link,
    /// adding a bookmark if it has none. A bookmark that trusts another
    /// certificate than the link's or the one shown, or another identity at
    /// that address, is `Distrusted`.
    pub(crate) fn invited(
        &self,
        link: &Link,
        id: &str,
        name: &str,
        certificate: Certificate,
    ) -> Result<Invited, JoinError> {
        let at = self.at(&link.address());
        if at.is_some_and(|i| self.saved[i].server_id.as_deref().is_some_and(|s| s != id)) {
            return Err(JoinError::Distrusted);
        }
        // The same server may be saved under another address: use that one,
        // where its certificate is checked as it would be at the link's.
        let known = (self.saved.iter()).position(|b| b.server_id.as_deref() == Some(id));
        let mut saved = self.saved.clone();
        let index = match known.or(at) {
            Some(i) => {
                let renewed = certificate == Certificate::Renewed;
                if saved[i]
                    .pin
                    .is_some_and(|pin| renewed || pin != link.fingerprint)
                {
                    return Err(JoinError::Distrusted);
                }
                i
            }
            None => {
                if saved.len() >= crate::MAX_SERVERS {
                    return Err(JoinError::Full);
                }
                saved.push(crate::Bookmark {
                    host: link.host.clone(),
                    port: NonZeroU16::new(link.port).ok_or(JoinError::Distrusted)?,
                    name: name.to_owned(),
                    pin: None,
                    server_id: None,
                    startup: false,
                });
                saved.len() - 1
            }
        };
        let pinned = saved[index].pin.is_some();
        saved[index].server_id = Some(id.to_owned());
        saved[index].pin = (certificate != Certificate::Renewed).then_some(link.fingerprint);
        let checked = |saved| {
            Self::checked(saved, self.resume.clone())
                .map_err(|_| JoinError::Failed(crate::discovery::Failure::InvalidBookmark))
        };
        let servers = checked(saved.clone())?;
        if certificate == Certificate::Public && !pinned {
            saved[index].pin = None;
        }
        Ok(Invited {
            servers,
            index,
            keep: checked(saved)?,
        })
    }
}

// ---- The token kept for a server joined with a link ------------------------------

/// A file of its own: 1.9.0 and earlier refuse a servers file with a field
/// they don't know, and then don't open the profile at all. They leave this
/// file alone, and ask for the server's password instead.
const FILE: &str = "native-invites-v1.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:native-invites:v1";

/// Invites belong to a server's identity, not its address, so one is never
/// sent to another server that took the address; and to the account that
/// used it.
fn slot(server: &str, user: u64) -> String {
    format!("{server}\0{user}")
}

/// Also holds the secrets of short links made here (invite_link.rs), and
/// beside a token the server refused, under its key with `REFUSED` added,
/// when that was: `<first> <last>`, in ms.
type Kept = HashMap<String, String>;
const REFUSED: &str = "\0refused";

/// A refused invite is sent again after this long (ms). A refusal counts as a
/// wrong password, and eight of those in ten minutes lock an address out.
const RETRY: u64 = 24 * 3_600_000;
/// It is forgotten once it is refused this long after the first time (ms).
const GIVE_UP: u64 = 30 * 24 * 3_600_000;

/// When a server refused an invite, since it last took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refusals {
    first: u64,
    last: u64,
}

impl Refusals {
    fn read(text: &str) -> Option<Self> {
        let (first, last) = text.split_once(' ')?;
        Some(Self {
            first: first.parse().ok()?,
            last: last.parse().ok()?,
        })
    }
}

/// The invite kept for a server. The server doesn't say whether one it
/// refuses is over for good or only paused, as while its maker is banned, so
/// a refused one is kept too, and sent only now and then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptInvite {
    pub(crate) token: Zeroizing<String>,
    pub(crate) refused: Option<Refusals>,
}

/// Which of the invites a sign-in sends: the kept one and the one of a link
/// just opened. The kept one is not sent twice. Once it was refused it waits a
/// day, but opening its own link sends it at once, and another link's goes
/// before it.
pub(crate) fn sent<'a>(
    kept: Option<&'a KeptInvite>,
    opened: Option<&'a str>,
    now: u64,
) -> (Option<&'a str>, Option<&'a str>) {
    let Some(kept) = kept else {
        return (None, opened);
    };
    let token = kept.token.as_str();
    let other = opened.filter(|t| *t != token);
    let send = match kept.refused {
        None => true,
        Some(_) if opened.is_some() => other.is_none(),
        // A clock set back since then must not hold it for longer.
        Some(at) => now.checked_sub(at.last).is_none_or(|ago| ago >= RETRY),
    };
    (send.then_some(token), other)
}

impl NativeProfile {
    pub(crate) fn kept_invites(&self) -> io::Result<Kept> {
        let path = self.root.join(FILE);
        if !exists(&path)? {
            return Ok(Kept::new());
        }
        let mut sealed = read(&path)?;
        let plain = protect(&mut sealed, &mut DOMAIN.to_vec(), false)?;
        serde_json::from_slice(&plain).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    /// Changes the kept invites; writes only a real change. A file that can't
    /// be read is started again: losing it costs a password prompt.
    pub(crate) fn change_invites(&self, change: impl FnOnce(&mut Kept)) -> io::Result<()> {
        let _guard = self.invites.lock().unwrap_or_else(|p| p.into_inner());
        let before = self.kept_invites();
        let mut kept = before.as_ref().cloned().unwrap_or_default();
        change(&mut kept);
        if before.is_ok_and(|b| b == kept) {
            return Ok(());
        }
        let mut plain =
            Zeroizing::new(serde_json::to_vec(&kept).map_err(|_| io::ErrorKind::InvalidData)?);
        let sealed = protect(&mut plain, &mut DOMAIN.to_vec(), true)?;
        crate::migration::write_sealed(&self.root, FILE, &sealed)
    }

    /// The invite `user` joined a server with, refused since or not.
    pub(crate) fn invite(&self, server: &str, user: u64) -> Option<KeptInvite> {
        let unsaved = self.invites.lock().unwrap_or_else(|p| p.into_inner());
        let mut kept = self.kept_invites().ok()?;
        let slot = slot(server, user);
        let token = kept.remove(&slot).filter(|t| is_token(t))?;
        let saved = kept.get(&format!("{slot}{REFUSED}"));
        Some(KeptInvite {
            refused: (unsaved.get(&slot).copied()).or_else(|| Refusals::read(saved?)),
            token: Zeroizing::new(token),
        })
    }

    /// Keeps the invite `user` joined with, for later connections. Those of
    /// servers no longer saved go.
    pub(crate) fn keep_invite(&self, server: &str, user: u64, token: &str) -> io::Result<()> {
        let servers = self.servers();
        let saved = |key: &str| {
            let key = key.strip_suffix(REFUSED).unwrap_or(key);
            let id = key.rsplit_once('\0').map(|(id, _)| id);
            (servers.bookmarks().iter()).any(|b| b.server_id.as_deref() == id && id.is_some())
        };
        // One that was refused works again.
        (self.invites.lock().unwrap_or_else(|p| p.into_inner())).remove(&slot(server, user));
        self.change_invites(|kept| {
            kept.retain(|key, _| saved(key) || crate::invite_link::is_kept(key));
            let slot = slot(server, user);
            kept.remove(&format!("{slot}{REFUSED}"));
            kept.insert(slot, token.to_owned());
        })
    }

    /// Keeps the invite of an opened link that let `user` in, in place of none
    /// or of one that was refused. One that works stays: it may well last
    /// longer than the link's.
    pub(crate) fn keep_opened(&self, server: &str, user: u64, token: &str) -> io::Result<()> {
        match self.invite(server, user) {
            Some(kept) if kept.refused.is_none() => Ok(()),
            _ => self.keep_invite(server, user, token),
        }
    }

    /// Notes at `now` (ms) that the server refused the invite `user` joined it
    /// with. It waits even where that can't be saved. One refused for
    /// `GIVE_UP` is forgotten.
    pub(crate) fn refuse_invite(&self, server: &str, user: u64, now: u64) -> io::Result<()> {
        let Some(invite) = self.invite(server, user) else {
            return Ok(());
        };
        let first = invite.refused.map_or(now, |at| at.first.min(now));
        let at = Refusals { first, last: now };
        (self.invites.lock().unwrap_or_else(|p| p.into_inner())).insert(slot(server, user), at);
        self.change_invites(|kept| {
            let slot = slot(server, user);
            let mark = format!("{slot}{REFUSED}");
            if now - first >= GIVE_UP {
                kept.remove(&slot);
                kept.remove(&mark);
            } else {
                kept.insert(mark, format!("{first} {now}"));
            }
        })
    }

    /// Forgets every account's invite for a server that is removed.
    pub(crate) fn forget_invites(&self, server: &str) -> io::Result<()> {
        let prefix = format!("{server}\0");
        self.change_invites(|kept| kept.retain(|key, _| !key.starts_with(&prefix)))
    }
}

/// What a sign-in to a saved server sends in place of its password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stand {
    /// The invite kept from joining.
    Kept,
    Nothing,
    /// The invite of the link that was just opened.
    Opened,
}

/// Signs in to a saved server: with the invite kept for it, if there is one;
/// without it once the server no longer takes it; and only when the server
/// then wants its password, with the invite of a link just opened. So someone
/// the server lets in anyway spends no use of a link, and one that is over
/// stops nobody. Where members spend none (`free`), the opened link's goes
/// first, because the server then names its channel, and the kept one last.
/// Each is sent once, so at most two are refused, which the server counts as
/// wrong passwords. Where one was refused and the password is still wanted,
/// that is `InviteOver`. Also answers what let them in.
pub(crate) async fn with_invites<T, F>(
    kept: bool,
    opened: bool,
    free: bool,
    mut attempt: impl FnMut(Stand) -> F,
) -> Result<(Stand, T), crate::session::Error>
where
    F: Future<Output = Result<T, crate::session::Error>>,
{
    use crate::session::Error;
    let mut order = [
        (Stand::Kept, kept),
        (Stand::Nothing, true),
        (Stand::Opened, opened),
    ];
    if free && opened {
        order.reverse();
    }
    let mut over = false;
    for (stand, given) in order {
        if !given {
            continue;
        }
        match (stand, attempt(stand).await) {
            (Stand::Nothing, Err(Error::PasswordRequired)) => {}
            (Stand::Kept | Stand::Opened, Err(Error::InviteInvalid(_))) => over = true,
            (_, result) => return result.map(|done| (stand, done)),
        }
    }
    Err(if over {
        Error::InviteOver
    } else {
        Error::PasswordRequired
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Bookmark, session::Error};
    use serde_json::json;

    pub(crate) const TOKEN: &str = "AbCdEfGhIjKlMnOpQrSt_-";
    pub(crate) const FP: [u8; 32] = [0xab; 32];

    fn hex() -> String {
        "ab".repeat(32)
    }

    fn link(address: &str) -> Option<Link> {
        Link::parse(&format!("invid://join?a={address}&fp={}&t={TOKEN}", hex()))
    }

    #[test]
    fn a_link_round_trips() {
        for (host, port, shown) in [
            ("voice.example.com", 9987, "a=voice.example.com&"),
            ("voice.example.com", 443, "a=voice.example.com:443&"),
            ("203.0.113.10", 9000, "a=203.0.113.10:9000&"),
            ("2001:db8::1", 9987, "a=%5B2001:db8::1%5D&"),
            ("::1", 1, "a=%5B::1%5D:1&"),
        ] {
            let made = Link::new(host, port, FP, TOKEN).unwrap();
            assert!(made.url().contains(shown), "{}", made.url());
            let read = Link::parse(&made.url()).unwrap();
            assert_eq!(read, made);
            assert_eq!((read.host.as_str(), read.port), (host, port));
            assert_eq!(read.fingerprint, FP);
            assert_eq!(read.token(), TOKEN);
        }
        // As written out by hand, or changed on the way here.
        assert_eq!(link("[::1]:9987").unwrap().address(), "::1:9987");
        assert_eq!(link("Voice.Example").unwrap().host, "voice.example");
        let upper = format!(
            "INVID://join/?t={TOKEN}&fp={}&a=home%3A9000",
            hex().to_uppercase()
        );
        assert_eq!(Link::parse(&upper).unwrap().address(), "home:9000");
        // The token stays out of logs.
        assert!(!format!("{:?}", link("home").unwrap()).contains(TOKEN));
    }

    #[test]
    fn the_web_panels_links_are_these_same_ones() {
        // As the server's test/inviteLink.test.ts expects of its panel.
        for (address, host, port) in [
            ("voice.example.org", "voice.example.org", 9987),
            ("203.0.113.7:9000", "203.0.113.7", 9000),
            ("%5B2001:db8::7%5D:9000", "2001:db8::7", 9000),
            ("%5B::1%5D", "::1", 9987),
        ] {
            let token = "AbCdEfGhIjKlMnOpQrSt-_";
            let made = format!("invid://join?a={address}&fp={}&t={token}", "ab".repeat(32));
            let read = Link::parse(&made).unwrap();
            assert_eq!((read.host.as_str(), read.port), (host, port));
            assert_eq!(read.url(), made);
        }
    }

    #[test]
    fn anything_else_is_not_a_link() {
        let hex = hex();
        let ok = format!("a=home&fp={hex}&t={TOKEN}");
        assert!(Link::parse(&format!("invid://join?{ok}")).is_some());
        for bad in [
            String::new(),
            "invid:".into(),
            "invid://".into(),
            "invid://join".into(),
            "invid://join?".into(),
            ok.clone(),
            // Another scheme, action or shape.
            format!("https://join?{ok}"),
            format!("xinvid://join?{ok}"),
            format!("invid:join?{ok}"),
            format!("invid://leave?{ok}"),
            format!("invid://JOIN?{ok}"),
            format!("invid://join//?{ok}"),
            format!("invid://join/x?{ok}"),
            format!("invid://u@join?{ok}"),
            format!("invid://join:1?{ok}"),
            format!("invid://?{ok}"),
            // Parts missing, twice, unknown or empty.
            format!("invid://join?fp={hex}&t={TOKEN}"),
            format!("invid://join?a=home&t={TOKEN}"),
            format!("invid://join?a=home&fp={hex}"),
            format!("invid://join?{ok}&a=home"),
            format!("invid://join?{ok}&t={TOKEN}"),
            format!("invid://join?{ok}&x=1"),
            format!("invid://join?{ok}&"),
            format!("invid://join?&{ok}"),
            format!("invid://join?A=home&fp={hex}&t={TOKEN}"),
            format!("invid://join?a&fp={hex}&t={TOKEN}"),
            format!("invid://join?a=&fp={hex}&t={TOKEN}"),
            format!("invid://join?{ok}#top"),
            // White space, control characters, quotes and other writing.
            format!(" invid://join?{ok}"),
            format!("invid://join?{ok}\n"),
            format!("invid://join?{ok}\0"),
            format!("invid://join?{ok}\" --first-install"),
            format!("invid://join?{ok}é"),
            // Certificates.
            format!("invid://join?a=home&fp={}&t={TOKEN}", &hex[1..]),
            format!("invid://join?a=home&fp={hex}0&t={TOKEN}"),
            format!("invid://join?a=home&fp={}zz&t={TOKEN}", &hex[2..]),
            format!("invid://join?a=home&fp=+1{}&t={TOKEN}", &hex[2..]),
            format!("invid://join?a=home&fp={}&t={TOKEN}", "ab:".repeat(21)),
            // Tokens.
            format!("invid://join?a=home&fp={hex}&t={}", &TOKEN[1..]),
            format!("invid://join?a=home&fp={hex}&t={TOKEN}A"),
            format!("invid://join?a=home&fp={hex}&t=AbCdEfGhIjKlMnOpQrSt+/"),
            format!("invid://join?a=home&fp={hex}&t=%41bCdEfGhIjKlMnOpQrS"),
            // Far too long.
            format!("invid://join?a={}&fp={hex}&t={TOKEN}", "a".repeat(LINK_MAX)),
        ] {
            assert!(Link::parse(&bad).is_none(), "{bad:?}");
        }
        for address in [
            "home:",
            "home:0",
            "home:65536",
            "home:99999999",
            "home:+80",
            "home:80:80",
            "::1",
            "[::1",
            "[::1]x",
            "[home]",
            "[::1%25eth0]",
            "user@home",
            "home/path",
            "home%2Fpath",
            "home%00",
            "home%20",
            "home%",
            "home%5",
            "home%zz",
            "h%C3%B6me",
            "https://home",
            "home?x",
            &"a".repeat(254),
        ] {
            assert!(link(address).is_none(), "{address:?}");
        }
    }

    #[test]
    fn a_pasted_link_is_told_from_an_address() {
        for yes in ["invid://join?a=x", " invid://", "INVID:anything"] {
            assert!(is_link(yes), "{yes}");
        }
        for no in [
            "",
            "invid",
            "invid.example.com",
            "invi\u{e9}d:",
            "https://invid.au",
        ] {
            assert!(!is_link(no), "{no}");
        }
    }

    pub(crate) fn saved(host: &str, pin: Option<[u8; 32]>, id: Option<&str>) -> Bookmark {
        Bookmark {
            host: host.into(),
            port: NonZeroU16::new(9987).unwrap(),
            name: host.into(),
            pin,
            server_id: id.map(Into::into),
            startup: false,
        }
    }

    pub(crate) fn servers(list: Vec<Bookmark>) -> Servers {
        Servers::checked(list, None).unwrap()
    }

    #[test]
    fn a_link_pins_its_certificate_for_a_new_server() {
        let link = link("home").unwrap();
        let list = servers(vec![saved("other", Some([1; 32]), Some("o"))]);
        let joined = list
            .invited(&link, "srv", "Home", Certificate::Private)
            .unwrap();
        assert_eq!(joined.index, 1);
        for list in [&joined.servers, &joined.keep] {
            let new = &list.bookmarks()[1];
            assert_eq!((new.host.as_str(), new.name.as_str()), ("home", "Home"));
            assert_eq!((new.pin, new.server_id.as_deref()), (Some(FP), Some("srv")));
            assert!(list.bookmarks()[0].pin == Some([1; 32]));
        }
        // A publicly trusted certificate must match this time, but isn't
        // pinned: the next one the server gets would look like an attack.
        let public = list
            .invited(&link, "srv", "Home", Certificate::Public)
            .unwrap();
        assert_eq!(public.servers.bookmarks()[1].pin, Some(FP));
        assert_eq!(public.keep.bookmarks()[1].pin, None);
        // One renewed since the link was made is checked as a bookmark's
        // without a pin, now and later.
        let renewed = list
            .invited(&link, "srv", "Home", Certificate::Renewed)
            .unwrap();
        for list in [&renewed.servers, &renewed.keep] {
            let new = &list.bookmarks()[1];
            assert_eq!((new.pin, new.server_id.as_deref()), (None, Some("srv")));
        }
        // Nothing changed in the list itself.
        assert_eq!(list.bookmarks().len(), 1);
        let full = servers(
            (0..20)
                .map(|n| saved(&format!("h{n}"), None, None))
                .collect(),
        );
        assert_eq!(
            full.invited(&link, "srv", "Home", Certificate::Private)
                .err(),
            Some(JoinError::Full)
        );
    }

    #[test]
    fn a_link_never_overrides_what_a_bookmark_trusts() {
        let link = link("home").unwrap();
        let try_as = |certificate, b: Bookmark| {
            let list = servers(vec![saved("other", None, None), b]);
            list.invited(&link, "srv", "Renamed", certificate)
                .map(|j| (j.index, j.keep.bookmarks()[1].clone()))
        };
        let try_with = |b| try_as(Certificate::Private, b);
        let changed = Err(JoinError::Distrusted);
        // The same address: with the same certificate, one never trusted yet,
        // another certificate, and another identity.
        let mut same = saved("home", Some(FP), Some("srv"));
        same.startup = true;
        assert_eq!(try_with(same.clone()).unwrap(), (1, same));
        let (_, fresh) = try_with(saved("home", None, None)).unwrap();
        assert_eq!((fresh.pin, fresh.name.as_str()), (Some(FP), "home"));
        assert_eq!(try_with(saved("home", Some([2; 32]), Some("srv"))), changed);
        assert_eq!(try_with(saved("home", Some([2; 32]), None)), changed);
        assert_eq!(try_with(saved("home", Some(FP), Some("else"))), changed);
        // The same server at another address: that bookmark is used.
        let (index, kept) = try_with(saved("lan", Some(FP), Some("srv"))).unwrap();
        assert_eq!((index, kept.host.as_str()), (1, "lan"));
        assert_eq!(try_with(saved("lan", Some([2; 32]), Some("srv"))), changed);
        // A public certificate that isn't the link's doesn't get past a pin,
        // the link's own included; a bookmark without one stays so.
        let renewed = |b| try_as(Certificate::Renewed, b);
        assert_eq!(renewed(saved("home", Some(FP), Some("srv"))), changed);
        assert_eq!(renewed(saved("lan", Some(FP), Some("srv"))), changed);
        assert_eq!(renewed(saved("home", None, Some("else"))), changed);
        let (_, kept) = renewed(saved("home", None, Some("srv"))).unwrap();
        assert_eq!(kept.pin, None);
    }

    impl std::fmt::Debug for Bookmark {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}:{} {:?}", self.host, self.port, self.server_id)
        }
    }

    #[test]
    fn invites_are_read_and_say_whether_they_work() {
        let one = |change: Value| {
            let mut v = json!({"token":TOKEN,"creator":{"id":7,"username":"wren"},
                "channelId":"c1","createdAt":10,"expiresAt":null,"maxUses":null,"uses":0,
                "revoked":false});
            for (k, x) in change.as_object().unwrap() {
                v[k] = x.clone();
            }
            Invite::read(&v)
        };
        let plain = one(json!({})).unwrap();
        assert_eq!((plain.creator, plain.creator_name.as_str()), (7, "wren"));
        assert_eq!(plain.channel.as_deref(), Some("c1"));
        assert_eq!(plain.state(u64::MAX), State::Live);
        for (change, state) in [
            (json!({"expiresAt":101}), State::Live),
            (json!({"expiresAt":100}), State::Expired),
            (json!({"maxUses":5,"uses":4}), State::Live),
            (json!({"maxUses":5,"uses":5}), State::UsedUp),
            (json!({"maxUses":5,"uses":5,"expiresAt":1}), State::Expired),
            (json!({"revoked":true,"expiresAt":1}), State::Revoked),
            (json!({"paused":null}), State::Live),
            (json!({"paused":"banned"}), State::Paused(Pause::Banned)),
            (
                json!({"paused":"permission","maxUses":5,"uses":5}),
                State::Paused(Pause::Permission),
            ),
            (json!({"paused":"new"}), State::Paused(Pause::Other)),
            (json!({"paused":"banned","expiresAt":1}), State::Expired),
            (json!({"paused":"left","revoked":true}), State::Revoked),
        ] {
            assert_eq!(one(change.clone()).unwrap().state(100), state, "{change}");
        }
        assert!(one(json!({"token":"short"})).is_none());
        assert!(one(json!({"creator":null})).is_none());
        // The web panel's have no account behind them.
        let panel = one(json!({"creator":{"id":0,"username":"panel"}})).unwrap();
        assert_eq!(
            (panel.creator, panel.creator_name.as_str()),
            (PANEL, "The web panel")
        );
        assert_eq!(invites(&json!([1, {}, "x"])), []);
        assert_eq!(invites(&json!(null)), []);
    }

    #[test]
    fn a_link_says_when_only_this_network_can_use_it() {
        for (host, local) in [
            ("voice.example.com", false),
            ("203.0.113.10", false),
            ("2001:db8::1", false),
            ("192.168.1.4", true),
            ("127.0.0.1", true),
            ("::1", true),
            ("fd00::1", true),
            ("localhost", true),
            ("nas.local", true),
            ("10.1.2.3", true),
            ("172.31.0.1", true),
            ("172.32.0.1", false),
            ("169.254.10.1", true),
            ("100.64.0.1", true),
            ("100.127.0.1", true),
            ("100.128.0.1", false),
            ("fe80::1", true),
            ("::ffff:192.168.1.4", true),
            ("::ffff:203.0.113.10", false),
            ("NAS.Local", true),
            ("nas.local.", true),
            ("nas", true),
            ("voice.lan", true),
            ("voice.home.arpa", true),
            ("voice.internal", true),
            ("local.example.com", false),
            ("notlocal", true),
            ("my.notlocal", false),
        ] {
            let reached = Reached {
                host: host.into(),
                port: 9987,
                fingerprint: FP,
            };
            assert_eq!(reached.is_local(), local, "{host}");
            assert_eq!(reached.link(TOKEN).unwrap().is_local(), local, "{host}");
            assert!(reached.link("no").is_none());
        }
    }

    #[test]
    fn a_link_uses_the_public_address_the_server_gave() {
        use crate::community::Community;
        let mut view = Community::default();
        assert_eq!(view.invite_address(), None);
        view.reached = Some(Reached {
            host: "192.168.1.20".into(),
            port: 9987,
            fingerprint: FP,
        });
        let link = |view: &Community| {
            let at = view.invite_address().unwrap();
            let link = at.link(TOKEN).unwrap();
            // Never one the app would refuse to open.
            assert_eq!(Link::parse(&link.url()).as_ref(), Some(&link));
            assert_eq!((link.fingerprint, link.token()), (FP, TOKEN));
            assert_eq!(at.is_local(), link.is_local());
            (link.address(), link.is_local())
        };
        // An older server gives none: the address dialled, as before.
        assert_eq!(link(&view), ("192.168.1.20:9987".into(), true));
        for (given, address) in [
            (
                json!({"host":"Voice.Example.com","port":9987}),
                "voice.example.com:9987",
            ),
            (json!({"host":"203.0.113.10","port":1}), "203.0.113.10:1"),
            (
                json!({"host":"2001:db8::1","port":65535}),
                "2001:db8::1:65535",
            ),
        ] {
            view.server.address = PublicAddress::read(&given);
            assert_eq!(link(&view), (address.into(), false), "{given}");
        }
        // Its owner knows best where a server on a private network is.
        view.server.address = PublicAddress::read(&json!({"host":"100.64.0.7","port":9987}));
        assert_eq!(link(&view), ("100.64.0.7:9987".into(), true));
        view.server.address = None;
        assert_eq!(link(&view), ("192.168.1.20:9987".into(), true));
    }

    #[test]
    fn a_public_address_no_link_could_use_is_ignored() {
        for bad in [
            json!(null),
            json!("voice.example.com:9987"),
            json!({}),
            json!({"host":"voice.example.com"}),
            json!({"host":"voice.example.com","port":0}),
            json!({"host":"voice.example.com","port":65536}),
            json!({"host":"voice.example.com","port":-1}),
            json!({"host":"voice.example.com","port":"9987"}),
            json!({"host":7,"port":9987}),
            json!({"host":"","port":9987}),
            json!({"host":"voice.example.com:9987","port":9987}),
            json!({"host":"voice.example.com/x","port":9987}),
            json!({"host":"voice.example.com&t=x","port":9987}),
            json!({"host":"voice\u{202E}.example.com","port":9987}),
            json!({"host":"[2001:db8::1]","port":9987}),
            json!({"host":"a.".repeat(200),"port":9987}),
        ] {
            assert_eq!(PublicAddress::read(&bad), None, "{bad}");
        }
    }

    /// A certificate and its key: one a public authority vouches for as
    /// `localhost` (`voice_tls` trusts invite/testdata/ca.pem in tests), and
    /// one nobody known does.
    pub(crate) type Pair = (&'static [u8], &'static [u8]);
    pub(crate) const LOCALHOST: Pair = (
        include_bytes!("invite/testdata/leaf.pem"),
        include_bytes!("invite/testdata/leaf.key"),
    );
    pub(crate) const PRIVATE: Pair = (
        include_bytes!("link_preview/testdata/leaf.pem"),
        include_bytes!("link_preview/testdata/leaf.key"),
    );

    /// A server's `/api/info` on a local port, and its certificate.
    pub(crate) async fn server(pair: Pair) -> (u16, [u8; 32]) {
        // Nobody signs in here.
        server_with(pair, |body| panic!("a sign-in: {body}")).await
    }

    /// As `server`, with `login` answering each sign-in's body: the status
    /// and body to give back.
    pub(crate) async fn server_with(
        (leaf, key): Pair,
        login: impl Fn(Value) -> (u16, Value) + Send + 'static,
    ) -> (u16, [u8; 32]) {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let leaf = CertificateDer::from_pem_slice(leaf).unwrap();
        let fingerprint = crate::voice_tls::fingerprint_of(&leaf);
        let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf], PrivateKeyDer::from_pem_slice(key).unwrap())
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    continue;
                };
                let mut asked = Vec::new();
                let (head, body) = loop {
                    let mut piece = [0; 4096];
                    let n = tls.read(&mut piece).await.unwrap();
                    asked.extend_from_slice(&piece[..n]);
                    let text = String::from_utf8_lossy(&asked).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        assert!(n > 0, "half a request");
                        continue;
                    };
                    let whole = (head.lines())
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .map_or(0, |(_, n)| n.trim().parse().unwrap());
                    if body.len() >= whole {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let (status, body) = if head.starts_with("GET /api/info ") {
                    // The invite is not shown to a server before the person agrees.
                    assert!(!head.contains(TOKEN));
                    let info = json!({"protocol":2,"serverId":"srv","passwordRequired":true,
                        "online":3,"maxUsers":64,"version":"1.7.0","name":"Night\u{202e} Owls",
                        "features":["invite","invite.member"]});
                    (200, info)
                } else {
                    login(serde_json::from_str(&body).unwrap())
                };
                let body = body.to_string();
                let reply = format!(
                    "HTTP/1.1 {status} Answer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tls.write_all(reply.as_bytes()).await;
                let _ = tls.shutdown().await;
            }
        });
        (port, fingerprint)
    }

    pub(crate) fn profile(root: &std::path::Path) -> NativeProfile {
        use invid_engine::handoff;
        let mut raw = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{},
            "records":[],"packs":[]}))
        .unwrap();
        std::fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        NativeProfile::open(root).unwrap()
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn a_link_is_looked_up_under_its_own_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let profile = profile(dir.path());
        let (port, fingerprint) = server(PRIVATE).await;
        let link = |fp| Link::new("127.0.0.1", port, fp, TOKEN).unwrap();
        let found = profile.preview(link(fingerprint)).await.unwrap();
        assert_eq!((found.name.as_str(), found.online), ("Night Owls", 3));
        assert!(found.member_invites);
        assert_eq!((found.saved.as_deref(), found.server_id()), (None, "srv"));
        // Another certificate is refused, never offered to trust.
        assert_eq!(profile.preview(link(FP)).await, Err(JoinError::Changed));
        // Looking saved nothing.
        assert!(profile.servers().bookmarks().is_empty());
        // A bookmark that trusts another certificate wins over the link.
        let mut mine = saved("127.0.0.1", Some([2; 32]), Some("srv"));
        mine.port = NonZeroU16::new(port).unwrap();
        profile
            .replace_servers(servers(vec![mine.clone()]))
            .unwrap();
        let refused = profile.preview(link(fingerprint)).await;
        assert_eq!(refused, Err(JoinError::Distrusted));
        mine.pin = Some(fingerprint);
        profile.replace_servers(servers(vec![mine])).unwrap();
        let known = profile.preview(link(fingerprint)).await.unwrap();
        assert_eq!(known.saved, Some(format!("127.0.0.1:{port}")));
        // A public certificate renewed since the link was made is accepted,
        // but not in place of one a bookmark pins.
        profile.replace_servers(servers(Vec::new())).unwrap();
        let (port, _) = server(LOCALHOST).await;
        let link = Link::new("localhost", port, FP, TOKEN).unwrap();
        let renewed = profile.preview(link.clone()).await.unwrap();
        assert_eq!(renewed.certificate, Certificate::Renewed);
        let mut mine = saved("localhost", Some(FP), None);
        mine.port = NonZeroU16::new(port).unwrap();
        profile.replace_servers(servers(vec![mine])).unwrap();
        assert_eq!(profile.preview(link).await, Err(JoinError::Distrusted));
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn kept_invites_are_sealed_and_leave_the_servers_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let profile = profile(dir.path());
        assert!(profile.invite("srv", 7).is_none());
        let list = vec![
            saved("home", Some(FP), Some("srv")),
            saved("other", None, Some("two")),
        ];
        profile.replace_servers(servers(list)).unwrap();
        let before = profile.servers().to_json();
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        profile
            .keep_invite("two", 7, &TOKEN.replace('A', "B"))
            .unwrap();
        // 1.9.0 reads the same servers file as before.
        assert_eq!(*profile.servers().to_json(), *before);
        drop(profile);
        let sealed = std::fs::read(dir.path().join(FILE)).unwrap();
        assert!(!sealed.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()));
        let profile = NativeProfile::open(dir.path()).unwrap();
        assert_eq!(profile.invite("srv", 7), Some(kept(None)));
        // One that was refused waits, saved or not, until it lets the person
        // in once more.
        let sealed = std::fs::read(dir.path().join(FILE)).unwrap();
        profile.refuse_invite("srv", 7, 5).unwrap();
        std::fs::write(dir.path().join(FILE), sealed).unwrap();
        assert_eq!(profile.invite("srv", 7), Some(kept(Some((5, 5)))));
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        assert_eq!(profile.invite("srv", 7), Some(kept(None)));
        // Another link's takes its place only once it was refused.
        let other = TOKEN.replace('A', "C");
        profile.keep_opened("srv", 7, &other).unwrap();
        assert_eq!(profile.invite("srv", 7), Some(kept(None)));
        profile.refuse_invite("srv", 7, 5).unwrap();
        profile.keep_opened("srv", 7, &other).unwrap();
        let now = profile.invite("srv", 7).unwrap();
        assert_eq!((now.token.as_str(), now.refused), (other.as_str(), None));
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        // Another account on this computer, or another server, has none.
        assert!(profile.invite("srv", 8).is_none());
        assert!(profile.invite("else", 7).is_none());
        profile.refuse_invite("else", 7, 5).unwrap();
        assert_eq!(profile.kept_invites().unwrap().len(), 2);
        // Those of servers no longer saved go with the next one kept.
        profile
            .replace_servers(servers(vec![saved("home", Some(FP), Some("srv"))]))
            .unwrap();
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        assert!(profile.invite("two", 7).is_none());
        profile.forget_invites("srv").unwrap();
        assert!(profile.invite("srv", 7).is_none());
        // A damaged file means no invites, and is replaced by the next one.
        std::fs::write(dir.path().join(FILE), b"junk").unwrap();
        assert!(profile.invite("srv", 7).is_none());
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        assert!(profile.invite("srv", 7).is_some());
    }

    fn kept(refused: Option<(u64, u64)>) -> KeptInvite {
        KeptInvite {
            token: Zeroizing::new(TOKEN.into()),
            refused: refused.map(|(first, last)| Refusals { first, last }),
        }
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn a_refused_invite_is_kept_for_a_month() {
        const START: u64 = 1_800_000_000_000;
        const DAY: u64 = 24 * 3_600_000;
        let dir = tempfile::tempdir().unwrap();
        let mut profile = profile(dir.path());
        let list = || servers(vec![saved("home", Some(FP), Some("srv"))]);
        profile.replace_servers(list()).unwrap();
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        // Refused each day it is sent, over restarts of the app.
        for day in 0..30 {
            let now = START + day * DAY;
            let invite = profile.invite("srv", 7).unwrap();
            assert_eq!(sent(Some(&invite), None, now), (Some(TOKEN), None));
            profile.refuse_invite("srv", 7, now).unwrap();
            drop(profile);
            profile = NativeProfile::open(dir.path()).unwrap();
            let invite = profile.invite("srv", 7).unwrap();
            assert_eq!(invite, kept(Some((START, now))));
            assert_eq!(sent(Some(&invite), None, now + DAY - 1), (None, None));
        }
        // It works again: the month starts anew.
        profile.keep_invite("srv", 7, TOKEN).unwrap();
        assert_eq!(profile.invite("srv", 7), Some(kept(None)));
        assert_eq!(profile.kept_invites().unwrap().len(), 1);
        profile.refuse_invite("srv", 7, START).unwrap();
        // Another account's leaves the mark alone.
        profile.keep_invite("srv", 8, TOKEN).unwrap();
        profile.refuse_invite("srv", 8, START).unwrap();
        assert_eq!(profile.kept_invites().unwrap().len(), 4);
        assert_eq!(profile.invite("srv", 7), Some(kept(Some((START, START)))));
        // Refused a month after the first time, it is gone for good.
        (profile.refuse_invite("srv", 7, START + 30 * DAY)).unwrap();
        assert_eq!(profile.invite("srv", 7), None);
        assert_eq!(profile.kept_invites().unwrap().len(), 2);
        // Removing the server leaves nothing of either.
        profile.forget_invites("srv").unwrap();
        assert!(profile.kept_invites().unwrap().is_empty());
    }

    #[test]
    fn a_refused_invite_waits_a_day_unless_its_link_is_opened() {
        const DAY: u64 = 24 * 3_600_000;
        let now = 100 * DAY;
        let other = "BbCdEfGhIjKlMnOpQrSt_-";
        let works = kept(None);
        let refused = |ago: u64| kept(Some((DAY, now - ago)));
        for (invite, opened, expected) in [
            (None, None, (None, None)),
            (None, Some(other), (None, Some(other))),
            (Some(&works), None, (Some(TOKEN), None)),
            // Its own link is not sent a second time.
            (Some(&works), Some(TOKEN), (Some(TOKEN), None)),
            (Some(&works), Some(other), (Some(TOKEN), Some(other))),
            (Some(&refused(0)), None, (None, None)),
            (Some(&refused(DAY - 1)), None, (None, None)),
            (Some(&refused(DAY)), None, (Some(TOKEN), None)),
            // The person opened its link again.
            (Some(&refused(0)), Some(TOKEN), (Some(TOKEN), None)),
            // Another link's is the one worth trying.
            (Some(&refused(0)), Some(other), (None, Some(other))),
            (Some(&refused(DAY)), Some(other), (None, Some(other))),
            // The clock was ahead when it was refused.
            (Some(&kept(Some((1, now + DAY)))), None, (Some(TOKEN), None)),
        ] {
            assert_eq!(sent(invite, opened, now), expected, "{invite:?} {opened:?}");
        }
    }

    #[tokio::test]
    async fn each_invite_is_sent_once_and_only_where_it_is_needed() {
        use Stand::{Kept, Nothing, Opened};
        let dead = || Err(Error::InviteInvalid("gone".into()));
        let asks = || Err(Error::PasswordRequired);
        // (kept, opened), what each attempt answers, and what comes of it.
        for (kept, opened, answers, result, sent) in [
            // A kept one that works is all it takes; no other use is spent.
            (true, true, vec![Ok(1)], Ok(1), vec![Kept]),
            // One that is over: in without it, or the password is asked for.
            (true, false, vec![dead(), Ok(2)], Ok(2), vec![Kept, Nothing]),
            (
                true,
                false,
                vec![dead(), asks()],
                Err(Error::InviteOver),
                vec![Kept, Nothing],
            ),
            (false, false, vec![asks()], asks(), vec![Nothing]),
            // A link to a server that lets this person in is not used up,
            // and it does not matter whether it still works.
            (false, true, vec![Ok(3)], Ok(3), vec![Nothing]),
            // It stands in for a password the person would be asked for.
            (
                false,
                true,
                vec![asks(), Ok(4)],
                Ok(4),
                vec![Nothing, Opened],
            ),
            (
                false,
                true,
                vec![asks(), dead()],
                Err(Error::InviteOver),
                vec![Nothing, Opened],
            ),
            (true, true, vec![dead(), Ok(5)], Ok(5), vec![Kept, Nothing]),
            // A new link works at once where the kept one no longer does.
            (
                true,
                true,
                vec![dead(), asks(), Ok(6)],
                Ok(6),
                vec![Kept, Nothing, Opened],
            ),
            // Two refusals are the most a sign-in costs.
            (
                true,
                true,
                vec![dead(), asks(), dead()],
                Err(Error::InviteOver),
                vec![Kept, Nothing, Opened],
            ),
            // Any other refusal ends it there.
            (
                true,
                true,
                vec![Err(Error::SlowDown)],
                Err(Error::SlowDown),
                vec![Kept],
            ),
            (
                false,
                true,
                vec![Err(Error::Banned(String::new()))],
                Err(Error::Banned(String::new())),
                vec![Nothing],
            ),
        ] {
            let refused = |a: &&Result<i32, Error>| matches!(a, Err(Error::InviteInvalid(_)));
            assert!(answers.iter().filter(refused).count() <= 2);
            let mut answers = answers.into_iter();
            let mut seen = Vec::new();
            let got = with_invites(kept, opened, false, |stand| {
                seen.push(stand);
                std::future::ready(answers.next().unwrap())
            })
            .await;
            assert_eq!(got, result.map(|n| (*sent.last().unwrap(), n)));
            assert_eq!(seen, sent);
        }
    }

    #[tokio::test]
    async fn an_opened_link_goes_first_where_members_spend_no_use() {
        use Stand::{Kept, Nothing, Opened};
        let dead = || Err(Error::InviteInvalid("gone".into()));
        let asks = || Err(Error::PasswordRequired);
        for (kept, opened, answers, result, sent) in [
            // Its channel is known from this one's answer.
            (true, true, vec![Ok(1)], Ok(1), vec![Opened]),
            (false, true, vec![Ok(1)], Ok(1), vec![Opened]),
            // One that is over costs a refusal, and stops nobody.
            (
                true,
                true,
                vec![dead(), Ok(2)],
                Ok(2),
                vec![Opened, Nothing],
            ),
            (
                true,
                true,
                vec![dead(), asks(), Ok(3)],
                Ok(3),
                vec![Opened, Nothing, Kept],
            ),
            (
                true,
                true,
                vec![dead(), asks(), dead()],
                Err(Error::InviteOver),
                vec![Opened, Nothing, Kept],
            ),
            (
                false,
                true,
                vec![dead(), asks()],
                Err(Error::InviteOver),
                vec![Opened, Nothing],
            ),
            (
                false,
                true,
                vec![Err(Error::SlowDown)],
                Err(Error::SlowDown),
                vec![Opened],
            ),
            // The link of the kept invite, or none: as ever.
            (true, false, vec![Ok(4)], Ok(4), vec![Kept]),
            (true, false, vec![dead(), Ok(5)], Ok(5), vec![Kept, Nothing]),
        ] {
            let mut answers = answers.into_iter();
            let mut seen = Vec::new();
            let got = with_invites(kept, opened, true, |stand| {
                seen.push(stand);
                std::future::ready(answers.next().unwrap())
            })
            .await;
            assert_eq!(got, result.map(|n| (*sent.last().unwrap(), n)));
            assert_eq!(seen, sent);
        }
    }

    #[test]
    fn a_link_to_a_saved_server_is_known_without_asking_it() {
        let link = link("home").unwrap();
        let pin = |b: u8| Some(vec![format!("{b:02X}"); 32].join(":"));
        let info = |address: &str, pin, id: Option<&str>| crate::discovery::BookmarkInfo {
            name: "Home".into(),
            address: address.into(),
            startup: false,
            pin,
            server_id: id.map(Into::into),
        };
        for (bookmark, known) in [
            (info("home:9987", pin(0xab), Some("srv")), true),
            // Vouched for by a public authority, so not pinned.
            (info("home:9987", None, Some("srv")), true),
            // Trusting another certificate than the link's: never passed over.
            (info("home:9987", pin(0xac), Some("srv")), false),
            // Added by its address and never reached.
            (info("home:9987", None, None), false),
            (info("home:9000", pin(0xab), Some("srv")), false),
            (info("else:9987", pin(0xab), Some("srv")), false),
        ] {
            assert_eq!(link.leads_to(&bookmark), known, "{}", bookmark.address);
        }
    }
}
