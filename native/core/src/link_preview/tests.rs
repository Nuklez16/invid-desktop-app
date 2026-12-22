//! Link previews against a local HTTPS server whose throwaway certificate
//! (testdata/, for `*.test` names only) these tests alone trust. Nothing
//! here reaches the internet: every name resolves through `Lab::hosts`.
use super::*;
use std::collections::HashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What the tests change about how sites are reached.
pub(super) struct Lab {
    pub(super) port: u16,
    pub(super) hosts: HashMap<String, Vec<IpAddr>>,
    pub(super) allow: fn(IpAddr) -> bool,
}

/// A reply from the test site.
enum Reply {
    Body(&'static str, Vec<u8>),
    Redirect(String),
    Slow,
}

/// The requests the site took, head and all.
type Heard = Arc<Mutex<Vec<String>>>;

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(x * 7) as u8, (y * 13) as u8, ((x ^ y) * 3) as u8, 255])
    })
    .write_to(&mut out, image::ImageFormat::Png)
    .unwrap();
    out.into_inner()
}

fn route(path: &str) -> Reply {
    let html = |s: &str| Reply::Body("text/html; charset=utf-8", s.as_bytes().to_vec());
    match path {
        "/page" => html(
            r#"<!doctype html><html><head><title>Fallback</title>
            <meta property="og:title" content="Example &amp; Co   rocks">
            <meta property="og:description" content="A page&#10;about &quot;things&quot;.">
            <meta property="og:site_name" content="Example">
            <meta property="og:image" content="/img.png">
            </head><body>hi</body></html>"#,
        ),
        "/twitter" => html(
            r#"<html><head><meta name="twitter:title" content="Bird">
            <meta name="twitter:description" content="Tweet">
            <meta name="twitter:image" content="pics/tall.png"></head></html>"#,
        ),
        "/plain" => html(
            "<html><head><title> Just a\u{202e} title\u{7} </title>\
             <meta name=\"description\" content=\"Words\"></head></html>",
        ),
        "/untitled" => html("<html><head><meta name=description content=x></head></html>"),
        "/r1" => Reply::Redirect("/r2".into()),
        "/r2" => Reply::Redirect("https://example.test/r3".into()),
        "/r3" => Reply::Redirect("http://example.test/page".into()),
        "/r0" => Reply::Redirect("/r1".into()),
        "/to-private" => Reply::Redirect("https://private.test/page".into()),
        "/to-port" => Reply::Redirect("https://example.test:8443/page".into()),
        "/slow" => Reply::Slow,
        "/big" => {
            let mut page = b"<html><head><title>Big one</title></head><body>".to_vec();
            page.resize(2 * 1024 * 1024, b'x');
            Reply::Body("text/html", page)
        }
        "/pdf" => Reply::Body("application/pdf", b"%PDF-1.4".to_vec()),
        "/img.png" => Reply::Body("image/png", png(1200, 630)),
        "/pics/tall.png" => Reply::Body("image/png", png(300, 900)),
        "/photo%20one.png" => Reply::Body("image/png", png(64, 48)),
        "/lying" => html(
            r#"<html><head><title>Lies</title><meta property="og:image" content="/fake.png"></head></html>"#,
        ),
        "/fake.png" => Reply::Body("image/png", b"GIF89a not a png".to_vec()),
        "/far" => html(
            r#"<html><head><title>Far</title><meta property="og:image" content="https://private.test/img.png"></head></html>"#,
        ),
        _ => Reply::Body("text/plain", b"not found".to_vec()),
    }
}

/// The test site on a local port, and what it heard.
async fn site() -> (u16, Heard) {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let chain = vec![CertificateDer::from_pem_slice(include_bytes!("testdata/leaf.pem")).unwrap()];
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("testdata/leaf.key")).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(chain, key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard: Heard = Default::default();
    let log = heard.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, log) = (acceptor.clone(), log.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut head = Vec::new();
                let mut buf = [0; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16384 {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
                log.lock().unwrap().push(head);
                let reply = match route(&path) {
                    Reply::Body(mime, body) => {
                        let mut out = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        out.extend(body);
                        out
                    }
                    Reply::Redirect(to) => format!(
                        "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    Reply::Slow => {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        return;
                    }
                };
                let _ = tls.write_all(&reply).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, heard)
}

/// A fetcher that trusts the test site and finds every `.test` name on
/// this computer, except private.test, which is on a private network.
async fn lab() -> (Fetcher, Heard) {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let (port, heard) = site().await;
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(include_bytes!("testdata/ca.pem")).unwrap())
        .unwrap();
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let local = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let hosts = HashMap::from([
        ("example.test".to_owned(), vec![local]),
        ("img.test".to_owned(), vec![local]),
        // Private first: the public-looking answer after it is the one used.
        (
            "far.test".to_owned(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), local],
        ),
        (
            "private.test".to_owned(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))],
        ),
    ]);
    // This computer stands in for the internet; everything else still
    // follows the real rule.
    fn allow(ip: IpAddr) -> bool {
        ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || public(ip)
    }
    let net = Net {
        tls: Arc::new(tls),
        test: Some(Lab { port, hosts, allow }),
    };
    (Fetcher::new(net), heard)
}

fn hits(heard: &Heard, path: &str) -> usize {
    heard
        .lock()
        .unwrap()
        .iter()
        .filter(|h| h.starts_with(&format!("GET {path} ")))
        .count()
}

#[tokio::test]
async fn a_page_gives_its_open_graph_card_and_picture() {
    let (fetcher, heard) = lab().await;
    let card = fetcher
        .card("https://example.test/page")
        .await
        .expect("a card");
    assert_eq!(card.url, "https://example.test/page");
    assert_eq!(card.title, "Example & Co rocks");
    assert_eq!(
        card.description.as_deref(),
        Some("A page about \"things\".")
    );
    assert_eq!(card.site.as_deref(), Some("Example"));
    let image = card.image.expect("the picture");
    assert!(image.jpeg.starts_with(b"\xff\xd8\xff"));
    assert_eq!((image.width, image.height), (480, 252));
    // What was sent: who asks, and nothing about the person.
    let requests = heard.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    for head in &requests {
        let lower = head.to_ascii_lowercase();
        assert!(
            lower.contains("user-agent: inviddesktop link preview\r\n"),
            "{head}"
        );
        assert!(lower.contains("host: example.test\r\n"), "{head}");
        assert!(
            !lower.contains("cookie") && !lower.contains("referer"),
            "{head}"
        );
        assert!(!lower.contains("authorization"), "{head}");
    }
    assert!(
        requests[0]
            .to_ascii_lowercase()
            .contains("accept: text/html")
    );
    // Asked again within ten minutes: from memory.
    let again = fetcher.card("https://example.test/page").await.unwrap();
    assert_eq!(again.title, "Example & Co rocks");
    assert_eq!(hits(&heard, "/page"), 1);
}

#[tokio::test]
async fn twitter_tags_and_plain_titles_stand_in_and_no_title_is_no_card() {
    let (fetcher, _) = lab().await;
    let bird = fetcher.card("https://example.test/twitter").await.unwrap();
    assert_eq!(
        (bird.title.as_str(), bird.description.as_deref()),
        ("Bird", Some("Tweet"))
    );
    // No site name: the host.
    assert_eq!(bird.site.as_deref(), Some("example.test"));
    let tall = bird.image.unwrap();
    assert_eq!((tall.width, tall.height), (160, 480));
    let plain = fetcher.card("https://example.test/plain").await.unwrap();
    assert_eq!(plain.title, "Just a title");
    assert_eq!(plain.description.as_deref(), Some("Words"));
    assert!(plain.image.is_none());
    assert!(
        fetcher
            .card("https://example.test/untitled")
            .await
            .is_none()
    );
}

#[tokio::test]
async fn an_http_link_is_read_over_https_and_redirects_stop_at_three() {
    let (fetcher, heard) = lab().await;
    let card = fetcher
        .card("http://example.test/r1")
        .await
        .expect("three redirects");
    assert_eq!(card.url, "http://example.test/r1");
    assert_eq!(card.title, "Example & Co rocks");
    assert_eq!(hits(&heard, "/r3"), 1);
    // Four is too many: the page is never asked for.
    let before = hits(&heard, "/page");
    assert!(fetcher.card("https://example.test/r0").await.is_none());
    assert_eq!(hits(&heard, "/page"), before);
}

#[tokio::test]
async fn redirects_and_pictures_are_checked_like_the_link() {
    let (fetcher, heard) = lab().await;
    // To a private network: refused before connecting.
    assert!(
        fetcher
            .card("https://example.test/to-private")
            .await
            .is_none()
    );
    // To another port: refused.
    assert!(fetcher.card("https://example.test/to-port").await.is_none());
    assert!(
        fetcher
            .card("https://example.test:8443/page")
            .await
            .is_none()
    );
    assert!(
        fetcher
            .card("https://user:pw@example.test/page")
            .await
            .is_none()
    );
    assert!(fetcher.card("ftp://example.test/page").await.is_none());
    assert_eq!(hits(&heard, "/page"), 0);
    // A picture on a private network: the card comes without it.
    let far = fetcher.card("https://example.test/far").await.unwrap();
    assert!(far.image.is_none());
    // A name with a private and a public answer: the public one is used.
    assert!(fetcher.card("https://far.test/page").await.is_some());
    // A picture that isn't what its type says: left out.
    let lying = fetcher.card("https://example.test/lying").await.unwrap();
    assert_eq!(lying.title, "Lies");
    assert!(lying.image.is_none());
}

#[tokio::test]
async fn limits_on_size_type_and_time() {
    let (fetcher, _) = lab().await;
    // A large page is read up to 512 KiB, and what was read still counts.
    let got = fetcher
        .net
        .get(
            Url::parse("https://example.test/big").unwrap(),
            "text/html",
            |_| Some(PAGE_LIMIT),
        )
        .await
        .unwrap();
    assert_eq!((got.body.len(), got.whole), (PAGE_LIMIT, false));
    assert_eq!(
        fetcher
            .card("https://example.test/big")
            .await
            .unwrap()
            .title,
        "Big one"
    );
    // Not a page or a picture: nothing.
    assert!(fetcher.card("https://example.test/pdf").await.is_none());
    // A link to a picture: the picture, named by its file.
    let photo = fetcher
        .card("https://example.test/photo%20one.png")
        .await
        .unwrap();
    assert_eq!(photo.title, "photo one.png");
    assert_eq!(photo.site.as_deref(), Some("example.test"));
    assert_eq!(photo.image.map(|i| (i.width, i.height)), Some((64, 48)));
    // A site that never answers: given up after five seconds.
    let started = Instant::now();
    assert!(fetcher.card("https://example.test/slow").await.is_none());
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(4900) && took < Duration::from_secs(8),
        "{took:?}"
    );
}

#[test]
fn only_public_addresses_are_reached() {
    let refused = [
        "0.0.0.0",
        "0.1.2.3",
        "10.0.0.1",
        "10.255.255.255",
        "100.64.0.1",
        "100.127.255.254",
        "127.0.0.1",
        "127.8.8.8",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.8",
        "192.0.2.1",
        "192.168.1.1",
        "198.18.0.1",
        "198.51.100.7",
        "203.0.113.9",
        "224.0.0.1",
        "239.255.255.250",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:192.168.0.1",
        "::127.0.0.1",
        "64:ff9b::a00:1",
        "2002:c0a8:101::1",
        "64:ff9b:1::a00:1",
        "64:ff9b:1::808:808",
        "64:ff9b:1:ffff:ffff:ffff:ffff:ffff",
        "::ffff:0:127.0.0.1",
        "::ffff:0:10.0.0.1",
        "::ffff:0:169.254.169.254",
        "::ffff:0:192.168.1.1",
        "fc00::1",
        "fd12:3456::1",
        "fe80::1",
        "febf::1",
        "fec0::1",
        "ff02::1",
        "2001:db8::1",
        "2001::1",
        "100::1",
    ];
    for ip in refused {
        assert!(!public(ip.parse().unwrap()), "{ip} should be refused");
    }
    let accepted = [
        "1.1.1.1",
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "172.15.0.1",
        "172.32.0.1",
        "192.169.0.1",
        "2606:4700:4700::1111",
        "2a00:1450:4001::200e",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "2002:808:808::1",
        "::ffff:0:8.8.8.8",
    ];
    for ip in accepted {
        assert!(public(ip.parse().unwrap()), "{ip} should be accepted");
    }
}

#[test]
fn the_first_link_outside_code_and_spoilers_is_chosen() {
    assert_eq!(
        first_link("see https://a.example/x, ok"),
        Some("https://a.example/x".into())
    );
    assert_eq!(
        first_link("`https://code.example` and ||https://hidden.example|| then http://b.example"),
        Some("http://b.example".into())
    );
    assert_eq!(first_link("```\nhttps://block.example\n```"), None);
    assert_eq!(
        first_link("> quoted https://q.example"),
        Some("https://q.example".into())
    );
    assert_eq!(
        first_link("**https://bold.example**"),
        Some("https://bold.example".into())
    );
    assert_eq!(first_link("no links, www.example.com"), None);
    assert_eq!(first_link("https://user@x.example"), None);
    assert_eq!(
        body_links("https://one.example https://two.example"),
        ["https://one.example", "https://two.example"]
    );
}

#[test]
fn page_text_is_cleaned_and_kept_short() {
    let base = Url::parse("https://www.example.com/a/b").unwrap();
    let long = "x".repeat(500);
    let html = format!(
        r#"<meta property="og:title" content="{long}"><meta property="og:description" content="{long}">
        <meta property="og:site_name" content="{long}"><meta property="og:image" content="../c.png">"#
    );
    let page = parse_page(&html, &base).unwrap();
    assert_eq!(page.title.chars().count(), TITLE_MAX);
    assert!(page.title.ends_with('…'));
    assert_eq!(page.description.unwrap().chars().count(), DESCRIPTION_MAX);
    assert_eq!(page.site.unwrap().chars().count(), SITE_MAX);
    assert_eq!(
        page.image.unwrap().as_str(),
        "https://www.example.com/c.png"
    );
    // Hostile characters go, entities are read, the site comes from the host.
    let page = parse_page(
        "<title>\u{202e}A\u{1}B\u{2066} &lt;b&gt;\n\n  C</title><meta property=og:image content=http://cdn.example/i.jpg>",
        &base,
    )
    .unwrap();
    assert_eq!(page.title, "A B <b> C");
    assert_eq!(page.site.as_deref(), Some("example.com"));
    assert_eq!(page.image.unwrap().as_str(), "https://cdn.example/i.jpg");
    // An image elsewhere than HTTPS on 443 is left out.
    let page = parse_page(
        "<title>t</title><meta property=og:image content=https://cdn.example:8080/i.jpg>",
        &base,
    )
    .unwrap();
    assert!(page.image.is_none());
    assert!(parse_page("<title> \u{7} </title>", &base).is_none());
    assert_eq!(clean("  a \t b  ", 10).as_deref(), Some("a b"));
}

#[test]
fn pictures_are_checked_by_type_and_bytes_and_fit_the_budget() {
    let real = png(40, 30);
    assert!(sniffed("image/png", &real));
    assert!(!sniffed("image/jpeg", &real));
    assert!(!sniffed("image/png", b"GIF89a"));
    assert!(sniffed("image/gif", b"GIF89a...."));
    assert!(sniffed("image/webp", b"RIFF\0\0\0\0WEBPVP8 "));
    assert!(thumbnail("image/jpeg", &real).is_none());
    assert!(thumbnail("image/svg+xml", b"<svg/>").is_none());
    let small = thumbnail("image/png", &real).unwrap();
    assert_eq!((small.width, small.height), (40, 30));
    // Noise compresses badly: a large noisy picture still fits.
    let mut seed = 7u32;
    let noisy = image::RgbaImage::from_fn(1000, 700, |_, _| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let b = seed.to_le_bytes();
        image::Rgba([b[1], b[2], b[3], 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    noisy.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let bytes = bytes.into_inner();
    assert!(bytes.len() <= IMAGE_LIMIT);
    let thumb = thumbnail("image/png", &bytes).unwrap();
    assert!(thumb.jpeg.len() <= THUMB_BUDGET);
    assert_eq!((thumb.width, thumb.height), (480, 336));
    assert_eq!(fit(1200, 630, 480), (480, 252));
    assert_eq!(fit(10, 4000, 480), (1, 480));
    assert_eq!(fit(100, 50, 480), (100, 50));
}
