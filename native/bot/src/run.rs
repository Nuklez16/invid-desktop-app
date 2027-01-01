//! From the settings to the end: opens the state folder, trusts the server,
//! signs in and serves until it is told to stop or the bot can't go on.
use crate::{
    End, Exit,
    config::Settings,
    guard::Guard,
    http::{self, Api},
    hub::{Closing, Hub},
    key::ApiKey,
    ops::Desk,
    say, ws,
};
use invid_core::{
    discovery::{Discovery, Failure},
    migration::NativeProfile,
    session::{Error, Feed, Update},
    text::{Changed, Incoming, Missed},
    vault::KeyStore,
};
use serde_json::json;
use std::{
    io::ErrorKind,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tokio::sync::mpsc::Receiver;

/// How long the session and the clients get to end well.
const GOODBYE: Duration = Duration::from_secs(5);

pub fn run(settings: Settings) -> Result<(), End> {
    // Before anything in there is used, if it is there.
    let there = settings.state.exists();
    let token = settings.token_file.as_deref();
    crate::access::warn(
        &(token.into_iter())
            .chain(there.then_some(&*settings.state))
            .collect::<Vec<_>>(),
    );
    let profile = NativeProfile::open_with(&settings.state, KeyStore::File)
        .map_err(|e| unusable(&settings.state, &e))?;
    let profile = Arc::new(profile);
    let (key, at) = ApiKey::open(&settings.state).map_err(|e| {
        let at = settings.state.join(crate::key::FILE);
        End(
            Exit::State,
            format!("Can't use the API key in {}: {e}.", at.display()),
        )
    })?;
    match there {
        true => crate::access::warn(&[&at]),
        false => crate::access::warn(&[&settings.state, &at]),
    }
    let failed = |e: std::io::Error| End(Exit::Failed, format!("Can't start: {e}."));
    let discovery = Arc::new(profile.discovery().map_err(failed)?);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(failed)?;
    say!(
        "version {}, the API key is in {}",
        env!("CARGO_PKG_VERSION"),
        at.display()
    );
    let ended = runtime.block_on(serve(&settings, &profile, &discovery, key));
    runtime.shutdown_timeout(Duration::from_secs(1));
    // It has a runtime of its own, which can't end within another.
    drop(discovery);
    ended
}

fn unusable(folder: &Path, e: &std::io::Error) -> End {
    let folder = folder.display();
    let why = match e.kind() {
        ErrorKind::WouldBlock => {
            format!("Another invid-bot uses {folder}. Each bot needs a folder of its own.")
        }
        ErrorKind::NotFound => format!(
            "{folder} has a profile but not its key. If the key is lost, start with an empty \
             folder and remove the bot's old device in Server settings, Integrations, Bots."
        ),
        ErrorKind::PermissionDenied => format!(
            "{folder} can't be used: it is Invid Desktop's, belongs to another user, or it or its \
             key can be opened by others."
        ),
        ErrorKind::InvalidData => {
            format!("The keys in {folder} are damaged, or another user or computer made them.")
        }
        _ => format!("Can't use {folder}: {e}."),
    };
    End(Exit::State, why)
}

async fn serve(
    settings: &Settings,
    profile: &NativeProfile,
    discovery: &Discovery,
    key: ApiKey,
) -> Result<(), End> {
    let stop = stopped();
    tokio::pin!(stop);
    let cant = |e| {
        End(
            Exit::Listen,
            format!("Can't listen on {}: {e}.", settings.listen),
        )
    };
    let listener = tokio::net::TcpListener::bind(settings.listen)
        .await
        .map_err(cant)?;
    say!("listening on {}", listener.local_addr().map_err(cant)?);
    let hub = Arc::new(Hub::new(settings.verbose));
    let guard = Guard {
        key,
        remote: !settings.listen.ip().is_loopback(),
        name: settings.host.clone(),
    };
    let api = Arc::new(Api::new(Desk::new(hub.clone()), guard));
    let server = tokio::spawn(http::serve(listener, api.clone()));

    let mut feed = None;
    let work = async {
        trust(settings, profile, discovery).await?;
        let session = discovery.open_bot_session(settings.server.clone(), settings.token.clone());
        let remote = session.feed.remote();
        api.desk.open(move |command| remote.try_voice(command));
        let told = (session.messages, session.changes, session.missed);
        Err(follow(&hub, feed.insert(session.feed), told).await)
    };
    let ended = tokio::select! {
        biased;
        _ = &mut stop => Ok(()),
        ended = work => ended,
    };
    let stopping = Closing {
        code: ws::STOPPING,
        reason: "invid-bot is stopping",
    };
    let over = |reason| Closing {
        code: ws::OVER,
        reason,
    };
    match &ended {
        Ok(()) => {
            say!("stopping");
            hub.end(None, stopping);
        }
        Err(End(Exit::Token, _)) => hub.end(
            Some(("BOT_TOKEN_REPLACED", json!({}))),
            over("The bot's token doesn't work any more"),
        ),
        Err(End(Exit::Deleted, _)) => {
            hub.end(
                Some(("BOT_DELETED", json!({}))),
                over("The bot was deleted"),
            );
        }
        Err(_) => hub.end(None, over("The bot can't go on; see the log of invid-bot")),
    }
    // No new clients; those there are told why.
    server.abort();
    let goodbye = async {
        if let Some(feed) = feed.take() {
            let _ = feed.disconnect().await;
        }
        while hub.clients.load(Ordering::Relaxed) > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        _ = tokio::time::timeout(GOODBYE, goodbye) => {}
        // Asked again: at once.
        _ = stopped() => {}
    }
    ended
}

type Told = (Receiver<Incoming>, Receiver<Changed>, Missed);

/// Follows the session until it ends for good.
async fn follow(hub: &Hub, feed: &mut Feed, told: Told) -> End {
    let (mut messages, mut changes, missed) = told;
    let mut look = tokio::time::interval(Duration::from_secs(5));
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // What comes before the view of its connection waits for it: only
        // that says who the bot is, and nothing can be answered sooner.
        let on = hub.now.borrow().connected;
        tokio::select! {
            // A message before what changed it.
            biased;
            Some(message) = messages.recv(), if on => hub.message(&message),
            Some(change) = changes.recv(), if on => hub.changed(&change),
            // What was missed may come with nothing else.
            _ = look.tick() => {}
            update = feed.next() => match update {
                Some(Update::Ready(view)) => hub.view(view),
                Some(Update::Synchronising) => {}
                Some(Update::Reconnecting(attempt)) => hub.lost_connection(attempt),
                Some(Update::Ended(error)) => return why(&error),
                None => return End(Exit::Failed, "The session ended without a reason.".into()),
            },
        }
        hub.count_missed(missed.counts());
    }
}

/// Why the session ended, in words for whoever runs the bot.
fn why(error: &Error) -> End {
    let end = |code, why: &str| End(code, why.to_owned());
    match error {
        Error::BadToken => end(
            Exit::Token,
            "The server doesn't know this token: the bot got a new one, or was deleted.",
        ),
        Error::BotTokenOver => end(
            Exit::Token,
            "The token stopped working: the bot got a new one, or a change to roles ended it. \
             Get a new one in Server settings, Integrations, Bots.",
        ),
        Error::BotDeleted => end(Exit::Deleted, "The bot was deleted on the server."),
        Error::TooManyDevices(_) => end(
            Exit::Devices,
            "The bot has two devices already. Remove one in Server settings, Integrations, \
             Bots, or use the state folder of one of them.",
        ),
        Error::Discovery(failure) => distrusted(failure),
        Error::Identity => end(
            Exit::Untrusted,
            "The server isn't the one that was trusted: it has another identity.",
        ),
        Error::Replaced => end(
            Exit::Refused,
            "The same device connected from somewhere else. Don't copy a state folder.",
        ),
        Error::Banned(_) | Error::Kicked(_) => end(Exit::Refused, "The server sent the bot away."),
        Error::Credential => end(
            Exit::State,
            "The bot's keys in the state folder can't be used.",
        ),
        other => End(
            Exit::Refused,
            format!("The server can't be used: {other:?}."),
        ),
    }
}

fn hex(fingerprint: &[u8; 32]) -> String {
    let pairs: Vec<_> = fingerprint.iter().map(|b| format!("{b:02X}")).collect();
    pairs.join(":")
}

fn distrusted(failure: &Failure) -> End {
    match failure {
        Failure::Untrusted(shown) => End(
            Exit::Untrusted,
            format!(
                "The server's certificate isn't from a public authority, and nobody has trusted it \
                 here yet. Compare this fingerprint with the one the server's owner sees, then add \
                 --fingerprint {}",
                hex(shown)
            ),
        ),
        Failure::Changed(shown) => End(
            Exit::Untrusted,
            format!(
                "The server's certificate isn't the one that was trusted. If its owner changed it, \
                 compare this fingerprint with theirs, then set --fingerprint {}",
                hex(shown)
            ),
        ),
        Failure::Identity(_) => End(
            Exit::Untrusted,
            "The server isn't the one that was trusted: it has another identity. If its owner \
             set it up anew, start with an empty state folder."
                .into(),
        ),
        Failure::Storage => End(Exit::State, "The state folder can't be written.".into()),
        Failure::Protocol => End(
            Exit::Refused,
            "The server speaks another version of the protocol. Update it or invid-bot.".into(),
        ),
        other => End(
            Exit::Refused,
            format!("The server gave no usable answer: {other:?}."),
        ),
    }
}

/// Is there once the server had a certificate from a public authority.
const PUBLIC: &str = "public-certificate";

/// Has the server saved, and its certificate trusted if the settings say so.
/// One that isn't public is trusted by its fingerprint or, when asked for, as
/// it is first seen. One that changed never is, except by a new fingerprint.
async fn trust(
    settings: &Settings,
    profile: &NativeProfile,
    discovery: &Discovery,
) -> Result<(), End> {
    let mut saved = discovery.bookmarks();
    if saved.is_empty() {
        (profile.add_server(&settings.typed, &settings.server))
            .map_err(|e| End(Exit::State, format!("The server can't be saved: {e:?}.")))?;
        saved = discovery.bookmarks();
    }
    let Some(server) = saved.iter().find(|s| s.address == settings.server) else {
        return Err(End(
            Exit::State,
            format!(
                "This state folder is for {}, not {}. Use another folder for another server.",
                saved[0].address, settings.server
            ),
        ));
    };
    let kept = server.pin.clone();
    if let Some(wanted) = settings.fingerprint {
        if kept.as_deref() == Some(&hex(&wanted)) {
            return Ok(());
        }
        match patiently(|| discovery.trust(&settings.server, wanted)).await {
            Ok(_) => {}
            Err(Refused::Other(Failure::Changed(shown))) => {
                return Err(End(
                    Exit::Untrusted,
                    format!(
                        "The server's certificate isn't the one given with --fingerprint. It \
                         shows {}. Compare that with the one the server's owner sees.",
                        hex(&shown)
                    ),
                ));
            }
            Err(refused) => return Err(refused.into()),
        }
        say!("trusted the certificate with the fingerprint given");
        return Ok(());
    }
    // A public certificate leaves no fingerprint behind, so that it was seen
    // is noted: a private one after it isn't the first use.
    let public = settings.state.join(PUBLIC);
    let first = kept.is_none() && !public.exists();
    let shown = match patiently(|| discovery.check(0)).await {
        Ok(_) => {
            return match first {
                true => std::fs::write(&public, "").map_err(|e| {
                    End(
                        Exit::State,
                        format!("Can't write {}: {e}.", public.display()),
                    )
                }),
                false => Ok(()),
            };
        }
        Err(Refused::Untrusted(shown)) if settings.trust_first_use && first => shown,
        Err(refused) => return Err(refused.into()),
    };
    patiently(|| discovery.trust(&settings.server, shown)).await?;
    say!(
        "trusted the server's certificate on first use: {}",
        hex(&shown)
    );
    Ok(())
}

/// A failure that waiting doesn't mend.
enum Refused {
    Untrusted([u8; 32]),
    Other(Failure),
}
impl From<Refused> for End {
    fn from(refused: Refused) -> Self {
        distrusted(&match refused {
            Refused::Untrusted(shown) => Failure::Untrusted(shown),
            Refused::Other(failure) => failure,
        })
    }
}

/// Asks again, ever less often, for as long as the server isn't there.
async fn patiently<T, F>(ask: impl Fn() -> F) -> Result<T, Refused>
where
    F: Future<Output = Result<T, Failure>>,
{
    let mut waits = [2, 5, 10].into_iter();
    let mut first = true;
    loop {
        match ask().await {
            Ok(done) => return Ok(done),
            Err(Failure::Untrusted(shown)) => return Err(Refused::Untrusted(shown)),
            Err(Failure::Transport | Failure::Timeout | Failure::Busy) => {}
            Err(other) => return Err(Refused::Other(other)),
        }
        if std::mem::take(&mut first) {
            say!("the server can't be reached; trying again");
        }
        let wait = waits.next().unwrap_or(30);
        tokio::time::sleep(Duration::from_secs(wait)).await;
    }
}

/// Ctrl-C, or what the system asks a program to stop with.
#[cfg(unix)]
async fn stopped() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut int), Ok(mut term)) = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = int.recv() => {}
        _ = term.recv() => {}
    }
}
#[cfg(windows)]
async fn stopped() {
    use tokio::signal::windows;
    let (Ok(mut c), Ok(mut brk), Ok(mut close), Ok(mut off)) = (
        windows::ctrl_c(),
        windows::ctrl_break(),
        windows::ctrl_close(),
        windows::ctrl_shutdown(),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = c.recv() => {}
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = off.recv() => {}
    }
}
