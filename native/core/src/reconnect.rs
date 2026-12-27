//! The core schedules one deadline. A completion must own the current token.
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Attempt(Arc<()>);

enum Phase {
    Waiting(Instant),
    Running { attempt: Attempt, counted: bool },
}

/// How long attempt `number` waits before dialling: 2, 5 and 10 seconds,
/// then 30 (and always 30 while offline). Past `LAST`, which only an endless
/// cycle gets to, a minute, and in the end five.
pub fn wait(number: u8, offline: bool) -> Duration {
    Duration::from_secs(match (offline, number) {
        (false, 1) => 2,
        (false, 2) => 5,
        (false, 3) => 10,
        (false, LAST_AND_ONE..=25) => 60,
        (false, 26..) => 300,
        _ => 30,
    })
}

/// The last attempt of a cycle that gives up.
pub const LAST: u8 = 15;
const LAST_AND_ONE: u8 = LAST + 1;

/// A retry cycle after a retryable transport failure. Dropping it cancels the cycle.
pub struct Retries {
    phase: Phase,
    number: u8,
    offline: bool,
    endless: bool,
}

impl Retries {
    pub fn new(now: Instant, offline: bool) -> Self {
        let mut value = Self {
            phase: Phase::Waiting(now),
            number: 1,
            offline,
            endless: false,
        };
        value.wait(now);
        value
    }
    /// One that never gives up: for a Connection that is kept.
    pub fn endless(self) -> Self {
        Self {
            endless: true,
            ..self
        }
    }
    /// Puts the next attempt off until `at`, if it is due before.
    pub fn not_before(&mut self, at: Instant) {
        if let Phase::Waiting(due) = &mut self.phase {
            *due = (*due).max(at);
        }
    }
    fn wait(&mut self, now: Instant) {
        self.phase = Phase::Waiting(now + wait(self.number, self.offline));
    }
    pub fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Waiting(t) => Some(t),
            _ => None,
        }
    }
    pub fn number(&self) -> u8 {
        self.number
    }
    pub fn set_offline(&mut self, now: Instant, offline: bool) {
        if self.offline == offline {
            return;
        }
        self.offline = offline;
        if self.deadline().is_some() {
            if offline {
                self.wait(now)
            } else {
                self.phase = Phase::Waiting(now)
            }
        }
    }
    /// Poll after the timer, an online transition or a manual Retry action.
    pub fn begin(&mut self, now: Instant, manual: bool) -> Option<Attempt> {
        if self.deadline()? > now && !manual {
            return None;
        }
        let attempt = Attempt(Arc::new(()));
        self.phase = Phase::Running {
            attempt: attempt.clone(),
            counted: !self.offline,
        };
        Some(attempt)
    }
    pub fn owns(&self, token: &Attempt) -> bool {
        matches!(&self.phase,Phase::Running{attempt,..} if Arc::ptr_eq(&attempt.0,&token.0))
    }
    /// Consume the active cycle. Only the current dial can complete or exhaust it.
    pub fn finish(
        active: &mut Option<Self>,
        token: &Attempt,
        now: Instant,
        outcome: Outcome,
    ) -> bool {
        let Some(cycle) = active.as_mut().filter(|c| c.owns(token)) else {
            return false;
        };
        let counted = matches!(cycle.phase, Phase::Running { counted: true, .. }) && !cycle.offline;
        if outcome != Outcome::Retryable || (counted && cycle.number >= LAST && !cycle.endless) {
            *active = None;
        } else {
            cycle.number = cycle.number.saturating_add(u8::from(counted));
            cycle.wait(now);
        }
        true
    }
}
#[derive(PartialEq, Eq)]
pub enum Outcome {
    Connected,
    Retryable,
    Terminal,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delays_and_budget() {
        let mut now = Instant::now();
        let mut cycle = Some(Retries::new(now, false));
        for n in 1..=15 {
            let c = cycle.as_mut().unwrap();
            assert_eq!(c.number(), n);
            assert!(c.begin(now, false).is_none());
            now += Duration::from_secs(match n {
                1 => 2,
                2 => 5,
                3 => 10,
                _ => 30,
            });
            let token = c.begin(now, false).unwrap();
            assert!(c.begin(now, true).is_none());
            assert!(Retries::finish(&mut cycle, &token, now, Outcome::Retryable));
        }
        assert!(cycle.is_none());
    }
    #[test]
    fn a_kept_connection_never_gives_up_and_asks_ever_less_often() {
        let mut now = Instant::now();
        let mut cycle = Some(Retries::new(now, false).endless());
        let mut waits = Vec::new();
        for _ in 0..300 {
            let c = cycle.as_mut().unwrap();
            let due = c.deadline().unwrap();
            waits.push((due - now).as_secs());
            now = due;
            let token = c.begin(now, false).unwrap();
            Retries::finish(&mut cycle, &token, now, Outcome::Retryable);
        }
        assert!(waits.is_sorted());
        assert_eq!(
            (waits[0], waits[14], waits[15], waits[299]),
            (2, 30, 60, 300)
        );
        // Someone else says when.
        let c = cycle.as_mut().unwrap();
        c.not_before(now + Duration::from_secs(3600));
        c.not_before(now);
        assert_eq!(c.deadline(), Some(now + Duration::from_secs(3600)));
    }
    #[test]
    fn offline_dials_do_not_spend_budget() {
        let t = Instant::now();
        let mut cycle = Some(Retries::new(t, true));
        let c = cycle.as_mut().unwrap();
        assert_eq!(c.deadline(), Some(t + Duration::from_secs(30)));
        let old = c.begin(t, true).unwrap();
        c.set_offline(t, false);
        Retries::finish(&mut cycle, &old, t, Outcome::Retryable);
        let c = cycle.as_mut().unwrap();
        assert_eq!(c.number(), 1);
        c.set_offline(t, true);
        c.set_offline(t, false);
        let new = c.begin(t, false).unwrap();
        assert!(!Retries::finish(&mut cycle, &old, t, Outcome::Connected));
        assert!(Retries::finish(&mut cycle, &new, t, Outcome::Terminal));
        assert!(cycle.is_none());
    }
    #[test]
    fn cancelled_generation_cannot_complete_new_session() {
        let t = Instant::now();
        let old = Retries::new(t, false).begin(t, true).unwrap();
        let mut replacement = Some(Retries::new(t, false));
        replacement.as_mut().unwrap().begin(t, true).unwrap();
        assert!(!Retries::finish(
            &mut replacement,
            &old,
            t,
            Outcome::Connected
        ));
    }
}
