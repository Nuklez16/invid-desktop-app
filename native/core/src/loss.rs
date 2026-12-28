//! Network packet loss over the last ten seconds, from the engine's media
//! counters: what the network dropped, before any repair.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How far back [`Window`] looks.
const SPAN: Duration = Duration::from_secs(10);

/// What passed between two samples of the engine's counters.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Traffic {
    /// Packets sent, those lost on the way included.
    pub sent: u64,
    pub lost_sent: u64,
    /// Packets that arrived, so without the lost ones.
    pub received: u64,
    pub lost_received: u64,
}

impl Traffic {
    /// Loss out and in, in percent. Nothing sent or due is no loss.
    pub fn loss(self) -> (f64, f64) {
        let percent = |lost: u64, of: u64| {
            if of == 0 {
                0.
            } else {
                (lost as f64 / of as f64 * 100.).min(100.)
            }
        };
        (
            percent(self.lost_sent, self.sent),
            percent(
                self.lost_received,
                self.lost_received.saturating_add(self.received),
            ),
        )
    }
}

/// The samples of the last ten seconds, or of as long as there are any.
#[derive(Default)]
pub(crate) struct Window(VecDeque<(Instant, Traffic)>);

impl Window {
    /// Adds what passed up to `now` and gives the whole window's traffic.
    pub fn add(&mut self, now: Instant, traffic: Traffic) -> Traffic {
        self.0.push_back((now, traffic));
        while (self.0.front()).is_some_and(|(at, _)| now.saturating_duration_since(*at) >= SPAN) {
            self.0.pop_front();
        }
        self.0
            .iter()
            .fold(Traffic::default(), |sum, (_, t)| Traffic {
                sent: sum.sent.saturating_add(t.sent),
                lost_sent: sum.lost_sent.saturating_add(t.lost_sent),
                received: sum.received.saturating_add(t.received),
                lost_received: sum.lost_received.saturating_add(t.lost_received),
            })
    }

    /// Another media connection, or out of voice: start again.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(sent: u64, lost_sent: u64) -> Traffic {
        Traffic {
            sent,
            lost_sent,
            ..Default::default()
        }
    }

    #[test]
    fn a_window_that_is_filling_uses_what_there_is() {
        let (t, mut w) = (Instant::now(), Window::default());
        assert_eq!(w.add(t, out(100, 10)).loss(), (10., 0.));
        assert_eq!(
            w.add(t + Duration::from_secs(1), out(300, 10)).loss(),
            (5., 0.)
        );
    }

    #[test]
    fn a_burst_counts_for_exactly_ten_seconds() {
        let (t, mut w) = (Instant::now(), Window::default());
        assert_eq!(w.add(t, out(100, 50)).loss().0, 50.);
        for s in 1..=8 {
            w.add(t + Duration::from_secs(s), out(100, 0));
        }
        // Ten samples, a second each.
        assert_eq!(w.add(t + Duration::from_secs(9), out(100, 0)).loss().0, 5.);
        assert_eq!(w.0.len(), 10);
        assert_eq!(w.add(t + Duration::from_secs(10), out(100, 0)).loss().0, 0.);
        assert_eq!(w.0.len(), 10);
        // After a gap only the new sample is left.
        assert_eq!(w.add(t + Duration::from_secs(60), out(100, 1)).loss().0, 1.);
        assert_eq!(w.0.len(), 1);
    }

    #[test]
    fn a_new_connection_starts_again() {
        let (t, mut w) = (Instant::now(), Window::default());
        w.add(t, out(100, 50));
        w.clear();
        let sum = w.add(t + Duration::from_secs(1), out(100, 1));
        assert_eq!(sum.loss(), (1., 0.));
    }

    #[test]
    fn no_traffic_is_no_loss_and_loss_never_passes_a_hundred() {
        let mut w = Window::default();
        assert_eq!(w.add(Instant::now(), Traffic::default()).loss(), (0., 0.));
        // Packets sent earlier may be found lost later.
        assert_eq!(out(1, 5).loss(), (100., 0.));
        assert_eq!(out(0, 5).loss(), (0., 0.));
        // In: lost of all that were due, not of those that came.
        let t = Traffic {
            received: 75,
            lost_received: 25,
            ..Default::default()
        };
        assert_eq!(t.loss(), (0., 25.));
    }
}
