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
/// then 30 (and always 30 while offline).
pub fn wait(number: u8, offline: bool) -> Duration {
    Duration::from_secs(match (offline, number) {
        (false, 1) => 2,
        (false, 2) => 5,
        (false, 3) => 10,
        _ => 30,
    })
}

/// A retry cycle after a retryable transport failure. Dropping it cancels the cycle.
pub struct Retries {
    phase: Phase,
    number: u8,
    offline: bool,
}

impl Retries {
    pub fn new(now: Instant, offline: bool) -> Self {
        let mut value = Self {
            phase: Phase::Waiting(now),
            number: 1,
            offline,
        };
        value.wait(now);
        value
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
        if outcome != Outcome::Retryable || (counted && cycle.number >= 15) {
            *active = None;
        } else {
            cycle.number += u8::from(counted);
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
