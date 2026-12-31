//! What a request asks of the session, and how it turned out. The core shows
//! outcomes in its view, so each waits there for its own.
use crate::hub::{Hub, Now};
use hyper::StatusCode;
use invid_core::{
    command::SlashCommand,
    community::{Kind, Request},
    moderation::{self, Action},
    session::{Remote, View},
    sidebar::Row,
    text::{self, AuthorKind, Content, Message, Post, Sending, Show, Write},
    voice::Command,
};
use std::{
    collections::HashMap,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, Semaphore},
    time::Instant,
};

/// A request that wasn't done, for whoever sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    /// Seconds to wait before trying again.
    pub retry_after: Option<u64>,
}

type Result<T> = std::result::Result<T, Refusal>;

impl Refusal {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    fn away() -> Self {
        let why = "The bot isn't connected to its server now.";
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "not_connected", why)
    }

    /// It was asked, and nobody knows whether it was done.
    fn unknown(why: &str) -> Self {
        Self::new(StatusCode::GATEWAY_TIMEOUT, "unknown", why)
    }

    /// A refusal the core or the server gave in words. Their codes don't come
    /// this far, so the status is read from what is always said the same way.
    fn said(words: &str) -> Self {
        let words = words.trim();
        let wait = (words
            .rsplit_once("in ")
            .or_else(|| words.rsplit_once("Wait ")))
        .and_then(|(_, rest)| rest.strip_suffix(" s.")?.parse().ok());
        let has = |parts: &[&str]| parts.iter().any(|p| words.contains(p));
        if wait.is_some() || has(&["Too many requests", "Wait a moment", "The server is busy"]) {
            return Self {
                retry_after: Some(wait.unwrap_or(1)),
                ..Self::new(StatusCode::TOO_MANY_REQUESTS, "slow_down", words)
            };
        }
        if has(&["permission", "You can't ", "You can only "]) {
            return Self::new(StatusCode::FORBIDDEN, "forbidden", words);
        }
        if has(&["no longer", "doesn't exist", "not found"]) {
            return Self::not_found(words);
        }
        let words = if words.is_empty() {
            "The server refused that."
        } else {
            words
        };
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "refused", words)
    }
}

/// As the server counts a request that takes one answer.
const ANSWER: Duration = Duration::from_secs(25);
/// Reading a page of history, or back to a message.
const HISTORY: Duration = Duration::from_secs(60);
/// Sending waits for the channel's group, which the core gives 55 seconds.
const SEND: Duration = Duration::from_secs(90);
/// How far back history is read, as the app does.
const REACH: usize = 5000;
pub const PAGE: usize = 100;

pub struct Desk {
    pub hub: Arc<Hub>,
    remote: OnceLock<Remote>,
    number: AtomicU64,
    /// One at a time: what needs a channel open, and the channel each thread
    /// was found in.
    reading: Mutex<HashMap<String, String>>,
    /// One at a time: what is answered in the view's one latest result.
    asking: Mutex<()>,
    /// The core keeps the outcome of the last 64 messages it sent.
    sending: Semaphore,
}

/// What to do about one role someone has.
pub enum Roles {
    Set(Vec<String>),
    Give(String),
    Take(String),
}

impl Desk {
    pub fn new(hub: Arc<Hub>) -> Self {
        Self {
            hub,
            remote: OnceLock::new(),
            number: AtomicU64::new(1),
            reading: Default::default(),
            asking: Default::default(),
            sending: Semaphore::new(32),
        }
    }

    pub fn open(&self, remote: Remote) {
        let _ = self.remote.set(remote);
    }

    /// The latest view, while connected, and which connection it is of.
    pub fn view(&self) -> Result<(u64, Arc<View>)> {
        let now = self.hub.now.borrow();
        match &now.view {
            Some(view) if now.connected => Ok((now.session, view.clone())),
            _ => Err(Refusal::away()),
        }
    }

    async fn send(&self, command: Command) -> Result<()> {
        let remote = self.remote.get().ok_or_else(Refusal::away)?;
        match remote.try_voice(command) {
            true => Ok(()),
            false => Err(Refusal {
                retry_after: Some(1),
                ..Refusal::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "slow_down",
                    "Too many requests at once.",
                )
            }),
        }
    }

    /// Waits for `found` in the view of one connection.
    async fn until<T>(
        &self,
        session: u64,
        limit: Duration,
        mut found: impl FnMut(&View) -> Option<T>,
    ) -> Result<T> {
        let mut now = self.hub.now.subscribe();
        let end = Instant::now() + limit;
        loop {
            {
                let now: &Now = &now.borrow_and_update();
                if now.session != session {
                    return Err(Refusal::unknown(
                        "The connection was lost before an answer came.",
                    ));
                }
                if let Some(out) = now.view.as_deref().and_then(&mut found) {
                    return Ok(out);
                }
            }
            if !matches!(
                tokio::time::timeout_at(end, now.changed()).await,
                Ok(Ok(()))
            ) {
                return Err(Refusal::unknown("No answer came in time."));
            }
        }
    }

    fn next(&self) -> u64 {
        self.number.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn post(&self, channel: String, body: String, reply: Option<u64>) -> Result<u64> {
        check_id(&channel)?;
        check_body(&body)?;
        let _turn = self.sending.acquire().await.map_err(|_| Refusal::away())?;
        let (session, view) = self.view()?;
        if matches!(row(&view, &channel), Some(Row::Category { .. })) {
            return Err(Refusal::invalid("That is a category, not a channel."));
        }
        let nonce = self.next();
        let at = channel.clone();
        let post = Post {
            nonce,
            channel,
            body,
            reply,
            paths: Vec::new(),
            voice: None,
            preview: None,
        };
        self.send(Command::Post(post)).await?;
        let id = self
            .until(session, SEND, |v| match v.text.sends.get(&nonce)? {
                Sending::Sent(id) => Some(Ok(*id)),
                Sending::Failed(why) => Some(Err(Refusal::said(why))),
                _ => None,
            })
            .await??;
        // The core says so a moment before an open channel has the message,
        // which couldn't be edited until then. It is sent all the same.
        let there = |v: &View| {
            let t = &v.text;
            (t.channel.as_deref() != Some(&*at) || t.messages.iter().any(|m| m.id == id))
                .then_some(())
        };
        let _ = self.until(session, Duration::from_secs(2), there).await;
        Ok(id)
    }

    /// Deletes, pins or reacts. A message's number is enough for the server,
    /// which checks what the bot may do in its channel.
    pub async fn act(&self, id: u64, action: text::Action) -> Result<()> {
        self.view()?;
        let (command, answer) = Command::act(id, action);
        self.send(command).await?;
        match tokio::time::timeout(ANSWER, answer).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(why))) => Err(Refusal::said(&why)),
            Ok(Err(_)) => Err(Refusal::unknown(
                "The connection was lost before an answer came.",
            )),
            Err(_) => Err(Refusal::unknown("No answer came in time.")),
        }
    }

    pub async fn edit(&self, channel: &str, id: u64, body: String) -> Result<()> {
        check_body(&body)?;
        let mut found = self.reading.lock().await;
        let (session, view) = self.show(&mut found, channel, id).await?;
        let message = find(&view, id)?;
        if !message.mine {
            return Err(Refusal::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                "You can only edit your own messages.",
            ));
        }
        self.until(session, SEND, |v| (!v.text.sending).then_some(()))
            .await?;
        let before = self.view()?.1.text.completed;
        self.send(Command::WriteText(channel.into(), body, Write::Edit(id)))
            .await?;
        self.until(session, SEND, |v| {
            let t = &v.text;
            if t.channel.as_deref() != Some(channel) || t.sending || t.completed == before {
                return None;
            }
            Some(match t.write_ok {
                true => Ok(()),
                false => Err(Refusal::said(t.notice.as_deref().unwrap_or_default())),
            })
        })
        .await?
    }

    pub async fn message(&self, channel: &str, id: u64) -> Result<(Arc<View>, Message)> {
        let mut found = self.reading.lock().await;
        let (_, view) = self.show(&mut found, channel, id).await?;
        let message = find(&view, id)?.clone();
        Ok((view, message))
    }

    /// Up to `limit` messages before one, or the latest, oldest first.
    pub async fn history(
        &self,
        channel: &str,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Arc<View>, Vec<Message>)> {
        let mut found = self.reading.lock().await;
        // A number past every message opens the channel at its end.
        let (session, mut view) = self
            .show(&mut found, channel, before.unwrap_or(u64::MAX))
            .await?;
        let wanted =
            |m: &&Message| before.is_none_or(|b| m.id < b) && m.content != Content::Deleted;
        loop {
            let t = &view.text;
            let enough = t.messages.iter().filter(wanted).count() >= limit;
            if enough || !t.has_before || t.messages.len() >= REACH {
                let mut page: Vec<_> = t
                    .messages
                    .iter()
                    .rev()
                    .filter(wanted)
                    .take(limit)
                    .cloned()
                    .collect();
                page.reverse();
                return Ok((view, page));
            }
            let first = t.messages.first().map(|m| m.id);
            self.send(Command::OlderText(channel.into())).await?;
            self.until(session, HISTORY, |v| {
                let t = &v.text;
                if t.channel.as_deref() != Some(channel) || t.loading {
                    return None;
                }
                if t.messages.first().map(|m| m.id) != first || !t.has_before {
                    return Some(Ok(()));
                }
                t.notice.as_deref().map(|why| Err(Refusal::said(why)))
            })
            .await??;
            view = self.view()?.1;
        }
    }

    /// Has the core open a channel or thread back to a message. The core
    /// opens a thread only with the channel it is in, which a message in it
    /// doesn't say: that is looked for the first time.
    async fn show(
        &self,
        found: &mut HashMap<String, String>,
        channel: &str,
        message: u64,
    ) -> Result<(u64, Arc<View>)> {
        check_id(channel)?;
        let (session, view) = self.view()?;
        let parents: Vec<Option<String>> = match row(&view, channel) {
            Some(Row::Category { .. }) => {
                return Err(Refusal::invalid("That is a category, not a channel."));
            }
            Some(_) => vec![None],
            None => match found.get(channel) {
                Some(parent) => vec![Some(parent.clone())],
                None => (view.channels.iter())
                    .filter_map(|row| match row {
                        Row::Text { id, .. } | Row::Voice { id, .. } => Some(Some(id.clone())),
                        Row::Category { .. } => None,
                    })
                    .collect(),
            },
        };
        for parent in parents {
            let view = self
                .open_at(session, channel, parent.clone(), message)
                .await?;
            if view.text.channel.as_deref() != Some(channel) {
                continue;
            }
            if let Some(why) = view
                .text
                .notice
                .as_deref()
                .filter(|_| view.text.messages.is_empty())
            {
                let refusal = Refusal::said(why);
                self.leave(session, &view, channel).await;
                return Err(refusal);
            }
            if let Some(parent) = parent {
                if found.len() >= 1000 {
                    found.clear();
                }
                found.insert(channel.into(), parent);
            }
            return Ok((session, view));
        }
        found.remove(channel);
        Err(Refusal::not_found(
            "There is no such channel, or the bot can't see it.",
        ))
    }

    async fn open_at(
        &self,
        session: u64,
        channel: &str,
        parent: Option<String>,
        message: u64,
    ) -> Result<Arc<View>> {
        let number = self.next();
        let show = Show {
            channel: channel.into(),
            parent,
            message,
            number,
        };
        self.send(Command::ShowText(show)).await?;
        self.until(session, HISTORY, |v| {
            (v.text.reached == number).then_some(())
        })
        .await?;
        Ok(self.view()?.1)
    }

    /// The core doesn't load an open channel again. One that couldn't be read
    /// is left for another, so that the next request tries anew.
    async fn leave(&self, session: u64, view: &View, channel: &str) {
        let other = view.channels.iter().find_map(|row| match row {
            Row::Text { id, .. } | Row::Voice { id, .. } if id != channel => Some(id.clone()),
            _ => None,
        });
        if let Some(other) = other {
            let _ = self.open_at(session, &other, None, u64::MAX).await;
        }
    }

    async fn ask(&self, kind: Kind, request: Request) -> Result<Arc<View>> {
        let _turn = self.asking.lock().await;
        self.ask_now(kind, request).await
    }

    /// With `asking` held.
    async fn ask_now(&self, kind: Kind, request: Request) -> Result<Arc<View>> {
        let (session, view) = self.view()?;
        let before = view.community.result.as_ref().map(|r| r.0);
        self.send(Command::Community(request)).await?;
        self.until(session, ANSWER, |v| {
            let (seq, outcome) = v.community.result.as_ref()?;
            if Some(*seq) == before || outcome.kind != kind {
                return None;
            }
            Some(match outcome.ok {
                true => Ok(Arc::new(v.clone())),
                false => Err(Refusal::said(&outcome.message)),
            })
        })
        .await?
    }

    pub async fn set_commands(&self, commands: Vec<SlashCommand>) -> Result<()> {
        self.ask(Kind::SetCommands, Request::SetCommands(commands))
            .await
            .map(drop)
    }

    pub async fn bans(&self) -> Result<Arc<View>> {
        self.ask(Kind::ListBans, Request::ListBans).await
    }

    pub async fn unban(&self, user: u64) -> Result<()> {
        self.ask(Kind::Unban, Request::Unban(user)).await.map(drop)
    }

    pub async fn nickname(&self, user: u64, name: Option<String>) -> Result<()> {
        person(&self.view()?.1, user)?;
        self.ask(Kind::Nickname, Request::Nickname(user, name))
            .await
            .map(drop)
    }

    /// The server takes someone's whole set of roles, so changes are made one
    /// at a time from the set as it is.
    pub async fn roles(&self, user: u64, change: Roles) -> Result<()> {
        let _turn = self.asking.lock().await;
        let (_, view) = self.view()?;
        let now =
            held(&view, user).ok_or_else(|| Refusal::not_found("There is no such member."))?;
        let next = match change {
            Roles::Set(roles) => roles,
            Roles::Give(role) | Roles::Take(role) if view.community.role(&role).is_none() => {
                return Err(Refusal::not_found("There is no such role."));
            }
            Roles::Give(role) => match now.contains(&role) {
                true => return Ok(()),
                false => now.into_iter().chain([role]).collect(),
            },
            Roles::Take(role) => match now.contains(&role) {
                true => now.into_iter().filter(|r| *r != role).collect(),
                false => return Ok(()),
            },
        };
        self.ask_now(Kind::MemberRoles, Request::MemberRoles(user, next.clone()))
            .await?;
        // The next change starts from what the server tells everyone of this
        // one.
        let (session, _) = self.view()?;
        let same = |v: &View| {
            let mut now = held(v, user)?;
            let mut next = next.clone();
            next.retain(|r| r != "everyone");
            now.sort();
            next.sort();
            next.dedup();
            (now == next).then_some(())
        };
        let _ = self.until(session, Duration::from_secs(5), same).await;
        Ok(())
    }

    pub async fn moderate(&self, user: u64, action: Action) -> Result<()> {
        let _turn = self.asking.lock().await;
        let (session, view) = self.view()?;
        // The one thing the server does to a bot is to lift a time-out.
        if action != Action::Timeout(0) {
            person(&view, user)?;
        }
        if !view.online(user) {
            return Err(Refusal::not_found(
                "They aren't connected, and the server does this only to someone who is.",
            ));
        }
        let before = view.board.result.as_ref().map(|r| r.0);
        self.send(Command::Moderate { user, action }).await?;
        self.until(session, ANSWER, |v| {
            let (seq, outcome) = v.board.result.as_ref()?;
            (Some(*seq) != before).then(|| match outcome {
                moderation::Outcome::Refused(why) => Err(Refusal::said(why)),
                _ => Ok(()),
            })
        })
        .await?
    }

    pub async fn typing(&self, channel: &str) -> Result<()> {
        let (_, view) = self.view()?;
        check_id(channel)?;
        if matches!(row(&view, channel), Some(Row::Category { .. })) {
            return Err(Refusal::invalid("That is a category, not a channel."));
        }
        self.send(Command::Community(Request::Typing(channel.into())))
            .await
    }
}

/// Someone's roles, Admin among them, but not everyone's.
fn held(view: &View, user: u64) -> Option<Vec<String>> {
    if let Some(m) = view.members.iter().find(|m| m.id == user) {
        return Some(crate::shape::roles_of(m));
    }
    let known = view.community.known.iter().flatten();
    known
        .into_iter()
        .find(|k| k.user_id == user)
        .map(|k| k.role_ids.clone())
}

/// The server refuses these for a bot, whoever asks.
fn person(view: &View, user: u64) -> Result<()> {
    match view.kind_of(user) {
        AuthorKind::Person => Ok(()),
        _ => Err(Refusal::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "is_a_bot",
            "That is a bot, not a person. Whoever manages the server can delete it.",
        )),
    }
}

fn row<'a>(view: &'a View, channel: &str) -> Option<&'a Row> {
    view.channels.iter().find(|row| match row {
        Row::Category { id, .. } | Row::Text { id, .. } | Row::Voice { id, .. } => id == channel,
    })
}

fn find(view: &View, id: u64) -> Result<&Message> {
    (view.text.messages.iter())
        .find(|m| m.id == id && m.content != Content::Deleted)
        .ok_or_else(|| Refusal::not_found("There is no such message in this channel."))
}

fn check_id(id: &str) -> Result<()> {
    match (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()) {
        true => Ok(()),
        false => Err(Refusal::invalid("That isn't a channel's id.")),
    }
}

fn check_body(body: &str) -> Result<()> {
    if body.trim().is_empty() {
        return Err(Refusal::invalid("A message needs content."));
    }
    match body.trim().chars().count() <= text::MAX_BODY {
        true => Ok(()),
        false => Err(Refusal::invalid("A message is at most 4000 characters.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_in_words_get_a_status() {
        for (words, status, wait) in [
            ("Too many requests, try again in 4 s.", 429, Some(4)),
            ("Slow mode is on. Try again in 12 s.", 429, Some(12)),
            ("Wait 3 s.", 429, Some(3)),
            (
                "Too many requests at once. Wait for some answers.",
                429,
                Some(1),
            ),
            ("You don't have permission to do that.", 403, None),
            ("You can't send messages in Lobby.", 403, None),
            ("They are no longer connected.", 404, None),
            ("Two commands have the same name.", 422, None),
            ("", 422, None),
        ] {
            let refusal = Refusal::said(words);
            assert_eq!(
                (refusal.status.as_u16(), refusal.retry_after),
                (status, wait),
                "{words}"
            );
            assert!(!refusal.message.is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_ends_with_its_connection() {
        let hub = Arc::new(Hub::new(false));
        let desk = Desk::new(hub.clone());
        assert_eq!(desk.view().err().unwrap().code, "not_connected");
        hub.view(crate::shape::tests::view(Vec::new(), None));
        let session = desk.view().unwrap().0;
        assert_eq!(desk.typing("c").await.unwrap_err().code, "not_connected");
        let never = desk.until(session, ANSWER, |_| None::<()>).await;
        assert_eq!(never.unwrap_err().code, "unknown");
        let wait = desk.until(session, ANSWER, |_| None::<()>);
        let (lost, ()) = tokio::join!(wait, async { hub.lost_connection(1) });
        assert_eq!(
            lost.unwrap_err().message,
            "The connection was lost before an answer came."
        );
        assert_eq!(desk.view().err().unwrap().code, "not_connected");
    }
}
