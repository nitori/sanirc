//! Answering CTCP requests (`docs/client/protocol/ctcp.md`): VERSION, PING,
//! TIME and CLIENTINFO, with a flood guard that stops answering for a while
//! when too many requests arrive.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How we answer CTCP requests.
#[derive(Clone, Debug)]
pub struct CtcpConfig {
    /// The VERSION reply; `None`: VERSION isn't answered.
    pub version: Option<String>,
    /// TIME is answered with this clock's local time; `None`: not answered.
    /// The caller supplies the clock, so the core never reads one itself.
    pub clock: Option<fn() -> jiff::ZonedDateTime>,
    /// More than this many requests within [`flood_window`](Self::flood_window)
    /// and none are answered for that long.
    pub flood_count: u32,
    pub flood_window: Duration,
}

impl Default for CtcpConfig {
    fn default() -> Self {
        Self {
            version: None,
            clock: None,
            flood_count: 5,
            flood_window: Duration::from_secs(30),
        }
    }
}

/// An echoed PING argument is cut to this, so the reply always fits a line.
const PING_MAX: usize = 300;

impl CtcpConfig {
    /// The reply to request `command` (upper case) with `params`; `None`:
    /// not answered.
    pub fn reply(&self, command: &[u8], params: &[u8]) -> Option<Vec<u8>> {
        match command {
            b"PING" => Some(params[..params.len().min(PING_MAX)].to_vec()),
            b"VERSION" => self.version.as_ref().map(|v| v.as_bytes().to_vec()),
            b"TIME" => self.clock.map(|now| {
                now()
                    .strftime("%Y-%m-%dT%H:%M:%S%:z")
                    .to_string()
                    .into_bytes()
            }),
            b"CLIENTINFO" => Some(self.answered().join(" ").into_bytes()),
            _ => None,
        }
    }

    /// The CTCPs we understand, for CLIENTINFO.
    fn answered(&self) -> Vec<&'static str> {
        let mut out = vec!["ACTION", "CLIENTINFO", "PING"];
        if self.clock.is_some() {
            out.push("TIME");
        }
        if self.version.is_some() {
            out.push("VERSION");
        }
        out
    }
}

/// What to do with an incoming request.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Answer,
    /// Too many: from now on nothing is answered for a while (say so once).
    Flooded,
    /// Still quiet after a flood.
    Quiet,
}

/// Counts requests to notice floods.
#[derive(Debug, Default)]
pub struct FloodGuard {
    recent: VecDeque<Instant>,
    quiet_until: Option<Instant>,
}

impl FloodGuard {
    pub fn check(&mut self, cfg: &CtcpConfig, now: Instant) -> Verdict {
        if self.quiet_until.is_some_and(|t| now < t) {
            return Verdict::Quiet;
        }
        self.quiet_until = None;
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= cfg.flood_window)
        {
            self.recent.pop_front();
        }
        self.recent.push_back(now);
        if self.recent.len() > cfg.flood_count as usize {
            self.recent.clear();
            self.quiet_until = Some(now + cfg.flood_window);
            return Verdict::Flooded;
        }
        Verdict::Answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let mut cfg = CtcpConfig::default();
        assert_eq!(cfg.reply(b"PING", b"123"), Some(b"123".to_vec()));
        assert_eq!(cfg.reply(b"PING", &[b'x'; 500]).unwrap().len(), PING_MAX);
        assert_eq!(cfg.reply(b"VERSION", b""), None);
        assert_eq!(cfg.reply(b"TIME", b""), None);
        assert_eq!(cfg.reply(b"FINGER", b""), None);
        assert_eq!(
            cfg.reply(b"CLIENTINFO", b""),
            Some(b"ACTION CLIENTINFO PING".to_vec())
        );
        cfg.version = Some("sanirc 0.1 (Linux)".into());
        cfg.clock = Some(|| {
            jiff::civil::date(2026, 12, 1)
                .at(1, 2, 3, 0)
                .to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::offset(1)))
                .unwrap()
        });
        assert_eq!(
            cfg.reply(b"VERSION", b""),
            Some(b"sanirc 0.1 (Linux)".to_vec())
        );
        assert_eq!(
            cfg.reply(b"TIME", b""),
            Some(b"2026-12-01T01:02:03+01:00".to_vec())
        );
        assert_eq!(
            cfg.reply(b"CLIENTINFO", b""),
            Some(b"ACTION CLIENTINFO PING TIME VERSION".to_vec())
        );
    }

    #[test]
    fn flood_goes_quiet_for_a_while() {
        let cfg = CtcpConfig {
            flood_count: 2,
            flood_window: Duration::from_secs(10),
            ..CtcpConfig::default()
        };
        let t0 = Instant::now();
        let mut g = FloodGuard::default();
        assert_eq!(g.check(&cfg, t0), Verdict::Answer);
        assert_eq!(g.check(&cfg, t0), Verdict::Answer);
        assert_eq!(g.check(&cfg, t0), Verdict::Flooded);
        assert_eq!(g.check(&cfg, t0 + Duration::from_secs(9)), Verdict::Quiet);
        // Over: counting starts afresh.
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(g.check(&cfg, t1), Verdict::Answer);
        // Spread out, never a flood.
        assert_eq!(g.check(&cfg, t1 + Duration::from_secs(6)), Verdict::Answer);
        assert_eq!(g.check(&cfg, t1 + Duration::from_secs(12)), Verdict::Answer);
    }
}
