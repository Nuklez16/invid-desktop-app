//! The people in the end-to-end check of `invid-bot`
//! (native/bot/tests/helper.mjs): an Admin, who makes a bot and talks to it,
//! and a member it moderates. The script runs the helper itself. Built with
//! --no-default-features, they have key files too.
mod kit;
use invid_core::{
    bot::Made,
    command::{Argument, ArgumentValue, Invocation},
    community::Request,
    session::{Error, Update, View},
    text::{Action, AuthorKind, Content, Message, Post, Sending, Threads, Write},
    voice::Command,
};
use kit::{Fixture, Peer, answer, member};

async fn person(fixture: &Fixture, index: usize) -> Result<Peer, Error> {
    #[cfg(feature = "desktop")]
    return kit::connect(fixture, index).await;
    #[cfg(not(feature = "desktop"))]
    return kit::connect_headless(fixture, index, 0, tempfile::tempdir().expect("a folder")).await;
}

/// Has the script do something, and gives what it says of it.
async fn have(what: &str) -> String {
    println!("{what}");
    answer().await
}

fn shown<'a>(view: &'a View, text: &str) -> Option<&'a Message> {
    let says = |m: &&Message| matches!(&m.content, Content::Text { body, verified: true, .. } if body == text);
    view.text.messages.iter().find(says)
}

async fn open(peer: &mut Peer, channel: &str) -> Result<(), Error> {
    peer.feed.voice(Command::OpenText(channel.into()));
    peer.until("an open channel", 20, |v| {
        v.text.channel.as_deref() == Some(channel) && !v.text.loading
    })
    .await
}

fn post(nonce: u64, channel: &str, body: &str) -> Post {
    Post {
        nonce,
        channel: channel.into(),
        body: body.into(),
        reply: None,
        paths: Vec::new(),
        voice: None,
        preview: None,
    }
}

async fn send(peer: &mut Peer, nonce: u64, command: Command) -> Result<u64, Error> {
    peer.feed.voice(command);
    let sent = |v: &View| match v.text.sends.get(&nonce) {
        Some(Sending::Sent(id)) => Some(*id),
        Some(Sending::Failed(why)) => panic!("not sent: {}", why.message),
        _ => None,
    };
    peer.until("the sent message", 60, |v| sent(v).is_some())
        .await?;
    Ok(sent(&peer.view).unwrap())
}

async fn say(peer: &mut Peer, nonce: u64, channel: &str, body: &str) -> Result<u64, Error> {
    send(peer, nonce, Command::Post(post(nonce, channel, body))).await
}

/// Edits a message of the open channel.
async fn reword(peer: &mut Peer, channel: &str, id: u64, body: &str) -> Result<(), Error> {
    let there = |v: &View| v.text.messages.iter().any(|m| m.id == id);
    peer.until("the message", 20, there).await?;
    let before = peer.view.text.completed;
    let edit = Command::WriteText(channel.into(), body.into(), Write::Edit(id));
    peer.feed.voice(edit);
    peer.until("the edit", 60, |v| {
        v.text.completed != before && !v.text.sending
    })
    .await?;
    let t = &peer.view.text;
    assert!(t.write_ok, "not edited: {:?}", t.notice);
    Ok(())
}

async fn token(peer: &mut Peer, number: u64, request: Request) -> Result<Made, Error> {
    assert!(peer.ask(request).await?.ok);
    let (of, made) = peer.view.community.made_bot.clone().expect("a token");
    assert_eq!(of, number);
    let forget = Request::ForgetBotToken(number);
    peer.feed.voice(Command::Community(forget));
    Ok(made)
}

/// The bot's message with these words, as the person sees it.
async fn told(peer: &mut Peer, text: &str) -> Result<Message, Error> {
    peer.until("the bot's message", 60, |v| shown(v, text).is_some())
        .await?;
    let m = shown(&peer.view, text).unwrap().clone();
    assert_eq!((m.kind, m.author.as_str()), (AuthorKind::Bot, "Dice"));
    Ok(m)
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let [news, talk] = &fixture.texts[..] else {
        return Err(Error::Invalid);
    };
    let mut admin = person(&fixture, 0).await?;
    let mut sam = person(&fixture, 1).await?;
    open(&mut admin, news).await?;
    let request = Request::CreateBot {
        number: 1,
        name: "Dice".into(),
    };
    let made = token(&mut admin, 1, request).await?;
    let bot = made.bot.id;
    let ask = |name: &str, args| Invocation {
        bot,
        name: name.into(),
        args,
    };
    have(&format!("Start {}", made.token.secret())).await;
    let commands = |v: &View| v.community.commands.iter().any(|b| b.id == bot);
    admin.until("the bot's commands", 20, commands).await?;

    let ping = Command::Invoke(post(1, news, ""), ask("ping", vec![]));
    let asked = send(&mut admin, 1, ping).await?;
    let said = have(&format!("Answer {asked} {news}")).await;
    let m = told(&mut admin, &said).await?;
    assert_eq!(m.reply_to, Some(asked));

    // The words of a command, and the words of its answer.
    let typed = say(&mut admin, 2, news, "/ping").await?;
    have(&format!("Look-alike {typed}")).await;
    // Other words for the command are words, and ask for nothing.
    reword(&mut admin, news, asked, "/ping again").await?;
    have(&format!("Reworded {asked}")).await;

    let own = say(&mut admin, 3, news, "react to this").await?;
    let changed = have(&format!("Change {own} {news}")).await;
    let m = told(&mut admin, &changed).await?;
    assert!(m.edited);
    let reacted = |v: &View| {
        let m = v.text.messages.iter().find(|m| m.id == own);
        m.is_some_and(|m| m.reactions.iter().any(|r| r.0 == "👍" && r.1 == 1))
    };
    admin.until("the bot's reaction", 20, reacted).await?;
    // It reads of a change in a channel it hasn't open.
    open(&mut admin, talk).await?;
    let first = say(&mut admin, 4, talk, "before").await?;
    // "Sent" may be told just before the message is there to be edited.
    let there = |v: &View| shown(v, "before").is_some();
    admin.until("the message", 20, there).await?;
    reword(&mut admin, talk, first, "after").await?;
    have(&format!("Edited {first} {talk}")).await;
    let delete = Command::ActText(talk.clone(), first, Action::Delete);
    admin.feed.voice(delete);
    have(&format!("Deleted {first} {talk}")).await;

    // In a thread, which the bot is told of by nothing but a message there.
    let create = Threads::Create("Side topic".into(), None);
    admin.feed.voice(Command::Threads(talk.clone(), create));
    let has = |v: &View| v.text.threads.as_ref().is_some_and(|t| !t.is_empty());
    admin.until("the thread", 20, has).await?;
    let thread = admin.view.text.threads.as_ref().unwrap()[0].id.clone();
    open(&mut admin, &thread).await?;
    let inside = say(&mut admin, 5, &thread, "in the thread").await?;
    let changed = have(&format!("Thread {inside} {thread}")).await;
    told(&mut admin, &changed).await?;
    open(&mut admin, news).await?;

    // Without a role it may moderate nobody; as an Admin, it does.
    have(&format!("Powerless {}", sam.me)).await;
    assert!(admin.ask(Request::MemberAdmin(bot, true)).await?.ok);
    let is_admin = |v: &View| member(v, bot).is_some_and(|m| m.admin);
    admin.until("the bot's role", 20, is_admin).await?;
    have(&format!("Moderate {} {}", sam.me, fixture.role)).await;
    let kicked = async {
        loop {
            match sam.feed.next().await {
                Some(Update::Ended(error)) => return error,
                None => panic!("no reason"),
                _ => {}
            }
        }
    };
    let limit = std::time::Duration::from_secs(20);
    let kicked = tokio::time::timeout(limit, kicked).await.expect("an end");
    assert_eq!(kicked, Error::Kicked("rude".into()));

    have("Restart the server").await;
    let wait = async {
        while admin.view.online(bot).then(|| admin.view.members.len()) != Some(2)
            || say(&mut admin, 6, news, "back again").await.is_err()
        {
            match admin.feed.next().await {
                Some(Update::Ready(view)) => admin.view = view,
                Some(Update::Ended(error)) => return Err(error),
                _ => {}
            }
        }
        Ok(())
    };
    let limit = std::time::Duration::from_secs(60);
    tokio::time::timeout(limit, wait)
        .await
        .expect("both back")?;
    have("Back").await;

    for (n, example) in [(10, "node"), (20, "python")] {
        have(&format!("Run {example}")).await;
        open(&mut admin, news).await?;
        let sides = Argument {
            name: "sides".into(),
            value: ArgumentValue::Integer(6),
        };
        for (n, command, words) in [
            (n, ask("ping", vec![]), "Pong!"),
            (n + 1, ask("roll", vec![sides]), "You rolled **"),
        ] {
            let asked = send(&mut admin, n, Command::Invoke(post(n, news, ""), command)).await?;
            admin
                .until("the example's answer", 60, |v| {
                    v.text.messages.iter().any(|m| {
                        m.reply_to == Some(asked)
                            && m.author_id == bot
                            && matches!(&m.content, Content::Text { body, verified: true, .. }
                                if body.starts_with(words))
                    })
                })
                .await?;
        }
        have(&format!("End {example}")).await;
    }

    let renew = Request::RegenerateBot {
        number: 2,
        id: bot,
        remove_devices: false,
    };
    let made = token(&mut admin, 2, renew).await?;
    have("Replaced").await;
    have(&format!("Again {}", made.token.secret())).await;
    assert!(admin.ask(Request::DeleteBot(bot)).await?.ok);
    have("Gone").await;
    Ok(())
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run(kit::fixture())).expect("the probe");
    println!("Done");
}
