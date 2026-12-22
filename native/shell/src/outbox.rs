//! Messages on their way, as direct messages and channel chat both keep
//! them: sent from the box at once and shown in the chat as pending rows,
//! one going at a time per conversation or channel, in the order sent.
//!
//! Queued → Uploading(percent) → Confirming → Sent, or Failed with the
//! reason, from which Retry queues it again. Each screen drives the moves
//! from its own transport; this holds only the order and the rules.

/// Where a pending message has got to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Waiting for the one before it.
    Queued,
    /// Its files going up: how much has gone, in percent.
    Uploading(u8),
    /// Uploaded, or nothing to upload: waiting for the server to take it.
    Confirming,
    /// Taken, and shown until the real message replaces it.
    Sent,
    /// Refused or lost; the reason when there is one.
    Failed(Option<String>),
}

impl Stage {
    /// Under way: nothing after it starts meanwhile.
    pub fn going(&self) -> bool {
        matches!(self, Self::Uploading(_) | Self::Confirming)
    }
}

/// One pending message: the screen's key for it, where it has got to,
/// and what it sends.
#[derive(Clone, Debug)]
pub struct Pending<K, T> {
    pub key: K,
    pub stage: Stage,
    pub draft: T,
}

/// The pending messages of one conversation or channel, oldest first.
#[derive(Clone, Debug)]
pub struct Outbox<K, T> {
    items: Vec<Pending<K, T>>,
}

impl<K, T> Default for Outbox<K, T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<K: PartialEq + Clone, T> Outbox<K, T> {
    pub fn push(&mut self, key: K, draft: T) {
        self.items.push(Pending {
            key,
            stage: Stage::Queued,
            draft,
        });
    }

    pub fn items(&self) -> &[Pending<K, T>] {
        &self.items
    }

    pub fn items_mut(&mut self) -> impl Iterator<Item = &mut Pending<K, T>> {
        self.items.iter_mut()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, key: &K) -> Option<&Pending<K, T>> {
        self.items.iter().find(|p| p.key == *key)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut Pending<K, T>> {
        self.items.iter_mut().find(|p| p.key == *key)
    }

    /// The next message to send, now Uploading from 0: the oldest queued
    /// one, once none is under way.
    pub fn start(&mut self) -> Option<&mut Pending<K, T>> {
        if self.items.iter().any(|p| p.stage.going()) {
            return None;
        }
        let next = self.items.iter_mut().find(|p| p.stage == Stage::Queued)?;
        next.stage = Stage::Uploading(0);
        Some(next)
    }

    /// More of its files has gone. Never goes back, and only while
    /// uploading. True when it changed.
    pub fn progress(&mut self, key: &K, percent: u8) -> bool {
        match self.get_mut(key) {
            Some(p) => match p.stage {
                Stage::Uploading(was) if percent.min(100) > was => {
                    p.stage = Stage::Uploading(percent.min(100));
                    true
                }
                _ => false,
            },
            None => false,
        }
    }

    /// Its files are up: the server is asked to take it.
    pub fn uploaded(&mut self, key: &K) -> bool {
        self.moved(key, |s| matches!(s, Stage::Uploading(_)), Stage::Confirming)
    }

    /// The server took it: it stays, as Sent, until the screen replaces
    /// it with the real message (`remove`). Word that comes after this side
    /// gave up on it (no answer in time) still counts: a Failed one, or one
    /// queued again by Retry and not yet gone, is the message it became, so
    /// Retry can't post it twice.
    pub fn sent(&mut self, key: &K) -> bool {
        self.moved(key, |s| *s != Stage::Sent, Stage::Sent)
    }

    pub fn failed(&mut self, key: &K, reason: Option<String>) -> bool {
        self.moved(key, Stage::going, Stage::Failed(reason))
    }

    /// Retry: a failed message queues again where it is.
    pub fn retry(&mut self, key: &K) -> bool {
        self.moved(key, |s| matches!(s, Stage::Failed(_)), Stage::Queued)
    }

    /// Takes a message out: replaced by the real one, or removed by the
    /// person.
    pub fn remove(&mut self, key: &K) -> Option<Pending<K, T>> {
        let at = self.items.iter().position(|p| p.key == *key)?;
        Some(self.items.remove(at))
    }

    fn moved(&mut self, key: &K, from: impl Fn(&Stage) -> bool, to: Stage) -> bool {
        match self.get_mut(key) {
            Some(p) if from(&p.stage) => {
                p.stage = to;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_goes_at_a_time_in_the_order_sent() {
        let mut out: Outbox<u32, &str> = Outbox::default();
        out.push(1, "first");
        out.push(2, "second");
        assert_eq!(out.start().map(|p| p.key), Some(1));
        // The second waits for the first.
        assert!(out.start().is_none());
        assert!(out.progress(&1, 40));
        assert!(!out.progress(&1, 30), "never goes back");
        assert!(!out.progress(&2, 50), "not under way");
        assert!(out.uploaded(&1));
        assert!(!out.progress(&1, 90), "uploaded already");
        assert!(out.start().is_none());
        assert!(out.sent(&1));
        assert_eq!(out.get(&1).map(|p| &p.stage), Some(&Stage::Sent));
        // Sent lets the next one go, while it waits to be replaced.
        assert_eq!(out.start().map(|p| p.key), Some(2));
        assert_eq!(out.get(&2).map(|p| &p.stage), Some(&Stage::Uploading(0)));
        assert_eq!(out.remove(&1).map(|p| p.draft), Some("first"));
        assert_eq!(out.items().len(), 1);
    }

    #[test]
    fn a_failed_one_waits_for_retry_and_the_rest_carry_on() {
        let mut out: Outbox<u32, ()> = Outbox::default();
        out.push(1, ());
        out.push(2, ());
        out.start();
        assert!(out.failed(&1, Some("Too many requests, try again in 5 s.".into())));
        assert_eq!(
            out.get(&1).map(|p| p.stage.clone()),
            Some(Stage::Failed(Some(
                "Too many requests, try again in 5 s.".into()
            )))
        );
        // The next goes meanwhile.
        assert_eq!(out.start().map(|p| p.key), Some(2));
        assert!(!out.retry(&2), "only a failed one is retried");
        assert!(out.retry(&1));
        assert_eq!(out.get(&1).map(|p| &p.stage), Some(&Stage::Queued));
        assert!(out.start().is_none(), "waits for the one under way");
        out.failed(&2, None);
        assert_eq!(out.start().map(|p| p.key), Some(1));
        assert!(out.remove(&2).is_some());
        assert!(out.remove(&2).is_none());
        out.sent(&1);
        out.remove(&1);
        assert!(out.is_empty());
    }

    #[test]
    fn one_given_up_on_is_still_taken_when_word_comes() {
        let mut out: Outbox<u32, ()> = Outbox::default();
        out.push(1, ());
        out.push(2, ());
        out.start();
        assert!(out.failed(&1, Some("No answer.".into())));
        assert!(out.sent(&1), "the server took it after all");
        assert_eq!(out.get(&1).map(|p| &p.stage), Some(&Stage::Sent));
        assert!(!out.retry(&1), "nothing to retry");
        assert!(!out.sent(&1), "taken once");
        // Queued again by Retry, then the word: no second send.
        out.start();
        out.failed(&2, None);
        out.retry(&2);
        assert!(out.sent(&2));
        assert!(out.start().is_none());
    }

    #[test]
    fn progress_stops_at_a_hundred() {
        let mut out: Outbox<u32, ()> = Outbox::default();
        out.push(1, ());
        out.start();
        assert!(out.progress(&1, 250));
        assert_eq!(out.get(&1).map(|p| &p.stage), Some(&Stage::Uploading(100)));
    }
}
