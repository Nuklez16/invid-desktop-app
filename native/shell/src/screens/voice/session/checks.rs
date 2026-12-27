//! How many people are on the bookmarks' servers that aren't connected.
//!
//! A check tells a server's host this computer's address, so few are made:
//! only while All servers is on screen in a window with the focus, a few at
//! a time, and once for a server when it is shown. Answers are kept by
//! address until the app closes and never written down. A check trusts no
//! certificate and touches no Connection.
use super::{Status, VoiceSession};
use gpui::{Context, Task};
use invid_core::discovery::Failure;
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    time::Duration,
};

/// How often the servers are asked while All servers is on screen.
const EVERY: Duration = Duration::from_secs(60);
/// How many are asked at once at most.
const AT_ONCE: usize = 4;

/// What a server said, or why it couldn't be asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Online { online: u32, of: u32 },
    Failed(Failure),
}

impl Answer {
    /// It couldn't be reached: asking again may help.
    pub fn unreachable(&self) -> bool {
        matches!(self, Self::Failed(Failure::Transport | Failure::Timeout))
    }
}

pub(super) type Asking = Pin<Box<dyn Future<Output = Result<Status, Failure>>>>;

#[derive(Default)]
struct Check {
    /// The last answer, kept while the next check runs.
    answer: Option<Answer>,
    /// The check under way. Dropping it cancels the request.
    task: Option<Task<()>>,
    number: u64,
    /// It goes on when All servers closes: it is for the server on screen.
    stays: bool,
}

#[derive(Default)]
pub(super) struct Checks {
    /// Asks them all again and again, while All servers is on screen.
    round: Option<Task<()>>,
    waiting: VecDeque<String>,
    known: HashMap<String, Check>,
    next: u64,
}

impl Checks {
    /// Forgets the servers that aren't bookmarks any more.
    pub(super) fn retain(&mut self, known: impl Fn(&String) -> bool) {
        self.known.retain(|address, _| known(address));
        self.waiting.retain(known);
    }

    /// Stops asking a server, keeping what it said last.
    pub(super) fn stop(&mut self, address: &str) {
        self.waiting.retain(|a| a != address);
        if let Some(check) = self.known.get_mut(address) {
            check.task = None;
        }
    }

    fn running(&self) -> usize {
        self.known.values().filter(|c| c.task.is_some()).count()
    }
}

impl VoiceSession {
    /// What the last check of a server found; None before the first answer.
    pub fn checked(&self, address: &str) -> Option<&Answer> {
        self.checks.known.get(address)?.answer.as_ref()
    }

    /// Whether a server is being asked, or waits its turn.
    pub fn being_checked(&self, address: &str) -> bool {
        self.checks.waiting.iter().any(|a| a == address)
            || (self.checks.known.get(address)).is_some_and(|c| c.task.is_some())
    }

    /// All servers came on screen in the window that has the focus, or no
    /// longer is.
    pub fn check_all(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.checks.round.is_some() {
            return;
        }
        if !on {
            self.checks.round = None;
            self.checks.waiting.clear();
            for check in self.checks.known.values_mut().filter(|c| !c.stays) {
                check.task = None;
            }
            return;
        }
        self.checks.round = Some(cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().clone();
            loop {
                if this.update(cx, |s, cx| s.check_round(cx)).is_err() {
                    return;
                }
                timer.timer(EVERY).await;
            }
        }));
    }

    fn check_round(&mut self, cx: &mut Context<Self>) {
        for i in self.tree().order() {
            let Some(address) = self.saved.get(i).map(|s| s.address.clone()) else {
                continue;
            };
            if self.checkable(&address) && !self.being_checked(&address) {
                self.checks.waiting.push_back(address);
            }
        }
        self.ask_waiting(cx);
        cx.notify();
    }

    /// Asks one server now, because it came on screen or the person said
    /// "Try again" (`again`, which shows that it is being asked).
    pub fn check_one(&mut self, address: &str, again: bool, cx: &mut Context<Self>) {
        if !self.checkable(address) {
            return;
        }
        for check in self.checks.known.values_mut() {
            check.stays = false;
        }
        let check = self.checks.known.entry(address.to_owned()).or_default();
        check.stays = true;
        if again {
            check.answer = None;
        }
        if !self.being_checked(address) {
            self.checks.waiting.push_front(address.to_owned());
        }
        self.ask_waiting(cx);
        cx.notify();
    }

    /// Only a bookmark without a Connection is asked.
    fn checkable(&self, address: &str) -> bool {
        self.saved.iter().any(|s| s.address == address) && self.connection(address).is_none()
    }

    fn ask_waiting(&mut self, cx: &mut Context<Self>) {
        while self.checks.running() < AT_ONCE {
            let Some(address) = self.checks.waiting.pop_front() else {
                return;
            };
            // It connected or went while it waited.
            if !self.checkable(&address) {
                continue;
            }
            let Some(asking) = self.ask_server(&address) else {
                continue;
            };
            self.checks.next += 1;
            let number = self.checks.next;
            let check = self.checks.known.entry(address.clone()).or_default();
            check.number = number;
            check.task = Some(cx.spawn(async move |this, cx| {
                let result = asking.await;
                let _ = this.update(cx, |s, cx| s.answered(&address, number, result, cx));
            }));
        }
    }

    /// The request itself. Fixtures have nobody to ask; tests answer by hand.
    fn ask_server(&self, address: &str) -> Option<Asking> {
        if let Some(b) = &self.backend {
            // Its place now: a sync may have moved it.
            let index = (b.discovery.saved_servers().iter()).position(|(_, a, _)| a == address)?;
            return Some(Box::pin(b.discovery.check(index)));
        }
        #[cfg(test)]
        {
            let (answer, asked) = futures_channel::oneshot::channel();
            let mut asks = self.asks.borrow_mut();
            asks.push((address.to_owned(), answer));
            Some(Box::pin(async move {
                asked.await.unwrap_or(Err(Failure::Transport))
            }))
        }
        #[cfg(not(test))]
        None
    }

    fn answered(
        &mut self,
        address: &str,
        number: u64,
        result: Result<Status, Failure>,
        cx: &mut Context<Self>,
    ) {
        let wanted = self.checkable(address);
        let Some(check) = (self.checks.known.get_mut(address)).filter(|c| c.number == number)
        else {
            return;
        };
        if let Some(task) = check.task.take() {
            task.detach();
        }
        if wanted {
            check.answer = Some(match result {
                Ok(s) => Answer::Online {
                    online: s.online,
                    of: s.max_users,
                },
                Err(failure) => Answer::Failed(failure),
            });
        } else {
            self.checks.known.remove(address);
        }
        self.ask_waiting(cx);
        cx.notify();
    }

    /// What a check of a server found, for previews and tests.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_check(&mut self, address: &str, answer: Answer) {
        let check = self.checks.known.entry(address.to_owned()).or_default();
        check.answer = Some(answer);
    }
}

#[cfg(test)]
mod tests {
    use super::super::saved;
    use super::*;
    use crate::screens::voice::fixtures;
    use gpui::{Entity, TestAppContext};

    /// In voice on the first of eight bookmarks, connected to the second;
    /// the other six aren't connected.
    fn eight(cx: &mut TestAppContext) -> Entity<VoiceSession> {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session("voice-two-servers", cx));
        session.update(cx, |s, _| {
            for n in 0..6 {
                s.saved.push(saved("S", &format!("s{n}.example:9987")));
            }
        });
        session
    }

    fn asked(s: &VoiceSession) -> Vec<String> {
        s.asks.borrow().iter().map(|(a, _)| a.clone()).collect()
    }

    fn answer(session: &Entity<VoiceSession>, address: &str, online: u32, cx: &mut TestAppContext) {
        let ask = session.update(cx, |s, _| {
            let mut asks = s.asks.borrow_mut();
            let at = asks.iter().position(|(a, _)| a == address).unwrap();
            asks.remove(at).1
        });
        let _ = ask.send(Ok(Status {
            password_required: false,
            online,
            max_users: 64,
        }));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn four_are_asked_at_once_and_never_a_connected_one(cx: &mut TestAppContext) {
        let session = eight(cx);
        session.update(cx, |s, cx| s.check_all(true, cx));
        cx.run_until_parked();
        let first = ["s0", "s1", "s2", "s3"].map(|n| format!("{n}.example:9987"));
        session.read_with(cx, |s, _| {
            assert_eq!(asked(s), first);
            assert_eq!(s.checks.running(), 4);
        });
        answer(&session, "s1.example:9987", 5, cx);
        session.read_with(cx, |s, _| {
            assert_eq!(s.checks.running(), 4);
            assert_eq!(asked(s).last().unwrap(), "s4.example:9987");
            assert_eq!(
                s.checked("s1.example:9987"),
                Some(&Answer::Online { online: 5, of: 64 })
            );
        });
        for n in [0, 2, 3, 4, 5] {
            answer(&session, &format!("s{n}.example:9987"), 0, cx);
        }
        // Again after a minute, with the last answers kept meanwhile.
        session.read_with(cx, |s, _| assert!(asked(s).is_empty()));
        cx.executor().advance_clock(EVERY);
        cx.run_until_parked();
        session.read_with(cx, |s, _| {
            assert_eq!(asked(s), first);
            assert!(s.checked("s1.example:9987").is_some());
        });
    }

    #[gpui::test]
    fn closing_the_page_stops_them(cx: &mut TestAppContext) {
        let session = eight(cx);
        session.update(cx, |s, cx| s.check_all(true, cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.check_all(false, cx);
            assert_eq!(s.checks.running(), 0);
            assert!(s.checks.waiting.is_empty());
        });
        cx.run_until_parked();
        session.read_with(cx, |s, _| {
            // Its request was dropped with it.
            assert!(s.asks.borrow().iter().all(|(_, a)| a.is_canceled()));
            s.asks.borrow_mut().clear();
        });
        cx.executor().advance_clock(EVERY * 3);
        cx.run_until_parked();
        session.read_with(cx, |s, _| assert!(asked(s).is_empty()));
    }

    #[gpui::test]
    fn an_answer_for_a_bookmark_that_went_or_connected_is_dropped(cx: &mut TestAppContext) {
        let session = eight(cx);
        session.update(cx, |s, cx| s.check_all(true, cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.remove("s0.example:9987", cx);
            s.readdressed("s1.example:9987", "moved.example:9987");
            s.connect("s2.example:9987", None, None, cx);
            // Another answers late, for a check since started again.
            s.checks.stop("s3.example:9987");
        });
        for n in 0..4 {
            answer(&session, &format!("s{n}.example:9987"), 7, cx);
        }
        session.read_with(cx, |s, _| {
            for n in 0..4 {
                assert_eq!(s.checked(&format!("s{n}.example:9987")), None, "{n}");
            }
            assert_eq!(s.checked("moved.example:9987"), None);
        });
    }

    #[gpui::test]
    fn a_server_shown_is_asked_once(cx: &mut TestAppContext) {
        let session = eight(cx);
        session.update(cx, |s, cx| {
            s.view_server("203.0.113.10:4443", cx);
            assert!(asked(s).is_empty());
            s.view_server("s5.example:9987", cx);
            assert_eq!(asked(s), ["s5.example:9987"]);
        });
        answer(&session, "s5.example:9987", 3, cx);
        cx.executor().advance_clock(EVERY * 3);
        cx.run_until_parked();
        session.read_with(cx, |s, _| {
            assert!(asked(s).is_empty());
            assert!(s.checked("s5.example:9987").is_some());
        });
    }
}
