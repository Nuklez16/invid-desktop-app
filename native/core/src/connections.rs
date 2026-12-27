//! What the app's Connections share, so that several Voice servers can be
//! connected at once: a slot per server, so two sessions never overlap on
//! one; a way to end them all when the account changes or the app quits;
//! the queue their sign-ins go through (`logins`); and which of them has
//! voice, since that is on one server at a time.
//!
//! Locks are taken in this order, each only while holding those before it:
//! the gate, a server's slot, a place in the sign-in queue, the profile's
//! `edits`, the account. The gate and slot are held for a session's whole
//! life; nothing waits for either while holding a later one.
use crate::logins::Logins;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex as Lock, OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard};
use tokio::sync::{RwLock, watch};

/// Shared by every session of one run. Clones are the same thing.
#[derive(Clone, Default)]
pub struct Connections(Arc<Inner>);

#[derive(Default)]
struct Inner {
    /// Read by each session while it lives; written by whoever needs that
    /// there is none.
    gate: Arc<RwLock<()>>,
    /// One slot per server, by its address in lower case.
    slots: Mutex<HashMap<String, Arc<Lock<()>>>>,
    /// The addresses of the sessions that live, connected or not.
    open: Mutex<Vec<Weak<String>>>,
    /// Goes up when every session open then has to end.
    ended: watch::Sender<u64>,
    stopping: watch::Sender<bool>,
    logins: Logins,
    voice: Arc<Voices>,
}

impl Connections {
    pub(crate) fn new(logins: Logins) -> Self {
        Self(Arc::new(Inner {
            logins,
            ..Default::default()
        }))
    }

    pub(crate) fn logins(&self) -> &Logins {
        &self.0.logins
    }

    /// The place a session to `address` takes. Two to one address take
    /// turns; None is a server that isn't known, which shares with nobody.
    pub(crate) fn place(&self, address: Option<&str>) -> Place {
        Place {
            gate: self.0.gate.clone(),
            slot: address.map(|a| self.slot(a)).unwrap_or_default(),
            ended: self.0.ended.subscribe(),
            stopping: self.0.stopping.subscribe(),
            voice: VoicePlace::new(self.0.voice.clone()),
            open: address.map(|a| self.opened(a)),
        }
    }

    fn slot(&self, address: &str) -> Arc<Lock<()>> {
        let mut slots = self.0.slots.lock().unwrap_or_else(|p| p.into_inner());
        // Nobody else holds or waits for these.
        slots.retain(|_, slot| Arc::strong_count(slot) > 1);
        slots
            .entry(address.to_ascii_lowercase())
            .or_default()
            .clone()
    }

    /// The slot of one server, once its session has ended: None when it
    /// hasn't within `wait`.
    pub(crate) async fn alone(&self, address: &str, wait: Duration) -> Option<OwnedMutexGuard<()>> {
        tokio::time::timeout(wait, self.slot(address).lock_owned())
            .await
            .ok()
    }

    /// Notes a session's address for as long as the value given back lives.
    fn opened(&self, address: &str) -> Arc<String> {
        let address = Arc::new(address.to_owned());
        let mut open = self.0.open.lock().unwrap_or_else(|p| p.into_inner());
        open.retain(|a| a.strong_count() > 0);
        open.push(Arc::downgrade(&address));
        address
    }

    /// The servers with a session: open, connecting or reconnecting.
    pub fn addresses(&self) -> Vec<String> {
        let open = self.0.open.lock().unwrap_or_else(|p| p.into_inner());
        let mut found: Vec<String> = Vec::new();
        for address in open.iter().filter_map(Weak::upgrade) {
            if !found.contains(&address) {
                found.push((*address).clone());
            }
        }
        found
    }

    /// Ends every session, and keeps new ones from starting while the guard
    /// is held. None when they haven't all closed within `wait`.
    pub(crate) async fn end_all(&self, wait: Duration) -> Option<OwnedRwLockWriteGuard<()>> {
        let all = self.0.gate.clone().write_owned();
        tokio::pin!(all);
        let ending = async {
            tokio::select! {
                // In line first: a session opened from here on waits for the
                // guard, and so is not one to end.
                biased;
                all = &mut all => return all,
                _ = std::future::ready(()) => {}
            }
            self.0.ended.send_modify(|n| *n += 1);
            all.await
        };
        tokio::time::timeout(wait, ending).await.ok()
    }

    /// The app is quitting: sessions end and no new one starts.
    pub(crate) async fn shutdown(&self, wait: Duration) {
        self.0.stopping.send_replace(true);
        let _ = tokio::time::timeout(wait, self.0.gate.write()).await;
    }
}

/// What one session holds while it lives.
pub(crate) struct Place {
    gate: Arc<RwLock<()>>,
    slot: Arc<Lock<()>>,
    ended: watch::Receiver<u64>,
    stopping: watch::Receiver<bool>,
    voice: VoicePlace,
    open: Option<Arc<String>>,
}

/// What a session keeps for as long as it lives, waiting for its turn too:
/// its address is listed (`Connections::addresses`) until then.
pub(crate) type Listed = Option<Arc<String>>;

pub(crate) type Held = (OwnedRwLockReadGuard<()>, OwnedMutexGuard<()>);

/// Resolves when a session has to end, whoever still wants it.
pub(crate) struct Stop(watch::Receiver<u64>, watch::Receiver<bool>);

impl Stop {
    pub(crate) async fn wait(mut self) {
        // The senders live as long as `Connections`; gone, there is nothing
        // left to end this.
        let quits = async { self.1.wait_for(|stopping| *stopping).await.map(drop) };
        tokio::select! {
            Ok(()) = self.0.changed() => {}
            Ok(()) = quits => {}
            else => std::future::pending().await,
        }
    }
}

/// Waits for a session's turn on its server.
pub(crate) struct Turn(Arc<RwLock<()>>, Arc<Lock<()>>);

impl Turn {
    pub(crate) async fn take(self) -> Held {
        let gate = self.0.read_owned().await;
        (gate, self.1.lock_owned().await)
    }
}

impl Place {
    pub(crate) fn split(self) -> (Stop, Turn, VoicePlace, Listed) {
        (
            Stop(self.ended, self.stopping),
            Turn(self.gate, self.slot),
            self.voice,
            self.open,
        )
    }
}

/// Which session has voice. The latest choice wins: each time a person joins
/// a voice channel counts up, on whatever server, and a session whose last
/// choice is older than the holder's leaves, or doesn't go back.
#[derive(Default)]
struct Voices {
    /// The choice that has voice, and the session that made it (0: left).
    holder: watch::Sender<(u64, u64)>,
    choices: AtomicU64,
    sessions: AtomicU64,
}

/// One session's side of `Voices`. Dropping it gives voice up.
pub(crate) struct VoicePlace {
    all: Arc<Voices>,
    holder: watch::Receiver<(u64, u64)>,
    me: u64,
    choice: u64,
}

impl VoicePlace {
    fn new(all: Arc<Voices>) -> Self {
        Self {
            holder: all.holder.subscribe(),
            me: all.sessions.fetch_add(1, Ordering::Relaxed) + 1,
            choice: 0,
            all,
        }
    }

    /// The person chose voice here, just now.
    pub(crate) fn choose(&mut self) {
        self.choice = self.all.choices.fetch_add(1, Ordering::Relaxed) + 1;
    }

    /// This session is in a voice channel. False when a later choice has
    /// voice elsewhere, and this one has to leave.
    pub(crate) fn hold(&self) -> bool {
        let mine = (self.choice, self.me);
        let mut held = false;
        self.all.holder.send_if_modified(|holder| {
            held = holder.0 <= mine.0;
            let changes = held && *holder != mine;
            if changes {
                *holder = mine;
            }
            changes
        });
        held
    }

    /// This session is out of voice and isn't going back.
    pub(crate) fn release(&self) {
        self.all.holder.send_if_modified(|holder| {
            let mine = holder.1 == self.me;
            if mine {
                // The choice stays: an older one doesn't come back for it.
                holder.1 = 0;
            }
            mine
        });
    }

    /// Voice went to a later choice.
    pub(crate) fn elsewhere(&self) -> bool {
        self.all.holder.borrow().0 > self.choice
    }

    pub(crate) async fn changed(&mut self) {
        if self.holder.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

impl Drop for VoicePlace {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_millis(20);

    #[tokio::test]
    async fn a_server_has_one_session_and_other_servers_their_own() {
        let all = Connections::default();
        let take = |address: &str| {
            let (_, turn, ..) = all.place(Some(address)).split();
            tokio::time::timeout(NOW, turn.take())
        };
        let home = take("home:9987").await.unwrap();
        let work = take("work:9987").await.unwrap();
        // The same one, however it is written; another port is another server.
        assert!(take("Home:9987").await.is_err());
        assert!(take("home:9988").await.is_ok());
        assert!(all.alone("HOME:9987", NOW).await.is_none());
        drop(home);
        assert!(all.alone("home:9987", NOW).await.is_some());
        assert!(take("home:9987").await.is_ok());
        assert!(all.alone("work:9987", NOW).await.is_none());
        drop(work);
        // Slots nobody uses are not kept.
        all.slot("other:1");
        assert_eq!(all.0.slots.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn ending_all_waits_for_all_and_holds_new_ones_back() {
        let all = Connections::default();
        let sessions = ["home:1", "work:1"].map(|address| {
            let (stop, turn, ..) = all.place(Some(address)).split();
            tokio::spawn(async move {
                let held = turn.take().await;
                stop.wait().await;
                drop(held);
            })
        });
        tokio::time::sleep(NOW).await;
        // Meanwhile one more is asked for: it waits, and isn't ended.
        let guard = all.end_all(Duration::from_secs(1)).await.unwrap();
        for session in sessions {
            session.await.unwrap();
        }
        let (stop, turn, ..) = all.place(Some("home:1")).split();
        let mut turn = std::pin::pin!(turn.take());
        assert!(tokio::time::timeout(NOW, &mut turn).await.is_err());
        drop(guard);
        let held = turn.await;
        assert!(tokio::time::timeout(NOW, stop.wait()).await.is_err());
        // One that doesn't end is not waited for for ever.
        assert!(all.end_all(NOW).await.is_none());
        drop(held);
        // Quitting ends those asked for later too.
        all.shutdown(NOW).await;
        let (stop, ..) = all.place(Some("home:1")).split();
        tokio::time::timeout(NOW, stop.wait()).await.unwrap();
    }

    #[test]
    fn open_servers_are_listed_once_while_they_live() {
        let all = Connections::default();
        let first = all.opened("home:1");
        let again = all.opened("home:1");
        let work = all.opened("work:1");
        assert_eq!(all.addresses(), ["home:1", "work:1"]);
        drop((first, work));
        assert_eq!(all.addresses(), ["home:1"]);
        drop(again);
        assert!(all.addresses().is_empty());
    }

    #[test]
    fn voice_follows_the_latest_choice() {
        let all = Arc::new(Voices::default());
        let [mut home, mut work] = [(); 2].map(|_| VoicePlace::new(all.clone()));
        home.choose();
        assert!(home.hold() && home.hold());
        work.choose();
        // Asked for elsewhere, not there yet.
        assert!(!home.elsewhere());
        assert!(work.hold());
        assert!(home.elsewhere() && !home.hold());
        // Leaving there doesn't bring the older one back by itself.
        work.release();
        assert!(home.elsewhere() && !home.hold());
        home.choose();
        assert!(home.hold() && work.elsewhere());
        // Two answers the wrong way round: the last choice stands.
        home.choose();
        work.choose();
        assert!(work.hold() && !home.hold());
        // One that isn't the holder takes nothing away.
        home.release();
        assert!(home.elsewhere());
        drop(work);
        assert_eq!(all.holder.borrow().1, 0);
    }
}
