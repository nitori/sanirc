use std::time::{Duration, Instant};

use crate::config::ThrottleConfig;

/// Token-bucket style limiter for outgoing lines.
///
/// Each sent line pushes `budget_end` forward by one interval. A line may be sent
/// while `budget_end` is at most `burst` intervals ahead of now.
#[derive(Clone, Debug)]
pub struct Throttle {
    interval: Duration,
    window: Duration,
    budget_end: Instant,
}

impl Throttle {
    pub fn new(cfg: ThrottleConfig, now: Instant) -> Self {
        Self {
            interval: cfg.interval,
            window: cfg.interval * cfg.burst.max(1),
            budget_end: now,
        }
    }

    pub fn can_send(&self, now: Instant) -> bool {
        self.budget_end <= now + self.window - self.interval
    }

    pub fn consume(&mut self, now: Instant) {
        self.budget_end = self.budget_end.max(now) + self.interval;
    }

    /// The instant from which the next line may be sent (may be in the past).
    pub fn ready_at(&self) -> Option<Instant> {
        self.budget_end.checked_sub(self.window - self.interval)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_paced() {
        let t0 = Instant::now();
        let cfg = ThrottleConfig {
            burst: 3,
            interval: Duration::from_secs(2),
        };
        let mut t = Throttle::new(cfg, t0);
        for _ in 0..3 {
            assert!(t.can_send(t0));
            t.consume(t0);
        }
        assert!(!t.can_send(t0));
        let ready = t.ready_at().unwrap();
        assert_eq!(ready, t0 + Duration::from_secs(2));
        assert!(t.can_send(ready));
        t.consume(ready);
        assert!(!t.can_send(ready));
    }
}
