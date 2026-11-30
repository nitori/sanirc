//! The server state machine: inputs in, outputs out.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use sanirc_proto::{Casemapping, ChanModes, IrcKey, Message, Prefix};

use crate::channel::Channel;
use crate::client::Client;
use crate::commands;
use crate::config::ServerConfig;
use crate::modes;

/// Nicks and channel names compare case-insensitively on ASCII letters only.
pub const CASEMAPPING: Casemapping = Casemapping::Ascii;

pub fn key(name: &str) -> IrcKey {
    CASEMAPPING.key(name.as_bytes())
}

/// Chosen by the driver, unique for the server's lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u64);

/// The current time, an input like everything else.
#[derive(Clone, Copy, Debug)]
pub struct Time {
    /// Monotonic, for timers.
    pub instant: Instant,
    /// Wall clock (Unix seconds), for topic and creation times.
    pub unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// One encoded line, CRLF included. The same bytes are shared between
    /// all recipients of a broadcast.
    Send { to: ClientId, line: Arc<[u8]> },
    /// Close the connection once the lines before this are written.
    Close { client: ClientId },
    /// Something worth a line in the server log.
    Log(String),
}

pub struct Server {
    pub(crate) config: ServerConfig,
    pub(crate) clients: BTreeMap<ClientId, Client>,
    pub(crate) nicks: HashMap<IrcKey, ClientId>,
    pub(crate) channels: BTreeMap<IrcKey, Channel>,
    pub(crate) chanmodes: ChanModes,
    pub(crate) prefix: Prefix,
    out: VecDeque<Output>,
}

impl Server {
    pub fn new(config: ServerConfig) -> Self {
        let (chanmodes, prefix) = modes::parser_tables();
        Self {
            config,
            clients: BTreeMap::new(),
            nicks: HashMap::new(),
            channels: BTreeMap::new(),
            chanmodes,
            prefix,
            out: VecDeque::new(),
        }
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// A new connection from `ip`.
    pub fn connected(&mut self, id: ClientId, ip: IpAddr, now: Time) {
        self.clients.insert(id, Client::new(id, ip, now.instant));
    }

    /// A message from a client. The driver has checked it is valid UTF-8 and
    /// within the length limits.
    pub fn message(&mut self, id: ClientId, msg: Message, now: Time) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        client.last_recv = now.instant;
        client.ping_sent = None;
        commands::dispatch(self, id, &msg, now);
    }

    /// A line that was too long (`417`); it was not processed.
    pub fn input_too_long(&mut self, id: ClientId, now: Time) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.last_recv = now.instant;
            client.ping_sent = None;
            self.numeric(
                id,
                sanirc_proto::numeric::ERR_INPUTTOOLONG,
                ["Input line was too long"],
            );
        }
    }

    /// A line whose command could not be parsed (`421`).
    pub fn unknown_command(&mut self, id: ClientId, token: &str, now: Time) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.last_recv = now.instant;
            client.ping_sent = None;
            commands::unknown(self, id, token);
        }
    }

    /// The connection is gone (closed by the client, an error, or the driver).
    pub fn disconnected(&mut self, id: ClientId, reason: &str, _now: Time) {
        self.remove_client(id, reason, None);
    }

    /// Registration and ping timeouts; call at [`next_deadline`](Self::next_deadline).
    pub fn timeout(&mut self, now: Time) {
        let limits = &self.config.limits;
        let mut expired = Vec::new();
        let mut ping = Vec::new();
        for c in self.clients.values() {
            if !c.registered {
                if now.instant >= c.connected_at + limits.registration_timeout {
                    expired.push((c.id, "Registration timed out".to_string()));
                }
            } else if let Some(sent) = c.ping_sent {
                if now.instant >= sent + limits.ping_timeout {
                    let secs = (now.instant - c.last_recv).as_secs();
                    expired.push((c.id, format!("Ping timeout: {secs} seconds")));
                }
            } else if now.instant >= c.last_recv + limits.ping_interval {
                ping.push(c.id);
            }
        }
        for id in ping {
            let name = self.config.name.clone();
            self.send_to(id, None, "PING", [name.as_str()]);
            if let Some(c) = self.clients.get_mut(&id) {
                c.ping_sent = Some(now.instant);
            }
        }
        for (id, reason) in expired {
            self.remove_client(id, &reason, Some(&reason));
        }
    }

    /// When [`timeout`](Self::timeout) next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        let limits = &self.config.limits;
        self.clients
            .values()
            .map(|c| {
                if !c.registered {
                    c.connected_at + limits.registration_timeout
                } else if let Some(sent) = c.ping_sent {
                    sent + limits.ping_timeout
                } else {
                    c.last_recv + limits.ping_interval
                }
            })
            .min()
    }

    /// Close every connection with `ERROR :<reason>`.
    pub fn shutdown(&mut self, reason: &str) {
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            self.error(id, reason);
            self.out.push_back(Output::Close { client: id });
        }
        self.clients.clear();
        self.nicks.clear();
        self.channels.clear();
    }

    pub fn poll_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    // ---- shared helpers for the command handlers ----

    pub(crate) fn push(&mut self, out: Output) {
        self.out.push_back(out);
    }

    pub(crate) fn log(&mut self, text: String) {
        self.out.push_back(Output::Log(text));
    }

    pub(crate) fn send_line(&mut self, to: ClientId, line: &Arc<[u8]>) {
        self.out.push_back(Output::Send {
            to,
            line: Arc::clone(line),
        });
    }

    /// `ERROR :Closing Link: <host> (<reason>)`.
    pub(crate) fn error(&mut self, id: ClientId, reason: &str) {
        let Some(c) = self.clients.get(&id) else {
            return;
        };
        let text = format!("Closing Link: {} ({reason})", c.host);
        self.send_to(id, None, "ERROR", [text.as_str()]);
    }

    pub(crate) fn client(&self, id: ClientId) -> &Client {
        &self.clients[&id]
    }

    pub(crate) fn client_mut(&mut self, id: ClientId) -> &mut Client {
        self.clients.get_mut(&id).expect("known client")
    }

    pub(crate) fn find_nick(&self, nick: &str) -> Option<ClientId> {
        self.nicks.get(&key(nick)).copied()
    }

    /// Everyone sharing a channel with `id`, without `id` itself.
    pub(crate) fn neighbours(&self, id: ClientId) -> BTreeSet<ClientId> {
        let mut out = BTreeSet::new();
        for k in &self.clients[&id].channels {
            if let Some(ch) = self.channels.get(k) {
                out.extend(ch.members.keys().copied());
            }
        }
        out.remove(&id);
        out
    }

    pub(crate) fn shares_channel(&self, a: ClientId, b: ClientId) -> bool {
        self.clients[&a]
            .channels
            .iter()
            .any(|k| self.channels.get(k).is_some_and(|ch| ch.is_member(b)))
    }

    /// Take `id` out of a channel, deleting the channel when it empties.
    pub(crate) fn leave_channel(&mut self, id: ClientId, chan: &IrcKey) {
        if let Some(ch) = self.channels.get_mut(chan) {
            ch.members.remove(&id);
            if ch.members.is_empty() {
                self.channels.remove(chan);
            }
        }
        if let Some(c) = self.clients.get_mut(&id) {
            c.channels.retain(|k| k != chan);
        }
    }

    /// Remove a client: QUIT to everyone sharing a channel, free its nick,
    /// and with `error` send `ERROR` and close the connection.
    pub(crate) fn remove_client(&mut self, id: ClientId, reason: &str, error: Option<&str>) {
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        if client.registered {
            let prefix = client.prefix();
            let line = self.line(Some(&prefix), "QUIT", [reason]);
            for to in self.neighbours(id) {
                self.send_line(to, &line);
            }
            self.log(format!("{prefix} quit: {reason}"));
        }
        if let Some(err) = error {
            self.error(id, err);
            self.push(Output::Close { client: id });
        }
        let client = self.clients.remove(&id).expect("checked above");
        for chan in &client.channels {
            if let Some(ch) = self.channels.get_mut(chan) {
                ch.members.remove(&id);
                if ch.members.is_empty() {
                    self.channels.remove(chan);
                }
            }
        }
        for ch in self.channels.values_mut() {
            ch.invites.remove(&id);
        }
        if let Some(nick) = &client.nick
            && self.nicks.get(&key(nick)) == Some(&id)
        {
            self.nicks.remove(&key(nick));
        }
    }
}
