//! Integration fixture for bots (features `bot` and `command`) against the
//! sibling server. The second client makes a bot, which signs in with its
//! token as a program on a bare machine does: its profile is sealed with a
//! key file. They talk through the live MLS group, the first client uses the
//! bot's command, and the token is taken away in each way there is. Built
//! with --no-default-features, the people have key files too.
mod kit;
use invid_core::{
    bot::{Bot as Listed, Made, NeedToken, Token},
    command::{Argument, ArgumentValue, CommandOption, Invocation, OptionKind, SlashCommand},
    community::Request,
    moderation::Action,
    session::{Error, Update, View},
    text::{AuthorKind, Content, Incoming, Message, Post, Sending, Write},
    voice::Command,
};
use kit::{Bot, Fixture, Peer, member, please};
use std::{path::Path, time::Duration};

async fn person(fixture: &Fixture, index: usize) -> Result<Peer, Error> {
    #[cfg(feature = "desktop")]
    return kit::connect(fixture, index).await;
    #[cfg(not(feature = "desktop"))]
    return kit::connect_headless(fixture, index, 0, tempfile::tempdir().expect("a folder")).await;
}

fn says(m: &Message, text: &str) -> bool {
    matches!(&m.content, Content::Text { body, verified: true, .. } if body == text)
}

fn shown<'a>(view: &'a View, text: &str) -> Option<&'a Message> {
    view.text.messages.iter().find(|m| says(m, text))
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

fn sent(view: &View, nonce: u64) -> Option<u64> {
    match view.text.sends.get(&nonce) {
        Some(Sending::Sent(id)) => Some(*id),
        Some(Sending::Failed(why)) => panic!("not sent: {}", why.message),
        _ => None,
    }
}

async fn say(peer: &mut Peer, post: Post) -> Result<u64, Error> {
    let nonce = post.nonce;
    peer.feed.voice(Command::Post(post));
    peer.until("the sent message", 60, |v| sent(v, nonce).is_some())
        .await?;
    Ok(sent(&peer.view, nonce).unwrap())
}

/// Says something to the bot as its next message, and gives what it was told.
async fn tell(peer: &mut Peer, bot: &mut Bot, post: Post) -> Result<Incoming, Error> {
    let (channel, body) = (post.channel.clone(), post.body.clone());
    let id = say(peer, post).await?;
    let told = bot.told().await;
    assert_eq!((told.id, told.author_id), (id, peer.me));
    assert_eq!((&told.channel, &told.body), (&channel, &body));
    // Opened in the MLS group, not only from the archive beside it.
    assert!(told.live, "it came from the archive alone");
    assert!(told.device_first_seen.is_some() && !told.device_is_new(DAY));
    Ok(told)
}

/// The bot says something, and the client sees it is by the bot.
async fn answer(bot: &mut Bot, peer: &mut Peer, post: Post) -> Result<Message, Error> {
    let (nonce, body) = (post.nonce, post.body.clone());
    bot.feed.voice(Command::Post(post));
    bot.until("the bot's message", |v| sent(v, nonce).is_some())
        .await?;
    peer.until("the bot's message", 60, |v| shown(v, &body).is_some())
        .await?;
    let m = shown(&peer.view, &body).unwrap().clone();
    assert_eq!((m.kind, m.author.as_str()), (AuthorKind::Bot, "Dice"));
    Ok(m)
}

/// Longer than this check takes.
const DAY: Duration = Duration::from_secs(86_400);

fn roll() -> SlashCommand {
    let option = |name: &str, kind, required| CommandOption {
        name: name.into(),
        description: "What to use".into(),
        kind,
        required,
    };
    SlashCommand {
        name: "roll".into(),
        description: "Rolls a die".into(),
        options: vec![
            option("sides", OptionKind::Integer, true),
            option("why", OptionKind::String, false),
            option("loud", OptionKind::Boolean, false),
            option("who", OptionKind::User, false),
            option("where", OptionKind::Channel, false),
            option("as", OptionKind::Role, false),
        ],
    }
}

fn asked(bot: u64, peer: &Peer, channel: &str, role: &str) -> Invocation {
    let arg = |name: &str, value| Argument {
        name: name.into(),
        value,
    };
    Invocation {
        bot,
        name: "roll".into(),
        args: vec![
            arg("sides", ArgumentValue::Integer(20)),
            arg("why", ArgumentValue::String("for luck".into())),
            arg("loud", ArgumentValue::Boolean(true)),
            arg("who", ArgumentValue::User(peer.me)),
            arg("where", ArgumentValue::Channel(channel.into())),
            arg("as", ArgumentValue::Role(role.into())),
        ],
    }
}

/// Makes a bot or gives one a new token, and waits for that token.
async fn token(peer: &mut Peer, number: u64, request: Request) -> Result<Made, Error> {
    assert!(peer.ask(request).await?.ok);
    let (of, made) = peer.view.community.made_bot.clone().expect("a token");
    assert_eq!(of, number);
    peer.feed
        .voice(Command::Community(Request::ForgetBotToken(number)));
    Ok(made)
}

fn renew(number: u64, id: u64) -> Request {
    Request::RegenerateBot {
        number,
        id,
        remove_devices: false,
    }
}

async fn listed(peer: &mut Peer, done: impl Fn(&[Listed]) -> bool) -> Result<Vec<Listed>, Error> {
    peer.feed.voice(Command::Community(Request::ListBots));
    peer.until("the bots", 20, |v| {
        v.community.bots.as_deref().is_some_and(&done)
    })
    .await?;
    Ok(peer.view.community.bots.clone().unwrap())
}

fn kept_nowhere(folder: &Path, token: &Token) {
    for entry in std::fs::read_dir(folder).expect("the bot's folder") {
        let path = entry.expect("a file").path();
        if path.is_dir() {
            kept_nowhere(&path, token);
            continue;
        }
        let bytes = std::fs::read(&path).expect("a file");
        let secret = token.secret().as_bytes();
        assert!(
            !bytes.windows(secret.len()).any(|w| w == secret),
            "{path:?}"
        );
    }
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let [news, talk] = &fixture.texts[..] else {
        return Err(Error::Invalid);
    };
    let mut admin = person(&fixture, 0).await?;
    let mut maker = person(&fixture, 1).await?;
    // People wrote here before there was a bot.
    open(&mut admin, news).await?;
    say(&mut admin, post(1, news, "before the bot")).await?;
    let request = Request::CreateBot {
        number: 1,
        name: "Dice".into(),
    };
    let made = token(&mut maker, 1, request).await?;
    let id = made.bot.id;
    assert_eq!(made.bot.token_by.id, maker.me);
    println!("Made");
    // This goes faster than people write.
    please("Let everyone write fast").await;

    let folder = tempfile::tempdir().expect("a folder");
    let wrong = Token::new(&"A".repeat(43)).unwrap();
    let refused = Bot::sign_in(&fixture, folder.path(), &wrong).await;
    assert_eq!(refused.err(), Some(Error::BadToken));
    let mut bot = Bot::sign_in(&fixture, folder.path(), &made.token).await?;
    assert!(bot.view.community.is_bot);
    bot.until("itself", |v| v.online(id)).await?;
    kept_nowhere(folder.path(), &made.token);
    admin
        .until("the bot", 20, |v| {
            member(v, id).is_some_and(|m| m.kind == AuthorKind::Bot)
        })
        .await?;
    assert_eq!(admin.member(admin.me).kind, AuthorKind::Person);
    let standing = &admin.view.board.standing;
    let allowed = standing.allowed(admin.member(id), None, 0);
    assert!(allowed.info && !allowed.kick && !allowed.ban && !allowed.timeout);
    // Not even asked of the server.
    admin.feed.voice(Command::Moderate {
        user: id,
        action: Action::Kick(String::new()),
    });
    let devices = listed(&mut maker, |l| l.iter().any(|b| !b.devices.is_empty())).await?;
    assert_eq!(devices[0].devices.len(), 1);
    println!("Signed in");

    // It opened no channel, and is told what is said in each.
    let mut known = None;
    for (n, channel) in [(2, news), (3, talk)] {
        let told = tell(&mut admin, &mut bot, post(n, channel, "hello bot")).await?;
        assert_eq!((told.kind, told.mentioned), (AuthorKind::Person, false));
        known = told.device_first_seen;
    }
    let mention = format!("<@{id}> are you there?");
    assert!(
        tell(&mut admin, &mut bot, post(4, news, &mention))
            .await?
            .mentioned
    );
    // What it says goes through the live group too: another bot tells.
    let request = Request::CreateBot {
        number: 9,
        name: "Ears".into(),
    };
    let ears = token(&mut maker, 9, request).await?;
    let its = tempfile::tempdir().expect("a folder");
    let mut listening = Bot::sign_in(&fixture, its.path(), &ears.token).await?;
    listening.until("both", |v| v.online(id)).await?;
    let said = "see [the rules](https://example.com/rules)";
    let m = answer(&mut bot, &mut admin, post(1, news, said)).await?;
    assert!(m.kind.markup().masked_links);
    let heard = listening.told().await;
    assert_eq!((heard.id, heard.author_id), (m.id, id));
    assert_eq!((heard.kind, heard.live), (AuthorKind::Bot, true));
    listening.quit().await?;
    // It isn't deleted: that makes new text keys, and a message sent just
    // then is refused.
    assert_eq!(bot.missed.counts().total(), 0);
    println!("Talked");

    bot.feed
        .voice(Command::Join(fixture.channels[0].clone(), None));
    bot.until("a refusal", |v| {
        v.voice.notice.as_deref() == Some("A bot can't join voice.")
    })
    .await?;
    assert!(bot.view.voice.channel.is_none() && !bot.view.voice.joining);
    println!("No voice");

    let set = Request::SetCommands(vec![roll()]);
    bot.feed.voice(Command::Community(set));
    for peer in [&mut admin, &mut maker] {
        peer.until("the commands", 20, |v| {
            let [of] = &v.community.commands[..] else {
                return false;
            };
            of.id == id && of.name == "Dice" && of.commands == [roll()]
        })
        .await?;
    }
    admin
        .until("the right to use them", 20, |v| v.text.can_command)
        .await?;
    // What doesn't fit is refused here.
    let mut odd = asked(id, &maker, talk, &fixture.role);
    odd.args.remove(0);
    admin
        .feed
        .voice(Command::Invoke(post(5, news, "ignored"), odd));
    admin
        .until("a refusal", 10, |v| {
            matches!(v.text.sends.get(&5), Some(Sending::Failed(_)))
        })
        .await?;
    let invocation = asked(id, &maker, talk, &fixture.role);
    let command = Command::Invoke(post(6, news, "ignored"), invocation.clone());
    admin.feed.voice(command);
    admin
        .until("the sent command", 60, |v| sent(v, 6).is_some())
        .await?;
    let told = bot.told().await;
    assert_eq!(told.command, Some(invocation.clone()));
    assert!(told.live);
    assert!(told.body.starts_with("/roll sides:20"), "{}", told.body);
    let ask = told.id;
    admin
        .until("the shown command", 30, |v| {
            (v.text.messages.iter()).any(|m| m.id == ask && m.command.is_some())
        })
        .await?;
    let reply = Post {
        reply: Some(ask),
        ..post(2, news, "you rolled 17")
    };
    let m = answer(&mut bot, &mut admin, reply).await?;
    assert_eq!(m.quote.map(|q| q.author_id), Some(admin.me));
    println!("Commanded");

    // The same words, written by hand.
    let told = tell(&mut admin, &mut bot, post(7, news, &told.body)).await?;
    assert_eq!(told.command, None);
    // An edit asks nothing again, and is only words from then on.
    admin.feed.voice(Command::WriteText(
        news.clone(),
        "/roll sides:2".into(),
        Write::Edit(ask),
    ));
    admin
        .until("the edit", 30, |v| {
            (v.text.messages.iter()).any(|m| m.id == ask && says(m, "/roll sides:2"))
        })
        .await?;
    let edited = (admin.view.text.messages.iter()).find(|m| m.id == ask);
    assert_eq!(edited.unwrap().command, None);
    // Whatever the bot is told next is this, so not the edit.
    tell(&mut admin, &mut bot, post(8, news, "next")).await?;
    let mut next = 20..;
    let mut ask_again = async || {
        let nonce = next.next().unwrap();
        let command = Command::Invoke(post(nonce, news, ""), invocation.clone());
        admin.feed.voice(command);
        // Refused, it would never come.
        (admin
            .until("the command", 30, |v| sent(v, nonce).is_some())
            .await)
            .expect("sent");
        let told = bot.told().await;
        assert_eq!(told.command, Some(invocation.clone()));
        told.id
    };
    let (kept, changed) = (ask_again().await, ask_again().await);
    println!("Look-alikes");

    please(&format!("Change the flags {} {changed}", told.id)).await;
    let (a, b, c) = tokio::join!(
        again(&mut admin.feed),
        again(&mut maker.feed),
        again(&mut bot.feed)
    );
    (admin.view, maker.view, bot.view) = (a?, b?, c?);
    open(&mut maker, news).await?;
    let command = |id: u64| {
        let m = (maker.view.text.messages.iter()).find(|m| m.id == id);
        m.expect("a message").command.clone()
    };
    assert_eq!(command(kept), Some(invocation.clone()));
    // The server kept its mark on the one that was edited.
    assert_eq!(command(ask), None);
    // Marked by the server alone, and as another command than was signed.
    assert_eq!((command(told.id), command(changed)), (None, None));
    // The bot is told nothing twice, and what is said now.
    tell(&mut admin, &mut bot, post(10, talk, "after the restart")).await?;
    admin
        .until("the commands again", 20, |v| {
            v.community.commands.len() == 1
        })
        .await?;
    println!("Came back");

    // Someone else gives it more than its maker has.
    let reach = Request::MemberAdmin(id, true);
    assert!(admin.ask(reach).await?.ok);
    let need = |v: &View| v.community.bots_need_token.clone();
    let NeedToken { bots, .. } = need(&admin.view).expect("a notice");
    assert_eq!((bots.len(), bots[0].id), (1, id));
    assert_eq!(bot.ended().await, Error::BotTokenOver);
    bot.quit().await?;
    let refused = Bot::sign_in(&fixture, folder.path(), &made.token).await;
    assert_eq!(refused.err(), Some(Error::BadToken));
    assert!(listed(&mut admin, |l| l[0].needs_token).await?[0].needs_token);
    println!("Shut out");

    // The next start of the program, on the device it had.
    let made = token(&mut admin, 2, renew(2, id)).await?;
    assert_eq!(need(&admin.view), None);
    let mut bot = Bot::sign_in(&fixture, folder.path(), &made.token).await?;
    let bots = listed(&mut admin, |l| l[0].devices.iter().any(|d| d.connected)).await?;
    assert_eq!((bots[0].devices.len(), bots[0].token_by.id), (1, admin.me));
    let told = tell(&mut admin, &mut bot, post(11, news, "welcome back")).await?;
    // It remembers since when it knows the Admin's device.
    assert_eq!(told.device_first_seen, known);
    let made = token(&mut admin, 3, renew(3, id)).await?;
    assert_eq!(bot.ended().await, Error::BotTokenOver);
    bot.quit().await?;
    println!("Renewed");

    let bot = Bot::sign_in(&fixture, folder.path(), &made.token).await?;
    // Asked while it isn't there, the server takes it all the same.
    bot.quit().await?;
    admin.until("the bot gone", 20, |v| !v.online(id)).await?;
    let command = Command::Invoke(post(12, news, ""), invocation);
    admin.feed.voice(command);
    admin
        .until("the sent command", 30, |v| sent(v, 12).is_some())
        .await?;
    let mut bot = Bot::sign_in(&fixture, folder.path(), &made.token).await?;
    // Its maker can't any more: an Admin is above them.
    assert!(!maker.ask(Request::DeleteBot(id)).await?.ok);
    assert!(admin.ask(Request::DeleteBot(id)).await?.ok);
    assert_eq!(bot.ended().await, Error::BotDeleted);
    admin
        .until("no commands", 20, |v| {
            v.community.commands.is_empty() && !v.online(id)
        })
        .await?;
    println!("Deleted");
    Ok(())
}

/// Waits until a lost connection is back.
async fn again(feed: &mut invid_core::session::Feed) -> Result<View, Error> {
    let wait = async {
        let mut lost = false;
        loop {
            match feed.next().await {
                Some(Update::Reconnecting(_)) => lost = true,
                Some(Update::Ready(view)) if lost => return Ok(view),
                Some(Update::Ended(error)) => return Err(error),
                None => return Err(Error::Transport),
                _ => {}
            }
        }
    };
    let wait = tokio::time::timeout(std::time::Duration::from_secs(40), wait);
    wait.await.map_err(|_| Error::Timeout)?
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run(kit::fixture())).expect("the probe");
    println!("Done");
}
