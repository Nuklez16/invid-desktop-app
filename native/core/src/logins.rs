//! The queue sign-ins to Voice servers go through. Every one needs a voice
//! pass, and the website gives an account 20 a minute over all its devices,
//! so many bookmarks connecting at once, or coming back together after the
//! network was lost, take turns. A sign-in a person waits for goes ahead of
//! those in the background.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    time::Instant,
};

/// Sign-ins under way at once.
const AT_ONCE: usize = 2;
const WINDOW: Duration = Duration::from_secs(60);
/// Passes this app asks for within `WINDOW`, well under the website's 20.
/// Those in the background leave some for a person who clicks a server.
const PASSES: usize = 16;
const BACKGROUND: usize = 12;

/// Whether a person waits for a session's sign-in. It can change while the
/// sign-in is in the queue.
pub(crate) type Urgent = watch::Sender<bool>;

#[derive(Clone, Default)]
pub(crate) struct Logins(Arc<Inner>);

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Default)]
struct State {
    waiting: Vec<Waiting>,
    tickets: u64,
    running: usize,
    /// When passes were asked for, the oldest first.
    passes: VecDeque<Instant>,
}

struct Waiting {
    ticket: u64,
    urgent: bool,
}

impl State {
    /// Starts the sign-in with this ticket if it may start now, else says
    /// when to look again if nothing changes before.
    fn start(&mut self, ticket: u64, now: Instant) -> Result<(), Option<Instant>> {
        while (self.passes.front()).is_some_and(|at| now.duration_since(*at) >= WINDOW) {
            self.passes.pop_front();
        }
        let next = (self.waiting.iter().enumerate()).min_by_key(|(_, w)| (!w.urgent, w.ticket));
        let Some((at, urgent)) = next
            .filter(|(_, w)| w.ticket == ticket)
            .map(|(at, w)| (at, w.urgent))
        else {
            return Err(None);
        };
        if self.running >= AT_ONCE {
            return Err(None);
        }
        // Those under way may still ask for one.
        let most = if urgent { PASSES } else { BACKGROUND } - self.running;
        if self.passes.len() >= most {
            return Err(Some(self.passes[self.passes.len() - most] + WINDOW));
        }
        self.waiting.remove(at);
        self.running += 1;
        Ok(())
    }
}

impl Logins {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Waits for a turn. Dropping the future leaves the queue; dropping the
    /// turn lets the next one in.
    pub(crate) async fn turn(&self, urgent: &Urgent) -> Login {
        let mut hurry = urgent.subscribe();
        let ticket = {
            let mut state = self.state();
            state.tickets += 1;
            let ticket = state.tickets;
            state.waiting.push(Waiting {
                ticket,
                urgent: *hurry.borrow_and_update(),
            });
            ticket
        };
        let place = InLine(self, ticket);
        loop {
            let changed = self.0.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let start = self.state().start(ticket, Instant::now());
            let again = match start {
                Ok(()) => {
                    // Dropping `place` tells the others: another may start too.
                    drop(place);
                    return Login(self.clone());
                }
                Err(again) => again,
            };
            tokio::select! {
                _ = changed => {}
                _ = tokio::time::sleep_until(again.unwrap_or_else(Instant::now)), if again.is_some() => {}
                Ok(()) = hurry.changed() => {
                    let urgent = *hurry.borrow_and_update();
                    let mut state = self.state();
                    if let Some(w) = state.waiting.iter_mut().find(|w| w.ticket == ticket) {
                        w.urgent = urgent;
                    }
                    drop(state);
                    self.0.changed.notify_waiters();
                }
            }
        }
    }

    /// A voice pass is being asked for.
    pub(crate) fn pass(&self) {
        self.state().passes.push_back(Instant::now());
    }
}

struct InLine<'a>(&'a Logins, u64);

impl Drop for InLine<'_> {
    fn drop(&mut self) {
        self.0.state().waiting.retain(|w| w.ticket != self.1);
        self.0.0.changed.notify_waiters();
    }
}

/// A sign-in under way.
pub(crate) struct Login(Logins);

impl Drop for Login {
    fn drop(&mut self) {
        self.0.state().running -= 1;
        self.0.0.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    /// A sign-in that says its name once its turn comes, and asks for a pass
    /// and ends once `done` says so.
    fn sign_in(
        logins: &Logins,
        name: &'static str,
        urgent: &Arc<Urgent>,
        said: &mpsc::UnboundedSender<&'static str>,
        done: &Arc<Notify>,
    ) -> tokio::task::JoinHandle<()> {
        let (logins, urgent, said, done) =
            (logins.clone(), urgent.clone(), said.clone(), done.clone());
        tokio::spawn(async move {
            let _turn = logins.turn(&urgent).await;
            said.send(name).unwrap();
            done.notified().await;
            logins.pass();
        })
    }

    async fn settle() {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    }

    fn heard(rx: &mut mpsc::UnboundedReceiver<&'static str>) -> Vec<&'static str> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn two_at_once_and_people_first() {
        let logins = Logins::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let done = Arc::new(Notify::new());
        let [quiet, person, later] = [false, true, false].map(|u| Arc::new(Urgent::new(u)));
        let mut jobs = Vec::new();
        for name in ["one", "two", "three", "four"] {
            jobs.push(sign_in(&logins, name, &quiet, &tx, &done));
            settle().await;
        }
        assert_eq!(heard(&mut rx), ["one", "two"]);
        jobs.push(sign_in(&logins, "opened later", &later, &tx, &done));
        jobs.push(sign_in(&logins, "person", &person, &tx, &done));
        settle().await;
        assert!(heard(&mut rx).is_empty());
        done.notify_one();
        settle().await;
        assert_eq!(heard(&mut rx), ["person"]);
        // Clicked while it waited: ahead of those before it.
        later.send_replace(true);
        settle().await;
        done.notify_one();
        settle().await;
        assert_eq!(heard(&mut rx), ["opened later"]);
        // One that is given up leaves its place to the next.
        jobs[2].abort();
        settle().await;
        done.notify_one();
        settle().await;
        assert_eq!(heard(&mut rx), ["four"]);
        for job in &jobs {
            job.abort();
        }
        settle().await;
        let state = logins.state();
        assert_eq!((state.running, state.waiting.len()), (0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn passes_stay_well_under_the_websites_limit() {
        let logins = Logins::default();
        let begun = Instant::now();
        let quiet = Urgent::new(false);
        let mut times = Vec::new();
        for _ in 0..30 {
            let turn = logins.turn(&quiet).await;
            logins.pass();
            times.push(begun.elapsed());
            drop(turn);
        }
        for (i, at) in times.iter().enumerate() {
            let within = times[i..].iter().filter(|t| **t - *at < WINDOW).count();
            assert!(within <= BACKGROUND, "{within} within a minute");
        }
        assert!(times[BACKGROUND - 1] < Duration::from_secs(1));
        assert!(times[29] < WINDOW * 3);
        // A person still gets in while the background waits, up to the most.
        let logins = Logins::default();
        for _ in 0..BACKGROUND {
            logins.pass();
        }
        let person = Urgent::new(true);
        let waits = async |urgent| {
            tokio::time::timeout(Duration::from_secs(1), logins.turn(urgent))
                .await
                .is_err()
        };
        assert!(waits(&quiet).await);
        for _ in BACKGROUND..PASSES {
            assert!(!waits(&person).await);
            logins.pass();
        }
        assert!(waits(&person).await);
        // One that never needed a pass counts for nothing.
        let logins = Logins::default();
        for _ in 0..100 {
            drop(logins.turn(&quiet).await);
        }
        assert!(logins.state().passes.is_empty());
    }
}
