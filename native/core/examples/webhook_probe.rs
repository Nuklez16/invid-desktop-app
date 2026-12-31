//! Integration fixture for webhook messages against the sibling server: the
//! server's webhook device is given the text keys of the channels with a
//! webhook, what is posted to the address Integrations shows and it seals is opened and verified by another member, a
//! channel nobody wrote in gets its first key by itself, and messages
//! changed in the server's database are refused.
mod kit;
use invid_core::{
    community::Request,
    session::{Error, Update, View},
    text::{AuthorKind, Content, Message},
    voice::Command,
    webhook::{Made, Webhook},
};
use kit::{Fixture, Peer, connect, please};
use std::time::{Duration, Instant};

fn webhooks<'a>(view: &'a View, channel: &str) -> Vec<&'a Message> {
    let here = view.text.channel.as_deref() == Some(channel);
    (view.text.messages.iter())
        .filter(|m| here && m.kind == AuthorKind::Webhook)
        .collect()
}

fn says(message: &Message, text: &str) -> bool {
    matches!(&message.content, Content::Text { body, verified: true, .. } if body == text)
}

async fn open(peer: &mut Peer, channel: &str) -> Result<(), Error> {
    peer.feed.voice(Command::OpenText(channel.into()));
    peer.until("an open channel", 20, |v| {
        v.text.channel.as_deref() == Some(channel) && !v.text.loading
    })
    .await
}

fn listed(view: &View, id: u64) -> Option<&Webhook> {
    view.community
        .webhooks
        .iter()
        .flatten()
        .find(|w| w.id == id)
}

/// Makes a webhook as Integrations does, and waits until it can post: that
/// takes a key this app gives the server by itself, as soon as it is made.
async fn create(peer: &mut Peer, number: u64, channel: &str) -> Result<Made, Error> {
    peer.feed.voice(Command::Community(Request::CreateWebhook {
        number,
        name: "Builds".into(),
        channel: channel.into(),
    }));
    let mine = |v: &View| v.community.webhook_answer == Some((number, true));
    peer.until("a webhook", 20, mine).await?;
    let (of, made) = peer.view.community.made_webhook.clone().expect("a webhook");
    assert_eq!(of, number);
    let (id, began) = (made.webhook.id, Instant::now());
    while !listed(&peer.view, id).is_some_and(|w| w.ready) {
        // Everyone else's app waits at least 3 s before it helps.
        assert!(began.elapsed() < Duration::from_millis(2900), "not ready");
        tokio::time::sleep(Duration::from_millis(200)).await;
        peer.feed.voice(Command::Community(Request::ListWebhooks));
        let _ = tokio::time::timeout(Duration::from_millis(200), async {
            while let Some(Update::Ready(view)) = peer.feed.next().await {
                peer.view = view;
            }
        })
        .await;
    }
    eprintln!("ready after {} ms", began.elapsed().as_millis());
    Ok(made)
}

/// The address as Integrations shows it.
fn address(peer: &Peer, made: &Made) -> String {
    let address = made.address(&peer.view.community).expect("an address");
    address.to_string()
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let [news, fresh, plain] = &fixture.texts[..] else {
        return Err(Error::Invalid);
    };
    let mut maker = connect(&fixture, 0).await?;
    let mut reader = connect(&fixture, 1).await?;
    // Has the keys, but opens the channel only when its messages were changed.
    let mut late = connect(&fixture, 2).await?;
    // Two channels people wrote in: one will have a webhook, one never.
    for channel in [plain, news] {
        open(&mut maker, channel).await?;
        maker.feed.voice(Command::SendText {
            channel: channel.clone(),
            body: "hello".into(),
        });
        maker
            .until("the first message", 60, |v| {
                v.text.messages.iter().any(|m| says(m, "hello")) && !v.text.sending
            })
            .await?;
    }
    open(&mut reader, news).await?;
    assert!(!reader.view.text.webhook_reads);
    // Someone else has written there too: the server tries the key it is
    // given on that, and has to find that it opens it.
    reader.feed.voice(Command::SendText {
        channel: news.clone(),
        body: "me too".into(),
    });
    maker
        .until("the other's message", 60, |v| {
            v.text.messages.iter().any(|m| says(m, "me too"))
        })
        .await?;

    // The port is off: the webhook is made all the same.
    let made = create(&mut maker, 1, news).await?;
    assert_eq!(maker.view.community.integrations_port, None);
    assert_eq!(made.address(&maker.view.community), None);
    println!("Unreachable");
    for peer in [&mut maker, &mut reader] {
        peer.until("the notice", 20, |v| v.text.webhook_reads)
            .await?;
    }
    please("Turn the port on").await;
    maker
        .until("the port", 20, |v| v.community.integrations_port.is_some())
        .await?;
    please(&format!("Post to News {}", address(&maker, &made))).await;
    reader
        .until("the post", 30, |v| {
            webhooks(v, news).iter().any(|m| says(m, "**Deployed**"))
        })
        .await?;
    let post = webhooks(&reader.view, news)[0].clone();
    assert_eq!(post.kind, AuthorKind::Webhook);
    assert_eq!(post.author, "Builds");
    assert_eq!(post.shown_name.as_deref(), Some("GitHub"));
    assert_eq!(post.embeds[0].title.as_deref(), Some("Build passed"));
    assert_eq!(post.embeds[0].fields.len(), 1);
    assert!(!reader.view.text.webhook_key_changed);
    println!("Opened");

    // Nobody ever wrote here, so nobody made a key until now.
    open(&mut reader, fresh).await?;
    let gone = create(&mut maker, 2, fresh).await?;
    let old = address(&maker, &gone);
    please(&format!("Post to Fresh {old}")).await;
    reader
        .until("the first post", 30, |v| {
            webhooks(v, fresh).iter().any(|m| says(m, "first"))
        })
        .await?;
    println!("Started");

    let outcome = maker.ask(Request::DeleteWebhook(gone.webhook.id)).await?;
    assert!(outcome.ok);
    please(&format!("Post after deletion {old}")).await;
    // Until the next key the server could still read what is written, so
    // nothing is written under this one.
    open(&mut maker, fresh).await?;
    maker
        .until("no webhook", 20, |v| !v.text.webhook_reads)
        .await?;
    maker.feed.voice(Command::SendText {
        channel: fresh.clone(),
        body: "just us".into(),
    });
    reader
        .until("a message after the webhook", 60, |v| {
            v.text.messages.iter().any(|m| says(m, "just us"))
        })
        .await?;
    reader
        .until("no notice", 20, |v| {
            !v.text.webhook_reads && !v.text.webhook_still_reads
        })
        .await?;
    for peer in [&maker, &reader] {
        let listed = |name: &str| {
            let line = format!("Webhooks can post in {name},");
            let log = peer.view.board.log.entries.iter();
            log.filter(|e| e.text.starts_with(&line)).count()
        };
        assert_eq!(
            (listed("News"), listed("Fresh"), listed("Plain")),
            (1, 1, 0)
        );
    }
    please("Look at the keys of Fresh").await;
    println!("Deleted");

    please("Change what is stored").await;
    // The server was started again: its key is the one pinned before.
    // Everyone is back before it is stopped again.
    let (a, b, c) = tokio::join!(again(&mut maker), again(&mut reader), again(&mut late));
    a.and(b).and(c)?;
    open(&mut late, news).await?;
    late.until("the untouched post", 30, |v| {
        webhooks(v, news).iter().any(|m| says(m, "untouched"))
    })
    .await?;
    let all = webhooks(&late.view, news);
    // Changed text, another device's name on it, and one posted twice.
    assert_eq!(all.len(), 4);
    let refused = (all.iter()).filter(|m| m.content == Content::Unreadable);
    assert_eq!(refused.count(), 3);
    assert!((all.iter()).all(|m| m.content != Content::Unreadable || m.embeds.is_empty()));
    println!("Refused");

    please("Replace the webhook key").await;
    for peer in [&mut maker, &mut reader, &mut late] {
        let told = |v: &View| {
            let log = v.board.log.entries.iter();
            log.filter(|e| e.text.contains("webhook key changed"))
                .count()
        };
        peer.until("the changed key", 30, |v| told(v) > 0).await?;
        open(peer, news).await?;
        assert!(peer.view.text.webhook_key_changed);
        assert_eq!(told(&peer.view), 1);
    }
    please("Look at the new key").await;
    late.until("the untouched post again", 30, |v| {
        webhooks(v, news).iter().any(|m| says(m, "untouched"))
    })
    .await?;
    println!("Changed");

    please("Turn the port off").await;
    maker
        .until("no port", 20, |v| v.community.integrations_port.is_none())
        .await?;
    assert_eq!(made.address(&maker.view.community), None);
    Ok(())
}

/// Waits until a lost connection is back.
async fn again(peer: &mut Peer) -> Result<(), Error> {
    let wait = async {
        let mut lost = false;
        loop {
            match peer.feed.next().await {
                Some(Update::Reconnecting(_)) => lost = true,
                Some(Update::Ready(view)) if lost => {
                    peer.view = view;
                    return Ok(());
                }
                Some(Update::Ended(error)) => return Err(error),
                None => return Err(Error::Transport),
                _ => {}
            }
        }
    };
    let wait = tokio::time::timeout(std::time::Duration::from_secs(30), wait);
    wait.await.map_err(|_| Error::Timeout)?
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run(kit::fixture())).expect("the probe");
    println!("Done");
}
