//! When to connect again after the connection was lost.

use std::time::Duration;

/// The waits before the first attempts, in seconds. Most interruptions are short.
const FIRST: [u64; 4] = [1, 2, 5, 10];
/// The wait before every later attempt, in seconds.
const LATER: u64 = 30;
/// The number of attempts, which take about ten minutes. They are counted, and not
/// timed, so that a computer that slept still gets them all.
const MOST: usize = 24;

/// Counts the attempts since the connection was last good.
#[derive(Debug, Default)]
pub(super) struct Attempts(usize);

impl Attempts {
    /// How long to wait before the next attempt, or `None` if it is enough.
    pub(super) fn next(&mut self) -> Option<Duration> {
        if self.0 >= MOST {
            return None;
        }
        let seconds = FIRST.get(self.0).copied().unwrap_or(LATER);
        self.0 += 1;
        Some(Duration::from_secs(seconds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempts_start_quickly_and_end_after_about_ten_minutes() {
        let mut attempts = Attempts::default();
        let waits: Vec<u64> = std::iter::from_fn(|| attempts.next())
            .map(|wait| wait.as_secs())
            .collect();
        assert_eq!(waits[..6], [1, 2, 5, 10, 30, 30]);
        assert_eq!(waits.len(), MOST);
        assert!(
            (9 * 60..=11 * 60).contains(&waits.iter().sum::<u64>()),
            "{waits:?}"
        );
        assert_eq!(attempts.next(), None);
    }
}
