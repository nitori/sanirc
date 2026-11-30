//! Load benchmark: drives the core directly, with no sockets, and reports
//! how many inputs per second it handles and how many lines it hands out.
//!
//! `cargo run --release -p sanircd-core --example load [clients] [caps]`
//!
//! With `caps`, every other client enables `server-time` and `message-tags`,
//! so broadcasts are rendered in two variants.
//!
//! Output lines are counted and dropped, so this measures the core alone:
//! state changes, recipient selection, encoding and queueing.

use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant, SystemTime};

use sanircd_core::proto::Message;
use sanircd_core::{Output, Server, ServerConfig, SessionId, Time};

struct Bench {
    server: Server,
    lines: u64,
    bytes: u64,
}

fn now() -> Time {
    let unix_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    Time {
        instant: Instant::now(),
        unix_ms,
    }
}

impl Bench {
    fn send(&mut self, id: u64, line: &str) {
        let msg = Message::parse(line.as_bytes()).expect("valid line");
        self.server.message(SessionId(id), msg, now());
        self.drain();
    }

    fn drain(&mut self) {
        while let Some(out) = self.server.poll_output() {
            if let Output::Send { line, .. } = out {
                self.lines += 1;
                self.bytes += line.len() as u64;
            }
        }
    }

    fn reset(&mut self) {
        self.lines = 0;
        self.bytes = 0;
    }
}

fn report(what: &str, inputs: u64, lines: u64, took: Duration) {
    let secs = took.as_secs_f64();
    println!(
        "{what:<34} {inputs:>8} inputs in {:>8.1} ms: {:>10.0} inputs/s, {:>11.0} lines/s",
        secs * 1000.0,
        inputs as f64 / secs,
        lines as f64 / secs,
    );
}

fn main() {
    let clients: u64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(10_000);
    let caps = std::env::args().nth(2).is_some_and(|a| a == "caps");
    let mut config = ServerConfig::new("irc.bench", "Bench", 0);
    // Ample limits: the benchmark joins many channels per client.
    config.limits.channels_per_client = 1000;
    let mut b = Bench {
        server: Server::new(config),
        lines: 0,
        bytes: 0,
    };

    // Registration.
    let start = Instant::now();
    for id in 0..clients {
        let ip = IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + id as u32));
        b.server.connected(SessionId(id), ip, false, now());
        let tagged = caps && id % 2 == 1;
        if tagged {
            b.send(id, "CAP REQ :server-time message-tags");
        }
        b.send(id, &format!("NICK u{id}"));
        b.send(id, &format!("USER u{id} 0 * :User {id}"));
        if tagged {
            b.send(id, "CAP END");
        }
    }
    report("register", clients * 2, b.lines, start.elapsed());

    // Channels of mixed sizes: one of 5000, one of 1000, ten of 100, a
    // hundred of 10 (all capped at the number of clients).
    let mut channels: Vec<(String, u64)> = vec![("#c5000".into(), 5000), ("#c1000".into(), 1000)];
    channels.extend((0..10).map(|i| (format!("#c100-{i}"), 100)));
    channels.extend((0..100).map(|i| (format!("#c10-{i}"), 10)));
    for (name, size) in &channels {
        let size = (*size).min(clients);
        b.reset();
        let start = Instant::now();
        for id in 0..size {
            b.send(id, &format!("JOIN {name}"));
        }
        if size >= 1000 {
            report(
                &format!("join {name} ({size} members)"),
                size,
                b.lines,
                start.elapsed(),
            );
        }
    }

    // Messages into each size of channel.
    let text = "PRIVMSG {} :The quick brown fox jumps over the lazy dog, again and again.";
    for (label, name, size, count) in [
        ("privmsg to 5000", "#c5000", 5000u64, 2_000u64),
        ("privmsg to 1000", "#c1000", 1000, 10_000),
        ("privmsg to 100", "#c100-0", 100, 50_000),
        ("privmsg to 10", "#c10-0", 10, 200_000),
    ] {
        let size = size.min(clients);
        let line = text.replace("{}", name);
        b.reset();
        let start = Instant::now();
        for i in 0..count {
            b.send(i % size, &line);
        }
        report(label, count, b.lines, start.elapsed());
    }

    // Private messages between users.
    b.reset();
    let start = Instant::now();
    let count = 200_000;
    for i in 0..count {
        let to = (i * 7919 + 1) % clients;
        b.send(
            i % clients,
            &format!("PRIVMSG u{to} :hello there, how are you?"),
        );
    }
    report("privmsg user to user", count, b.lines, start.elapsed());

    // Nick changes, which go to everyone sharing a channel.
    b.reset();
    let start = Instant::now();
    let count = 2_000u64.min(clients);
    for id in 0..count {
        b.send(id, &format!("NICK n{id}"));
    }
    report(
        "nick change (in big channels)",
        count,
        b.lines,
        start.elapsed(),
    );
}
