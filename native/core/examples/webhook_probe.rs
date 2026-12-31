//! Integration fixture for webhook messages against the sibling server: the
//! server's webhook device is given the text keys of the channels with a
//! webhook, what it seals is opened and verified by another member, a
//! channel nobody wrote in gets its first key by itself, and messages
//! changed in the server's database are refused.
mod kit;
use invid_core::{
    session::{Error, Update, View},
    text::{AuthorKind, Content, Message},
    voice::Command,
};
use kit::{Fixture, Peer, connect, please};
use serde_json::{Value, json};
use tokio::sync::oneshot;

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

/// Asks for something; its answer comes once the connection is read.
fn request(peer: &Peer, record: Value) -> oneshot::Receiver<Value> {
    let (to, answer) = oneshot::channel();
    peer.feed.voice(Command::Request(record, to));
    answer
}

/// Makes a webhook: its token, which only this throwaway server takes.
async fn create(peer: &Peer, channel: &str) -> String {
    let record = json!({"op":"webhook.create","name":"Builds","channelId":channel});
    let made = request(peer, record).await.expect("an answer");
    made["token"].as_str().expect("a token").to_owned()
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

    let token = create(&maker, news).await;
    for peer in [&mut maker, &mut reader] {
        peer.until("the notice", 20, |v| v.text.webhook_reads)
            .await?;
    }
    please(&format!("Post to News {token}")).await;
    reader
        .until("the post", 30, |v| {
            webhooks(v, news).iter().any(|m| says(m, "**Deployed**"))
        })
        .await?;
    let post = webhooks(&reader.view, news)[0].clone();
    assert_eq!(post.author, "Builds");
    assert_eq!(post.shown_name.as_deref(), Some("GitHub"));
    assert_eq!(post.embeds[0].title.as_deref(), Some("Build passed"));
    assert_eq!(post.embeds[0].fields.len(), 1);
    assert!(!reader.view.text.webhook_key_changed);
    println!("Opened");

    // Nobody ever wrote here, so nobody made a key until now.
    open(&mut reader, fresh).await?;
    let token = create(&maker, fresh).await;
    please(&format!("Post to Fresh {token}")).await;
    reader
        .until("the first post", 30, |v| {
            webhooks(v, fresh).iter().any(|m| says(m, "first"))
        })
        .await?;
    println!("Started");

    // Its webhook goes: until the next key the server could still read what
    // is written, so nothing is written under this one.
    println!("Delete the webhook of Fresh");
    let id: u64 = kit::answer().await.parse().expect("a webhook's number");
    let record = json!({"op":"webhook.delete","webhookId":id});
    request(&maker, record).await.expect("an answer");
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
