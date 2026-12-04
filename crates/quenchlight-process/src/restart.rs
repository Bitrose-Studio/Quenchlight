//! When a crashed process may be started again.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How often a crashed process may be restarted.
///
/// A server that keeps crashing (a bad build, a broken configuration) must not
/// be restarted in a tight loop: after `max_restarts` crashes within `window`
/// it stays down until the user restarts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_restarts: u32,
    pub window: Duration,
    /// Delay before the first restart. Each further restart in the window
    /// doubles it.
    pub backoff: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 3,
            window: Duration::from_secs(180),
            backoff: Duration::from_millis(500),
        }
    }
}

/// The outcome of asking whether to restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartDecision {
    /// Restart after waiting this long.
    After(Duration),
    /// Too many crashes in the window: leave the process stopped.
    GiveUp,
}

/// Counts recent crashes against a policy.
#[derive(Debug, Clone)]
pub struct RestartTracker {
    policy: RestartPolicy,
    crashes: VecDeque<Instant>,
}

impl RestartTracker {
    pub fn new(policy: RestartPolicy) -> Self {
        Self {
            policy,
            crashes: VecDeque::new(),
        }
    }

    pub fn policy(&self) -> RestartPolicy {
        self.policy
    }

    /// Record a crash at `now` and decide whether to restart.
    pub fn crashed(&mut self, now: Instant) -> RestartDecision {
        while let Some(&first) = self.crashes.front() {
            if now.duration_since(first) > self.policy.window {
                self.crashes.pop_front();
            } else {
                break;
            }
        }
        if self.crashes.len() >= self.policy.max_restarts as usize {
            return RestartDecision::GiveUp;
        }
        let exponent = self.crashes.len().min(16) as u32;
        self.crashes.push_back(now);
        RestartDecision::After(self.policy.backoff * 2u32.pow(exponent))
    }

    /// Forget past crashes, for a restart the user asked for.
    pub fn reset(&mut self) {
        self.crashes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_then_gives_up_then_recovers() {
        let policy = RestartPolicy {
            max_restarts: 2,
            window: Duration::from_secs(60),
            backoff: Duration::from_millis(100),
        };
        let mut tracker = RestartTracker::new(policy);
        let start = Instant::now();
        assert_eq!(
            tracker.crashed(start),
            RestartDecision::After(Duration::from_millis(100))
        );
        assert_eq!(
            tracker.crashed(start + Duration::from_secs(1)),
            RestartDecision::After(Duration::from_millis(200))
        );
        assert_eq!(
            tracker.crashed(start + Duration::from_secs(2)),
            RestartDecision::GiveUp
        );
        // Once the window has passed, old crashes no longer count.
        assert_eq!(
            tracker.crashed(start + Duration::from_secs(120)),
            RestartDecision::After(Duration::from_millis(100))
        );
        tracker.reset();
        assert_eq!(
            tracker.crashed(start + Duration::from_secs(121)),
            RestartDecision::After(Duration::from_millis(100))
        );
    }
}
