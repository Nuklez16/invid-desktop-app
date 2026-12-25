//! Link previews in channel chat (docs/native/link-previews.md): the
//! sender's app reads the first link of a message and makes a small card,
//! its title, description, site and a picture, which goes sealed with the
//! message. Readers never contact the linked site.
//!
//! Fetching is careful about where it goes: HTTPS on port 443 only, every
//! address checked to be public after this app resolves it itself and then
//! connected to directly (no second lookup), at most three redirects, each
//! checked the same way, a 512 KiB page, a 5 MiB picture, 5 seconds, no
//! cookies, no referrer and nothing about the person.
use crate::text::markup;
use http_body_util::{BodyExt, Full};
use hyper::{Request, body::Bytes};
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::time::timeout_at;
use url::Url;

/// The longest title, description and site name, in characters.
pub const TITLE_MAX: usize = 80;
pub const DESCRIPTION_MAX: usize = 200;
pub const SITE_MAX: usize = 40;
/// The longest side of a thumbnail as sent.
pub const THUMB_SIDE: u32 = 480;
/// The most a thumbnail's JPEG may be: the server's 512 KiB of ciphertext,
/// less the tag, with room to spare.
pub const THUMB_BUDGET: usize = 480 * 1024;

const PAGE_LIMIT: usize = 512 * 1024;
const IMAGE_LIMIT: usize = 5 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(5);
const REDIRECTS: usize = 3;
const CACHE_FOR: Duration = Duration::from_secs(10 * 60);
const CACHE_SIZE: usize = 64;
const IN_FLIGHT: usize = 2;
const USER_AGENT: &str = "InvidDesktop link preview";
const PICTURE_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/webp", "image/gif"];

/// A card the sender's app made, ready to go with a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The link as it is written in the message.
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    pub site: Option<String>,
    pub image: Option<Thumbnail>,
}

/// A card's picture, re-encoded here as a JPEG of at most `THUMB_SIDE`
/// pixels a side and `THUMB_BUDGET` bytes.
#[derive(Clone, PartialEq)]
pub struct Thumbnail {
    pub jpeg: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Thumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Thumbnail({}x{}, {} bytes)",
            self.width,
            self.height,
            self.jpeg.len()
        )
    }
}

// ---- Which link --------------------------------------------------------------

/// The links of a message a card may be made for, in order: web addresses
/// in its text, not in code and not in a spoiler.
pub fn body_links(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in markup::parse(body) {
        let (markup::Block::Text(spans) | markup::Block::Quote(spans)) = block else {
            continue;
        };
        for span in spans
            .iter()
            .filter(|s| !s.style.code && s.style.spoiler.is_none())
        {
            out.extend(markup::links(&span.text).into_iter().map(|(_, url)| url));
        }
    }
    out
}

/// The link a card would be made for: the first in the message's text.
pub fn first_link(body: &str) -> Option<String> {
    body_links(body).into_iter().next()
}

// ---- Where it may go --------------------------------------------------------

/// Whether an address is on the public internet: never this computer, a
/// private or shared network, link-local, multicast, reserved or
/// documentation ranges, nor those written as IPv6.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0                                   // "this network", unspecified
        || a == 10                             // private
        || a == 127                            // loopback
        || (a == 100 && (64..128).contains(&b)) // shared (CGNAT)
        || (a == 169 && b == 254)              // link-local
        || (a == 172 && (16..32).contains(&b)) // private
        || (a == 192 && b == 0 && c == 0)      // protocol assignments
        || (a == 192 && b == 0 && c == 2)      // documentation
        || (a == 192 && b == 88 && c == 99)    // 6to4 relay
        || (a == 192 && b == 168)              // private
        || (a == 198 && (18..20).contains(&b)) // benchmarking
        || (a == 198 && b == 51 && c == 100)   // documentation
        || (a == 203 && b == 0 && c == 113)    // documentation
        || a >= 224) // multicast, reserved, broadcast
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let embedded = || {
        let o = ip.octets();
        Ipv4Addr::new(o[12], o[13], o[14], o[15])
    };
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    // NAT64 (64:ff9b::/96) reaches the IPv4 address inside it.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
        return public_v4(embedded());
    }
    // IPv4-translated (::ffff:0:0:0/96, SIIT) too.
    if s[0..4] == [0; 4] && s[4] == 0xffff && s[5] == 0 {
        return public_v4(embedded());
    }
    // Local-use NAT64 (64:ff9b:1::/48) is a network's own translator,
    // whose prefix length (and so where the IPv4 address sits) only it
    // knows: never.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1 {
        return false;
    }
    // 6to4 (2002::/16) too, from the 32 bits after its prefix.
    if s[0] == 0x2002 {
        let [_, _, a, b, c, d, ..] = ip.octets();
        return public_v4(Ipv4Addr::new(a, b, c, d));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || s[0..6] == [0; 6]                 // IPv4-compatible and other ::/96
        || s[0] & 0xff00 == 0xff00           // multicast
        || s[0] & 0xfe00 == 0xfc00           // unique local
        || s[0] & 0xffc0 == 0xfe80           // link-local
        || s[0] & 0xffc0 == 0xfec0           // site-local
        || (s[0] == 0x0100 && s[1..4] == [0; 3]) // discard
        || (s[0] == 0x2001 && s[1] == 0)     // Teredo
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x2001 && s[1] < 0x0200)) // other IETF protocol assignments
}

/// How this app reaches sites for previews. Only tests give it another
/// resolver, port, trust store or address rule.
struct Net {
    tls: Arc<rustls::ClientConfig>,
    #[cfg(test)]
    test: Option<tests::Lab>,
}

/// A response's final address, type and body (up to the limit asked for).
struct Got {
    url: Url,
    mime: String,
    body: Vec<u8>,
    /// The whole body was read.
    whole: bool,
}

/// Stops a connection's driver when the exchange is over.
struct Driver(tokio::task::AbortHandle);
impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Net {
    fn production() -> Self {
        static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
        let tls = CONFIG
            .get_or_init(|| {
                let roots = rustls::RootCertStore::from_iter(
                    webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
                );
                Arc::new(
                    rustls::ClientConfig::builder_with_provider(Arc::new(
                        rustls::crypto::aws_lc_rs::default_provider(),
                    ))
                    .with_safe_default_protocol_versions()
                    .expect("TLS 1.2 and 1.3")
                    .with_root_certificates(roots)
                    .with_no_client_auth(),
                )
            })
            .clone();
        Self {
            tls,
            #[cfg(test)]
            test: None,
        }
    }

    fn allowed(&self, ip: IpAddr) -> bool {
        #[cfg(test)]
        if let Some(lab) = &self.test {
            return (lab.allow)(ip);
        }
        public(ip)
    }

    fn port(&self) -> u16 {
        #[cfg(test)]
        if let Some(lab) = &self.test {
            return lab.port;
        }
        443
    }

    /// The address to connect to for `host`: the first public one it
    /// resolves to, looked up once here and then used as it is.
    async fn resolve(&self, host: &url::Host<&str>) -> Option<IpAddr> {
        let found: Vec<IpAddr> = match host {
            url::Host::Ipv4(ip) => vec![IpAddr::V4(*ip)],
            url::Host::Ipv6(ip) => vec![IpAddr::V6(*ip)],
            url::Host::Domain(name) => {
                #[cfg(test)]
                if let Some(lab) = &self.test {
                    let ips = lab.hosts.get(*name).cloned().unwrap_or_default();
                    return ips.into_iter().find(|ip| self.allowed(*ip));
                }
                tokio::net::lookup_host((*name, 443))
                    .await
                    .ok()?
                    .map(|a| a.ip())
                    .collect()
            }
        };
        found.into_iter().find(|ip| self.allowed(*ip))
    }

    /// A GET of `url` and up to three redirects, each checked as the first.
    /// `limit` says how much of a body of each type to read, or that the
    /// type isn't wanted.
    async fn get(
        &self,
        url: Url,
        accept: &str,
        limit: impl Fn(&str) -> Option<usize>,
    ) -> Option<Got> {
        let mut url = url;
        for _ in 0..=REDIRECTS {
            url = https(url)?;
            let host = url.host()?;
            let name = match &host {
                url::Host::Domain(d) => rustls::pki_types::ServerName::try_from(d.to_string()),
                url::Host::Ipv4(ip) => Ok(rustls::pki_types::ServerName::from(IpAddr::V4(*ip))),
                url::Host::Ipv6(ip) => Ok(rustls::pki_types::ServerName::from(IpAddr::V6(*ip))),
            }
            .ok()?;
            let host_header = host.to_string();
            let ip = self.resolve(&host).await?;
            let tcp = tokio::net::TcpStream::connect((ip, self.port()))
                .await
                .ok()?;
            let _ = tcp.set_nodelay(true);
            let tls = tokio_rustls::TlsConnector::from(self.tls.clone())
                .connect(name, tcp)
                .await
                .ok()?;
            let (mut tx, conn) = hyper::client::conn::http1::Builder::new()
                .max_headers(64)
                .handshake(hyper_util::rt::TokioIo::new(tls))
                .await
                .ok()?;
            let _driver = Driver(tokio::spawn(conn).abort_handle());
            let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
            let request = Request::get(target)
                .header("Host", host_header)
                .header("User-Agent", USER_AGENT)
                .header("Accept", accept)
                .header("Accept-Language", "en")
                .header("Connection", "close")
                .body(Full::new(Bytes::new()))
                .ok()?;
            let reply = tx.send_request(request).await.ok()?;
            let status = reply.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let to = reply.headers().get("location")?.to_str().ok()?;
                url = url.join(to).ok()?;
                continue;
            }
            if !reply.status().is_success() {
                return None;
            }
            let mime = reply
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let limit = limit(&mime)?;
            let (body, whole) = read(reply.into_body(), limit).await?;
            return Some(Got {
                url,
                mime,
                body,
                whole,
            });
        }
        None
    }
}

/// A link as fetched: HTTPS (an `http:` one is asked for over HTTPS
/// instead), port 443, no user name or password.
fn https(mut url: Url) -> Option<Url> {
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

/// Up to `limit` bytes of a body: whether that was all of it.
async fn read(mut body: hyper::body::Incoming, limit: usize) -> Option<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.ok()?.into_data() else {
            continue;
        };
        if out.len() + data.len() > limit {
            let room = limit - out.len();
            out.extend_from_slice(&data[..room]);
            return Some((out, false));
        }
        out.extend_from_slice(&data);
    }
    Some((out, true))
}

// ---- What the page says -------------------------------------------------------

/// A card's text: entities already decoded by the parser, no control or
/// reordering characters, spaces collapsed, at most `max` characters (an
/// ellipsis ends one cut short). `None` when nothing is left.
pub fn clean(text: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    for word in text
        .split(|c: char| c.is_whitespace() || crate::e2ee::hidden_char(c))
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        return None;
    }
    if out.chars().count() > max {
        let cut: String = out.chars().take(max - 1).collect();
        out = format!("{}…", cut.trim_end());
    }
    Some(out)
}

/// What a page says of itself.
#[derive(Debug, PartialEq)]
struct Page {
    title: String,
    description: Option<String>,
    site: Option<String>,
    image: Option<Url>,
}

/// Open Graph, then Twitter's tags, then the page's own title and
/// description. No title, no card.
fn parse_page(html: &str, base: &Url) -> Option<Page> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let meta = Selector::parse("meta").ok()?;
    let mut tags: Vec<(String, String)> = Vec::new();
    for el in doc.select(&meta).take(512) {
        let v = el.value();
        let (Some(key), Some(content)) = (
            v.attr("property").or_else(|| v.attr("name")),
            v.attr("content"),
        ) else {
            continue;
        };
        tags.push((key.trim().to_ascii_lowercase(), content.to_owned()));
    }
    let tag = |names: &[&str]| {
        names.iter().find_map(|name| {
            tags.iter()
                .find(|(k, v)| k == name && !v.trim().is_empty())
                .map(|(_, v)| v.clone())
        })
    };
    let own_title = Selector::parse("title")
        .ok()
        .and_then(|s| doc.select(&s).next().map(|t| t.text().collect::<String>()));
    let title = tag(&["og:title", "twitter:title"])
        .or(own_title)
        .and_then(|t| clean(&t, TITLE_MAX))?;
    let description = tag(&["og:description", "twitter:description", "description"])
        .and_then(|d| clean(&d, DESCRIPTION_MAX));
    let site = tag(&["og:site_name"])
        .and_then(|s| clean(&s, SITE_MAX))
        .or_else(|| site_of(base));
    let image = tag(&[
        "og:image",
        "og:image:url",
        "og:image:secure_url",
        "twitter:image",
        "twitter:image:src",
    ])
    .and_then(|src| base.join(src.trim()).ok())
    .and_then(https);
    Some(Page {
        title,
        description,
        site,
        image,
    })
}

/// The site's name from its address: the host without `www.`.
fn site_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    clean(host, SITE_MAX)
}

/// The name of a file a link points at, from its path.
fn file_name(url: &Url) -> Option<String> {
    let last = url.path_segments()?.rev().find(|s| !s.is_empty())?;
    let bytes: Vec<u8> = percent_decode(last);
    clean(&String::from_utf8_lossy(&bytes), TITLE_MAX)
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(Some(h)), Some(Some(l))) = (
                bytes.get(i + 1).map(|b| hex(*b)),
                bytes.get(i + 2).map(|b| hex(*b)),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

// ---- The picture --------------------------------------------------------------

/// Whether bytes are what their type says, by their first bytes.
fn sniffed(mime: &str, data: &[u8]) -> bool {
    let at = |n: usize, tag: &[u8]| data.get(n..).is_some_and(|b| b.starts_with(tag));
    match mime {
        "image/jpeg" => at(0, b"\xff\xd8\xff"),
        "image/png" => at(0, b"\x89PNG\r\n\x1a\n"),
        "image/gif" => at(0, b"GIF87a") || at(0, b"GIF89a"),
        "image/webp" => at(0, b"RIFF") && at(8, b"WEBP"),
        _ => false,
    }
}

/// A picture made into a thumbnail: decoded with bounds, fitted within
/// `THUMB_SIDE`, laid on white and encoded as JPEG within `THUMB_BUDGET`.
/// The original bytes never go on.
fn thumbnail(mime: &str, data: &[u8]) -> Option<Thumbnail> {
    if !PICTURE_TYPES.contains(&mime) || !sniffed(mime, data) || data.len() > IMAGE_LIMIT {
        return None;
    }
    let source = crate::avatars::preview_source(data).ok()?;
    let rgba = image::RgbaImage::from_raw(source.width, source.height, source.rgba().to_vec())?;
    for (side, quality) in [(THUMB_SIDE, 80), (THUMB_SIDE, 60), (320, 60), (240, 50)] {
        let (w, h) = fit(source.width, source.height, side);
        let scaled = if (w, h) == (source.width, source.height) {
            rgba.clone()
        } else {
            image::imageops::resize(&rgba, w, h, image::imageops::FilterType::Triangle)
        };
        let mut rgb = image::RgbImage::new(w, h);
        for (to, from) in rgb.pixels_mut().zip(scaled.pixels()) {
            let a = u16::from(from[3]);
            let over = |c: u8| ((u16::from(c) * a + 255 * (255 - a)) / 255) as u8;
            *to = image::Rgb([over(from[0]), over(from[1]), over(from[2])]);
        }
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode_image(&rgb)
            .ok()?;
        if jpeg.len() <= THUMB_BUDGET {
            return Some(Thumbnail {
                jpeg: Arc::new(jpeg),
                width: w,
                height: h,
            });
        }
    }
    None
}

/// A size within `side` a side, keeping the shape, never larger.
fn fit(w: u32, h: u32, side: u32) -> (u32, u32) {
    if w <= side && h <= side {
        return (w.max(1), h.max(1));
    }
    let scale = f64::from(side) / f64::from(w.max(h));
    (
        ((f64::from(w) * scale).round() as u32).clamp(1, side),
        ((f64::from(h) * scale).round() as u32).clamp(1, side),
    )
}

// ---- Making a card --------------------------------------------------------------

/// Cards made recently, by link: retyping a message doesn't fetch again.
struct Fetcher {
    net: Net,
    cache: Mutex<VecDeque<(String, Instant, Option<Card>)>>,
    permits: tokio::sync::Semaphore,
}

impl Fetcher {
    fn new(net: Net) -> Self {
        Self {
            net,
            cache: Mutex::new(VecDeque::new()),
            permits: tokio::sync::Semaphore::new(IN_FLIGHT),
        }
    }

    fn cached(&self, url: &str) -> Option<Option<Card>> {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|(_, at, _)| at.elapsed() < CACHE_FOR);
        cache
            .iter()
            .find(|(u, ..)| u == url)
            .map(|(.., c)| c.clone())
    }

    fn keep(&self, url: &str, card: Option<Card>) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|(u, ..)| u != url);
        cache.push_back((url.to_owned(), Instant::now(), card));
        while cache.len() > CACHE_SIZE {
            cache.pop_front();
        }
    }

    async fn card(&self, url: &str) -> Option<Card> {
        if let Some(known) = self.cached(url) {
            return known;
        }
        let _permit = self.permits.acquire().await.ok()?;
        if let Some(known) = self.cached(url) {
            return known;
        }
        let until = tokio::time::Instant::now() + DEADLINE;
        let card = self.make(url, until).await;
        self.keep(url, card.clone());
        card
    }

    async fn make(&self, link: &str, until: tokio::time::Instant) -> Option<Card> {
        let start = https(Url::parse(link).ok()?)?;
        #[cfg(not(test))]
        if let Some(media) = crate::watch::parse(link).filter(|m| m.has_oembed()) {
            return self.provider(link, &media, until).await;
        }
        let accept = "text/html,application/xhtml+xml";
        let got = timeout_at(
            until,
            self.net.get(start, accept, |mime| match mime {
                "text/html" | "application/xhtml+xml" => Some(PAGE_LIMIT),
                m if PICTURE_TYPES.contains(&m) => Some(IMAGE_LIMIT),
                _ => None,
            }),
        )
        .await
        .ok()??;
        if PICTURE_TYPES.contains(&got.mime.as_str()) {
            // A link to a picture: the picture, named by its file.
            let image = got
                .whole
                .then(|| thumbnail(&got.mime, &got.body))
                .flatten()?;
            return Some(Card {
                url: link.to_owned(),
                title: file_name(&got.url)?,
                description: None,
                site: site_of(&got.url),
                image: Some(image),
            });
        }
        let page = parse_page(&String::from_utf8_lossy(&got.body), &got.url)?;
        let image = match page.image {
            Some(src) => timeout_at(until, self.picture(src)).await.ok().flatten(),
            None => None,
        };
        Some(Card {
            url: link.to_owned(),
            title: page.title,
            description: page.description,
            site: page.site,
            image,
        })
    }

    /// A picture fetched as a page is: by type and by its bytes.
    async fn picture(&self, src: Url) -> Option<Thumbnail> {
        let accept = "image/webp,image/png,image/jpeg,image/gif";
        let got = self
            .net
            .get(src, accept, |mime| {
                PICTURE_TYPES.contains(&mime).then_some(IMAGE_LIMIT)
            })
            .await?;
        if !got.whole {
            return None;
        }
        let mime = got.mime.clone();
        tokio::task::spawn_blocking(move || thumbnail(&mime, &got.body))
            .await
            .ok()
            .flatten()
    }

    /// YouTube, SoundCloud and Spotify say what a link is through oEmbed,
    /// as Watch together reads its titles.
    #[cfg(not(test))]
    async fn provider(
        &self,
        link: &str,
        media: &crate::watch::Media,
        until: tokio::time::Instant,
    ) -> Option<Card> {
        let answer = timeout_at(until, crate::watch::oembed(media))
            .await
            .ok()??;
        let title = clean(answer["title"].as_str()?, TITLE_MAX)?;
        let image = match answer["thumbnail_url"]
            .as_str()
            .and_then(|u| Url::parse(u).ok())
        {
            Some(src) => timeout_at(until, self.picture(src)).await.ok().flatten(),
            None => None,
        };
        Some(Card {
            url: link.to_owned(),
            title,
            description: answer["author_name"]
                .as_str()
                .and_then(|a| clean(a, DESCRIPTION_MAX)),
            site: answer["provider_name"]
                .as_str()
                .and_then(|s| clean(s, SITE_MAX))
                .or_else(|| Some(media.provider.label().to_owned())),
            image,
        })
    }
}

/// The card for `url`, made here or kept from the last ten minutes; `None`
/// when the link can't be read or says nothing to show. Runs on Tokio.
pub async fn fetch(url: &str) -> Option<Card> {
    static FETCHER: OnceLock<Fetcher> = OnceLock::new();
    FETCHER
        .get_or_init(|| Fetcher::new(Net::production()))
        .card(url)
        .await
}

#[cfg(test)]
mod tests;
