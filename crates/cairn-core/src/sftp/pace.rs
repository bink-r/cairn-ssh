//! How much of a transfer is under way at the same time.
//!
//! The shell shares the connection. Whatever is under way has to arrive before
//! the echo of a key does, so on a slow line there must not be much of it. On a
//! fast or long line there must be, or the line is idle.

use std::time::Duration;

use super::client::CHUNK_BYTES;

/// How long data may wait in line behind other data of the transfer.
const TARGET: Duration = Duration::from_millis(250);
const LEAST: u64 = 2 * CHUNK_BYTES as u64;
/// Also limits the memory of a transfer.
const MOST: u64 = 4 * 1024 * 1024;

/// Learns from how long answers take.
#[derive(Debug)]
pub(super) struct Pace {
    allowed: u64,
    /// The quickest answer so far: how long it takes with nothing in line.
    quickest: Duration,
    answered_since_cut: u64,
    /// It has been too much before, so it grows carefully.
    is_careful: bool,
}

impl Pace {
    pub(super) fn new() -> Self {
        Self {
            allowed: LEAST,
            quickest: Duration::MAX,
            answered_since_cut: 0,
            is_careful: false,
        }
    }

    /// How many bytes may be under way.
    pub(super) fn allowed(&self) -> u64 {
        self.allowed
    }

    /// A request for `bytes` was answered after `took`.
    pub(super) fn answered(&mut self, bytes: u64, took: Duration) {
        self.quickest = self.quickest.min(took);
        self.answered_since_cut = self.answered_since_cut.saturating_add(bytes);
        let in_line = took.saturating_sub(self.quickest);
        if in_line > TARGET {
            // Once for each round trip: the answers that are still coming were
            // in the same line.
            if self.answered_since_cut >= self.allowed {
                self.allowed = (self.allowed / 4 * 3).max(LEAST);
                self.answered_since_cut = 0;
                self.is_careful = true;
            }
        } else if in_line < TARGET / 2 {
            // Without care it doubles in each round trip, which finds the speed of
            // the line quickly but goes far past it on a long one.
            let more = if self.is_careful { bytes / 8 } else { bytes };
            self.allowed = (self.allowed + more).min(MOST);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// Runs a transfer over a line with this delay and speed. Returns the most
    /// that was in line in the second half, in seconds, and the speed reached.
    fn run(delay: f64, bytes_per_second: f64) -> (f64, f64) {
        let mut pace = Pace::new();
        let chunk = u64::from(CHUNK_BYTES);
        let (mut now, mut free_at) = (0.0_f64, 0.0_f64);
        let mut under_way: VecDeque<(f64, f64)> = VecDeque::new();
        let (mut worst, mut late_bytes) = (0.0_f64, 0.0);
        let end = 60.0;
        while now < end {
            while (under_way.len() as u64 + 1) * chunk <= pace.allowed() {
                let starts = free_at.max(now);
                free_at = starts + chunk as f64 / bytes_per_second;
                under_way.push_back((now, free_at + delay));
                if now > end / 2.0 {
                    worst = worst.max(free_at - now);
                }
            }
            let Some((asked, answered)) = under_way.pop_front() else {
                break;
            };
            now = answered;
            pace.answered(chunk, Duration::from_secs_f64(now - asked));
            if now > end / 2.0 {
                late_bytes += chunk as f64;
            }
        }
        (worst, late_bytes / (end / 2.0))
    }

    #[test]
    fn a_slow_line_stays_usable_and_a_fast_one_is_used() {
        const MB: f64 = 1e6;
        for (delay, speed) in [
            (0.001, 1.0 * MB),
            (0.05, 1.0 * MB),
            (0.3, 1.0 * MB),
            (0.02, 0.2 * MB),
            (0.02, 10.0 * MB),
            (0.0005, 100.0 * MB),
        ] {
            let (in_line, reached) = run(delay, speed);
            // The least that is under way takes long on a very slow line.
            let least = LEAST as f64 / speed;
            assert!(
                in_line < 0.45_f64.max(least * 1.1),
                "{delay} {speed}: {in_line}"
            );
            // What the memory limit allows on this line.
            let possible = speed.min(MOST as f64 / delay);
            assert!(reached > possible * 0.8, "{delay} {speed}: {reached}");
        }
    }

    #[test]
    fn stays_within_its_limits() {
        let mut pace = Pace::new();
        for _ in 0..10_000 {
            pace.answered(CHUNK_BYTES.into(), Duration::from_micros(100));
        }
        assert_eq!(pace.allowed(), MOST);
        for _ in 0..10_000 {
            pace.answered(CHUNK_BYTES.into(), Duration::from_secs(5));
        }
        assert_eq!(pace.allowed(), LEAST);
    }
}
