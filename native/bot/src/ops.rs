//! What a request asks of the session, and how it turned out. Each has an
//! answer of its own (`invid_core::asked`).
use crate::hub::Hub;
use hyper::StatusCode;
use invid_core::{
    asked::{self, Answered, Asked, Denied, Why},
    command::SlashCommand,
    community::{Ban, Request, bans_in},
    moderation::Action,
    session::View,
    sidebar::Row,
    text::{self, AuthorKind, Content, Message, Post},
    voice::Command,
};
use std::{
    future::Future,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, Semaphore, SemaphorePermit, oneshot},
    time::timeout,
};

/// A request that wasn't done, for whoever sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    /// The server's own code for it, if it was the server's.
    pub reason: Option<String>,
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
            reason: None,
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

    /// Nothing was done, and it may be asked again in a moment.
    pub fn busy(why: &str) -> Self {
        Self {
            retry_after: Some(1),
            ..Self::new(StatusCode::TOO_MANY_REQUESTS, "slow_down", why)
        }
    }
}

impl From<Denied> for Refusal {
    fn from(denied: Denied) -> Self {
        let words = match denied.message.trim() {
            "" => "The server refused that.",
            words => words,
        };
        let (reason, wait) = match denied.why {
            Why::Unknown => return Self::unknown("No answer came. It may have been done."),
            Why::NotYet => {
                return Self {
                    retry_after: Some(1),
                    ..Self::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", words)
                };
            }
            Why::Invalid => {
                return Self::new(StatusCode::UNPROCESSABLE_ENTITY, "refused", words);
            }
            Why::Refused { code, retry_after } => {
                (code, retry_after.map(|ms| ms.div_ceil(1000).max(1)))
            }
        };
        let (status, code, retry_after) = match reason.as_str() {
            "slow_down" | "slow_mode" | "busy" => {
                let wait = wait.or(Some(1));
                (StatusCode::TOO_MANY_REQUESTS, "slow_down", wait)
            }
            "forbidden" | "timed_out" => (StatusCode::FORBIDDEN, "forbidden", wait),
            "not_found" => (StatusCode::NOT_FOUND, "not_found", None),
            _ => (StatusCode::UNPROCESSABLE_ENTITY, "refused", wait),
        };
        Self {
            reason: Some(reason).filter(|r| !r.is_empty()),
            retry_after,
            ..Self::new(status, code, words)
        }
    }
}

/// As the server counts a request that takes one answer.
const ANSWER: Duration = Duration::from_secs(25);
/// Reading a page of history, or back to a message.
const HISTORY: Duration = Duration::from_secs(60);
/// Sending waits for the channel's group, which the core gives 55 seconds.
const SEND: Duration = Duration::from_secs(90);
/// How long the next change of roles waits for the one before, which the
/// server may still make.
const LATE: Duration = Duration::from_secs(120);
pub const PAGE: usize = 100;

/// Takes a command for the session, unless too many wait.
type Ask = Box<dyn Fn(Command) -> bool + Send + Sync>;

pub struct Desk {
    pub hub: Arc<Hub>,
    session: OnceLock<Ask>,
    number: AtomicU64,
    /// Pages of history and messages on their way, which take memory.
    reading: Semaphore,
    sending: Semaphore,
    /// One change of somebody's roles at a time, as each starts from the last.
    roles: Arc<Mutex<()>>,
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
            session: OnceLock::new(),
            number: AtomicU64::new(1),
            reading: Semaphore::new(8),
            sending: Semaphore::new(32),
            roles: Default::default(),
        }
    }

    pub fn open(&self, session: impl Fn(Command) -> bool + Send + Sync + 'static) {
        let _ = self.session.set(Box::new(session));
    }

    /// The latest view, while connected, and which connection it is of.
    pub fn view(&self) -> Result<(u64, Arc<View>)> {
        let now = self.hub.now.borrow();
        match &now.view {
            Some(view) if now.connected => Ok((now.session, view.clone())),
            _ => Err(Refusal::away()),
        }
    }

    fn send(&self, command: Command) -> Result<()> {
        match self.session.get().ok_or_else(Refusal::away)?(command) {
            true => Ok(()),
            false => Err(Refusal::busy("Too many requests at once.")),
        }
    }

    /// Asks, and waits for the answer to this request.
    async fn ask<T>(
        &self,
        limit: Duration,
        what: impl FnOnce(asked::Answer<T>) -> Asked,
    ) -> Result<T> {
        self.view()?;
        let (command, answered) = asked::ask(what);
        self.send(command)?;
        answer(limit, answered).await
    }

    /// A channel's row, if it is one that can have messages. Threads have none.
    fn check(&self, channel: &str) -> Result<()> {
        check_id(channel)?;
        match row(&self.view()?.1, channel) {
            Some(Row::Category { .. }) => {
                Err(Refusal::invalid("That is a category, not a channel."))
            }
            _ => Ok(()),
        }
    }

    pub async fn post(&self, channel: String, body: String, reply: Option<u64>) -> Result<u64> {
        check_body(&body)?;
        self.check(&channel)?;
        let _turn = turn(&self.sending).await?;
        let post = Post {
            nonce: self.number.fetch_add(1, Ordering::Relaxed),
            channel,
            body,
            reply,
            paths: Vec::new(),
            voice: None,
            preview: None,
        };
        self.ask(SEND, |a| Asked::Post(post, a)).await
    }

    /// Deletes, pins or reacts. A message's number is enough for the server,
    /// which checks what the bot may do in its channel.
    pub async fn act(&self, id: u64, action: text::Action) -> Result<()> {
        self.ask(ANSWER, |a| Asked::Act(id, action, a)).await
    }

    pub async fn edit(&self, channel: &str, id: u64, body: String) -> Result<()> {
        check_body(&body)?;
        self.check(channel)?;
        let _turn = turn(&self.sending).await?;
        let channel = channel.into();
        self.ask(SEND, |answer| Asked::Edit {
            channel,
            id,
            body,
            answer,
        })
        .await
    }

    async fn page(&self, channel: &str, before: Option<u64>, limit: usize) -> Result<asked::Page> {
        let channel = channel.into();
        self.ask(HISTORY, |answer| Asked::History {
            channel,
            before,
            limit,
            answer,
        })
        .await
    }

    pub async fn message(&self, channel: &str, id: u64) -> Result<(Arc<View>, Message)> {
        self.check(channel)?;
        let _turn = turn(&self.reading).await?;
        let page = self.page(channel, Some(id.saturating_add(1)), 1).await?;
        let message = (page.messages.into_iter())
            .find(|m| m.id == id && m.content != Content::Deleted)
            .ok_or_else(|| Refusal::not_found("There is no such message in this channel."))?;
        Ok((self.view()?.1, message))
    }

    /// Up to `limit` messages before one, or the latest, oldest first. All of
    /// them, or why not.
    pub async fn history(
        &self,
        channel: &str,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Arc<View>, Vec<Message>)> {
        self.check(channel)?;
        let _turn = turn(&self.reading).await?;
        let read = async {
            // Newest first, until it is done.
            let (mut found, mut cursor) = (Vec::new(), before);
            loop {
                let page = self.page(channel, cursor, limit).await?;
                cursor = page.messages.first().map(|m| m.id);
                let kept = page.messages.into_iter().rev();
                found.extend(kept.filter(|m| m.content != Content::Deleted));
                if found.len() >= limit || !page.more || cursor.is_none() {
                    found.truncate(limit);
                    found.reverse();
                    return Ok::<_, Refusal>(found);
                }
            }
        };
        let found = within(HISTORY, read).await??;
        Ok((self.view()?.1, found))
    }

    async fn community(&self, request: Request) -> Result<serde_json::Value> {
        self.ask(ANSWER, |a| Asked::Community(request, a)).await
    }

    pub async fn set_commands(&self, commands: Vec<SlashCommand>) -> Result<()> {
        (self.community(Request::SetCommands(commands)).await).map(drop)
    }

    pub async fn bans(&self) -> Result<Vec<Ban>> {
        let reply = self.community(Request::ListBans).await?;
        Ok(bans_in(&reply))
    }

    pub async fn unban(&self, user: u64) -> Result<()> {
        self.community(Request::Unban(user)).await.map(drop)
    }

    pub async fn nickname(&self, user: u64, name: Option<String>) -> Result<()> {
        person(&self.view()?.1, user)?;
        (self.community(Request::Nickname(user, name)).await).map(drop)
    }

    /// The server takes someone's whole set of roles, so changes are made one
    /// at a time from the set as it is.
    pub async fn roles(&self, user: u64, change: Roles) -> Result<()> {
        let turn = timeout(ANSWER, self.roles.clone().lock_owned()).await;
        let turn = turn.map_err(|_| {
            Refusal::busy("An earlier change of roles isn't answered yet. Nothing was done.")
        })?;
        let (session, view) = self.view()?;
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
        let request = Request::MemberRoles(user, next.clone());
        let (command, answered) = asked::ask(|a| Asked::Community(request, a));
        self.send(command)?;
        // The next change starts from what the server tells everyone of this
        // one, so it waits for that, whoever has stopped waiting for this.
        let (tell, told) = oneshot::channel();
        let hub = self.hub.clone();
        tokio::spawn(async move {
            let _turn = turn;
            let result = answer(LATE, answered).await;
            if result.is_ok() {
                let mut next = next;
                next.retain(|r| r != "everyone");
                next.sort();
                next.dedup();
                let same = |v: &View| {
                    let mut now = held(v, user).unwrap_or_default();
                    now.sort();
                    now == next
                };
                hub.until(session, Duration::from_secs(5), same).await;
            }
            let _ = tell.send(result);
        });
        within(ANSWER, told)
            .await?
            .unwrap_or_else(|_| Err(Refusal::unknown(LOST)))
            .map(drop)
    }

    pub async fn moderate(&self, user: u64, action: Action) -> Result<()> {
        let (_, view) = self.view()?;
        // The one thing the server does to a bot is to lift a time-out.
        if action != Action::Timeout(0) {
            person(&view, user)?;
        }
        if !view.online(user) {
            return Err(Refusal::not_found(
                "They aren't connected, and the server does this only to someone who is.",
            ));
        }
        self.ask(ANSWER, |answer| Asked::Moderate {
            user,
            action,
            answer,
        })
        .await
    }

    pub fn typing(&self, channel: &str) -> Result<()> {
        self.check(channel)?;
        self.send(Command::Community(Request::Typing(channel.into())))
    }
}

const LOST: &str = "The connection was lost before an answer came. It may have been done.";

async fn within<T>(limit: Duration, work: impl Future<Output = T>) -> Result<T> {
    let late = |_| Refusal::unknown("No answer came in time. It may have been done.");
    timeout(limit, work).await.map_err(late)
}

async fn answer<T>(limit: Duration, answered: Answered<T>) -> Result<T> {
    match within(limit, answered).await? {
        Ok(result) => result.map_err(Refusal::from),
        Err(_) => Err(Refusal::unknown(LOST)),
    }
}

/// A place among those that do the same.
async fn turn(places: &Semaphore) -> Result<SemaphorePermit<'_>> {
    match timeout(ANSWER, places.acquire()).await {
        Ok(Ok(place)) => Ok(place),
        _ => Err(Refusal::busy(
            "Too many requests are waiting. Nothing was done.",
        )),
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
    use crate::shape::tests::{said_by, view};
    use std::sync::Mutex as Sync;

    /// A session that answers when it is told to.
    struct Bench {
        desk: Arc<Desk>,
        asked: Arc<Sync<Vec<Asked>>>,
    }

    impl Bench {
        fn new() -> Self {
            let desk = Arc::new(Desk::new(Arc::new(Hub::new(false))));
            let asked: Arc<Sync<Vec<Asked>>> = Default::default();
            let into = asked.clone();
            desk.open(move |command| {
                if let Command::Asked(asked) = command {
                    into.lock().unwrap().push(asked);
                }
                true
            });
            desk.hub.view(view(Vec::new(), None));
            Self { desk, asked }
        }

        /// The next request, once it is there.
        async fn next(&self) -> Asked {
            loop {
                let first = || {
                    let mut asked = self.asked.lock().unwrap();
                    (!asked.is_empty()).then(|| asked.remove(0))
                };
                if let Some(asked) = first() {
                    return asked;
                }
                tokio::task::yield_now().await;
            }
        }
        async fn page(&self) -> (Option<u64>, asked::Answer<asked::Page>) {
            match self.next().await {
                Asked::History { before, answer, .. } => (before, answer),
                _ => panic!("not history"),
            }
        }
    }

    fn refused(code: &str, retry_after: Option<u64>) -> Denied {
        Denied {
            why: Why::Refused {
                code: code.into(),
                retry_after,
            },
            message: "In words that say nothing.".into(),
        }
    }

    #[test]
    fn a_status_goes_by_the_code_and_not_the_words() {
        for (why, status, code, wait) in [
            (refused("slow_down", Some(3200)), 429, "slow_down", Some(4)),
            (
                refused("slow_mode", Some(12000)),
                429,
                "slow_down",
                Some(12),
            ),
            (refused("busy", None), 429, "slow_down", Some(1)),
            (refused("forbidden", None), 403, "forbidden", None),
            (
                refused("timed_out", Some(60000)),
                403,
                "forbidden",
                Some(60),
            ),
            (refused("not_found", None), 404, "not_found", None),
            (refused("limit", None), 422, "refused", None),
            (refused("", None), 422, "refused", None),
        ] {
            let Why::Refused { code: reason, .. } = why.why.clone() else {
                unreachable!()
            };
            let r = Refusal::from(why);
            assert_eq!(
                (r.status.as_u16(), r.code, r.retry_after),
                (status, code, wait)
            );
            assert_eq!(r.reason.unwrap_or_default(), reason);
        }
        for (why, status, code) in [
            (Why::Invalid, 422, "refused"),
            (Why::NotYet, 503, "not_ready"),
            (Why::Unknown, 504, "unknown"),
        ] {
            let message = "You don't have permission to do that.".into();
            let r = Refusal::from(Denied { why, message });
            assert_eq!((r.status.as_u16(), r.code), (status, code));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_ends_with_its_connection_or_its_time() {
        let none = Desk::new(Arc::new(Hub::new(false)));
        assert_eq!(none.typing("c").unwrap_err().code, "not_connected");
        let b = Bench::new();
        // The server is silent: nobody knows.
        let silent = b.desk.act(1, text::Action::Delete).await.unwrap_err();
        assert_eq!((silent.status.as_u16(), silent.code), (504, "unknown"));
        let post = b.desk.post("c".into(), "hi".into(), None).await;
        assert_eq!(post.unwrap_err().code, "unknown");
        b.asked.lock().unwrap().clear();
        let wait = b.desk.act(2, text::Action::Delete);
        let (lost, ()) = tokio::join!(wait, async { drop(b.next().await) });
        assert_eq!(lost.unwrap_err().message, LOST);
        b.desk.hub.lost_connection(1);
        assert_eq!(b.desk.view().err().unwrap().code, "not_connected");
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_answer_is_not_the_next_ones() {
        let b = Bench::new();
        // Whoever asked has gone before the answer came.
        let first = timeout(Duration::from_secs(1), b.desk.unban(5)).await;
        assert!(first.is_err());
        let Asked::Community(_, late) = b.next().await else {
            panic!()
        };
        let (second, ()) = tokio::join!(b.desk.unban(6), async {
            let Asked::Community(_, answer) = b.next().await else {
                panic!()
            };
            let _ = late.send(Ok(serde_json::json!({"ok":true})));
            tokio::time::sleep(Duration::from_secs(1)).await;
            let _ = answer.send(Err(refused("forbidden", None)));
        });
        assert_eq!(second.unwrap_err().code, "forbidden");

        // Two at once, answered in the other order.
        let (one, two, ()) = tokio::join!(b.desk.unban(7), b.desk.unban(8), async {
            let (Asked::Community(_, one), Asked::Community(_, two)) =
                (b.next().await, b.next().await)
            else {
                panic!()
            };
            let _ = two.send(Err(refused("not_found", None)));
            let _ = one.send(Ok(serde_json::json!({"ok":true})));
        });
        assert_eq!((one, two.unwrap_err().code), (Ok(()), "not_found"));
    }

    #[tokio::test(start_paused = true)]
    async fn history_is_whole_or_says_why_not() {
        let b = Bench::new();
        let page = |ids: &[u64], more| asked::Page {
            messages: ids.iter().map(|id| said_by(*id, *id != 8)).collect(),
            more,
        };
        // The eighth is deleted, so one more page is read.
        let (read, ()) = tokio::join!(b.desk.history("c", None, 2), async {
            let (before, answer) = b.page().await;
            assert_eq!(before, None);
            let _ = answer.send(Ok(page(&[8, 9], true)));
            let (before, answer) = b.page().await;
            assert_eq!(before, Some(8));
            let _ = answer.send(Ok(page(&[6, 7], true)));
        });
        let ids: Vec<_> = read.unwrap().1.iter().map(|m| m.id).collect();
        assert_eq!(ids, [7, 9]);

        // A page that fails part-way isn't the start of the channel.
        let (read, ()) = tokio::join!(b.desk.history("c", None, 2), async {
            let _ = b.page().await.1.send(Ok(page(&[8, 9], true)));
            let _ = b.page().await.1.send(Err(refused("busy", Some(1))));
        });
        assert_eq!(read.err().unwrap().code, "slow_down");

        // Nor is a message missing because it couldn't be looked for, and
        // what failed before says nothing of the next.
        for (reply, code) in [
            (Err(refused("slow_down", None)), "slow_down"),
            (Ok(page(&[3], true)), "not_found"),
        ] {
            let (found, ()) = tokio::join!(b.desk.message("c", 4), async {
                let (before, answer) = b.page().await;
                assert_eq!(before, Some(5));
                let _ = answer.send(reply);
            });
            assert_eq!(found.err().unwrap().code, code);
        }
    }
}
