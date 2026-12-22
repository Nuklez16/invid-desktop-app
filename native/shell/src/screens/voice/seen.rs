//! What the screens have already told from the view. The core numbers the
//! things it tells once (alerts, results, pokes, Watch together's notices
//! and refusals) from 1 again on every connection, a reconnect included, so
//! the last number seen only means something with the connection it came
//! from (`Voice::connection`). The Server log is the exception: a reconnect
//! to the same server carries it on, numbers and all (`ServerLog::source`).

/// The last number taken, and the connection it is from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    connection: u64,
    last: u64,
}

impl Seen {
    /// Moves to `connection`: true, and nothing taken yet, when it is not
    /// the one followed until now.
    pub fn follow(&mut self, connection: u64) -> bool {
        if self.connection == connection {
            return false;
        }
        *self = Self {
            connection,
            last: 0,
        };
        true
    }

    /// The last number taken on the connection followed; 0 for none.
    pub fn last(&self) -> u64 {
        self.last
    }

    /// Takes `seq` from `connection`: true when it is newer than the last
    /// one taken there, so it is to be told.
    pub fn take(&mut self, connection: u64, seq: u64) -> bool {
        self.follow(connection);
        if seq <= self.last {
            return false;
        }
        self.last = seq;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Seen;

    #[test]
    fn each_number_is_taken_once_per_connection() {
        let mut seen = Seen::default();
        assert!(seen.take(1, 1));
        assert!(seen.take(1, 5));
        assert!(!seen.take(1, 5));
        assert!(!seen.take(1, 3));
        assert_eq!(seen.last(), 5);
        // A reconnect numbers from 1 again: nothing is dropped.
        assert!(seen.take(2, 1));
        assert_eq!(seen.last(), 1);
        assert!(!seen.take(2, 1));
        assert!(seen.take(2, 2));
    }

    #[test]
    fn following_a_new_connection_starts_again() {
        let mut seen = Seen::default();
        assert!(seen.take(4, 9));
        assert!(!seen.follow(4));
        assert_eq!(seen.last(), 9);
        assert!(seen.follow(5));
        assert_eq!(seen.last(), 0);
        assert!(!seen.follow(5));
    }
}
