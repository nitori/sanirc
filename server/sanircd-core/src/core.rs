//! The server's state and the helpers command handlers and modules share:
//! lookups, delivery, joining and leaving, removing sessions and users.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
use std::time::Instant;

use sanirc_proto::numeric::{RPL_MONOFFLINE, RPL_MONONLINE};
use sanirc_proto::{Casemapping, ChanModes, IrcKey, Prefix, Tags};

use crate::caps::{CapId, CapRegistry, CapSet, ECHO_MESSAGE, RENDER_CAPS};
use crate::channel::Channel;
use crate::config::ServerConfig;
use crate::modes;
use crate::module::{HookCall, Job};
use crate::reply::Event;
use crate::server::{JobId, Output, SessionId, Time, UserId};
use crate::session::Session;
use crate::user::User;

/// Nicks and channel names compare case-insensitively on ASCII letters only.
pub const CASEMAPPING: Casemapping = Casemapping::Ascii;

pub fn key(name: &str) -> IrcKey {
    CASEMAPPING.key(name.as_bytes())
}

/// A nick or channel name folded under the server's casemapping, for
/// modules that keep their own tables (accounts).
pub fn casefold(name: &str) -> String {
    String::from_utf8(CASEMAPPING.fold(name.as_bytes())).expect("ASCII folding keeps UTF-8 valid")
}

/// A hasher for the server's own IDs: sequential counters no client
/// chooses, so the value itself is a good enough hash (and far cheaper than
/// SipHash on the delivery path).
#[derive(Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }

    fn write_u64(&mut self, n: u64) {
        // Spread sequential IDs over the buckets' high bits too.
        self.0 = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

pub type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;
pub type IdSet<K> = HashSet<K, BuildHasherDefault<IdHasher>>;

/// Who started a job.
pub enum JobOwner {
    Module(usize),
    Core(CoreJob),
}

/// The core's own jobs.
pub enum CoreJob {
    /// Checking an OPER password; the result is a `bool`.
    Oper { session: SessionId, name: String },
    /// Reading the configuration again; the result is a
    /// `Result<Reload, String>`. `by`: the operator's session (`None`:
    /// SIGHUP).
    Rehash { by: Option<SessionId> },
    /// Saving a K-line change; the result is a `Result<(), String>`.
    SaveBan { what: String },
}

/// A nick someone used, for WHOWAS.
pub struct WhowasEntry {
    pub nick: String,
    pub user: String,
    pub host: String,
    pub realname: String,
    /// Unix seconds.
    pub left_at: i64,
}

/// One address's connections, for the per-IP limits.
#[derive(Default)]
pub struct AddressUse {
    pub open: usize,
    /// When connections were accepted, within the last minute.
    pub recent: VecDeque<Instant>,
}

/// Registered users (pseudo-users not included), kept up to date for LUSERS.
#[derive(Default)]
pub struct Counts {
    pub registered: usize,
    pub invisible: usize,
}

pub struct Core {
    pub config: ServerConfig,
    pub sessions: IdMap<SessionId, Session>,
    /// Iteration order is arbitrary: sort where output order matters.
    pub users: IdMap<UserId, User>,
    pub nicks: HashMap<IrcKey, UserId>,
    pub channels: BTreeMap<IrcKey, Channel>,
    pub chanmodes: ChanModes,
    pub prefix: Prefix,
    pub caps: CapRegistry,
    /// ISUPPORT tokens modules contribute.
    pub module_isupport: Vec<String>,
    pub counts: Counts,
    /// Per address (IPv6: per network): open connections and recent
    /// connects, for the per-IP limits.
    pub addresses: HashMap<std::net::IpAddr, AddressUse>,
    /// The time of the input being handled.
    pub now: Time,
    /// The client-only tags (`+…`) of the message being handled, for
    /// commands that relay them (PRIVMSG, NOTICE, TAGMSG).
    pub input_tags: Tags,
    pub out: VecDeque<Output>,
    /// Module notifications, run after the current input (so nothing
    /// re-enters a module while it is running).
    pub hooks: VecDeque<HookCall>,
    /// Who started each pending job, and so gets its result.
    pub jobs: HashMap<JobId, JobOwner>,
    /// Reads the configuration again for `REHASH`, with the file's name.
    pub reloader: Option<(String, crate::config::Reloader)>,
    /// MONITOR: who watches which nick.
    pub monitors: HashMap<IrcKey, IdSet<UserId>>,
    /// WHOWAS history, newest first.
    pub whowas: VecDeque<WhowasEntry>,
    /// Server bans, in the order they were set.
    pub klines: Vec<crate::config::Kline>,
    /// Where K-line changes are saved.
    pub ban_store: Option<crate::config::BanStore>,
    /// Module timers: (when, sequence, module, token), earliest first.
    timers: BinaryHeap<Reverse<(Instant, u64, usize, u64)>>,
    next_timer: u64,
    next_user: u64,
    pub(crate) next_job: u64,
    next_msgid: u64,
    /// Batch references (`labeled-response`).
    pub(crate) next_batch: u64,
    /// Labels that jobs answer (`labeled-response`).
    pub(crate) job_labels: HashMap<JobId, crate::label::Label>,
}

impl Core {
    pub fn new(config: ServerConfig) -> Self {
        let (chanmodes, prefix) = modes::parser_tables();
        let now = Time {
            instant: Instant::now(),
            unix_ms: config.created_unix * 1000,
        };
        Self {
            config,
            sessions: IdMap::default(),
            users: IdMap::default(),
            nicks: HashMap::new(),
            channels: BTreeMap::new(),
            chanmodes,
            prefix,
            caps: CapRegistry::new(),
            module_isupport: Vec::new(),
            counts: Counts::default(),
            addresses: HashMap::new(),
            now,
            input_tags: Tags::new(),
            out: VecDeque::new(),
            hooks: VecDeque::new(),
            jobs: HashMap::new(),
            reloader: None,
            monitors: HashMap::new(),
            whowas: VecDeque::new(),
            klines: Vec::new(),
            ban_store: None,
            timers: BinaryHeap::new(),
            next_timer: 0,
            next_user: 1,
            next_job: 1,
            next_msgid: 1,
            next_batch: 1,
            job_labels: HashMap::new(),
        }
    }

    // ---- lookups ----

    pub fn session(&self, id: SessionId) -> &Session {
        &self.sessions[&id]
    }

    pub fn session_mut(&mut self, id: SessionId) -> &mut Session {
        self.sessions.get_mut(&id).expect("known session")
    }

    pub fn user(&self, id: UserId) -> &User {
        &self.users[&id]
    }

    pub fn user_mut(&mut self, id: UserId) -> &mut User {
        self.users.get_mut(&id).expect("known user")
    }

    /// The user behind a session.
    pub fn user_of(&self, id: SessionId) -> &User {
        &self.users[&self.sessions[&id].user]
    }

    pub fn find_nick(&self, nick: &str) -> Option<UserId> {
        self.nicks.get(&key(nick)).copied()
    }

    /// Everyone sharing a channel with `id`, without `id` itself, each once.
    pub fn neighbours(&self, id: UserId) -> Vec<UserId> {
        let channels = &self.users[&id].channels;
        if let [only] = channels.as_slice() {
            // One channel: its members are unique already.
            return self.channels.get(only).map_or_else(Vec::new, |ch| {
                ch.members.keys().copied().filter(|&u| u != id).collect()
            });
        }
        let mut seen = IdSet::default();
        seen.insert(id);
        let mut out = Vec::new();
        for k in channels {
            if let Some(ch) = self.channels.get(k) {
                out.extend(ch.members.keys().copied().filter(|&u| seen.insert(u)));
            }
        }
        out
    }

    pub fn shares_channel(&self, a: UserId, b: UserId) -> bool {
        self.users[&a]
            .channels
            .iter()
            .any(|k| self.channels.get(k).is_some_and(|ch| ch.is_member(b)))
    }

    // ---- delivery ----

    /// The sessions of these users.
    pub fn sessions_of(&self, users: impl IntoIterator<Item = UserId>) -> Vec<SessionId> {
        users
            .into_iter()
            .filter_map(|u| self.users.get(&u))
            .flat_map(|u| u.sessions.iter().copied())
            .collect()
    }

    /// Only the sessions that enabled `cap`.
    pub fn with_cap(&self, sessions: Vec<SessionId>, cap: CapId) -> Vec<SessionId> {
        let mut sessions = sessions;
        sessions.retain(|s| self.sessions.get(s).is_some_and(|s| s.caps.has(cap)));
        sessions
    }

    /// The sessions of a channel's members, except those of `except`.
    pub fn channel_sessions(&self, chan: &IrcKey, except: Option<UserId>) -> Vec<SessionId> {
        let Some(ch) = self.channels.get(chan) else {
            return Vec::new();
        };
        self.sessions_of(ch.members.keys().copied().filter(|&u| Some(u) != except))
    }

    /// Where the sender's own copy of a message goes: its other sessions
    /// (multi-client), and the sending session with `echo-message`.
    pub fn echo_sessions(&self, sender: UserId, origin: Option<SessionId>) -> Vec<SessionId> {
        self.users[&sender]
            .sessions
            .iter()
            .copied()
            .filter(|&s| Some(s) != origin || self.sessions[&s].caps.has(ECHO_MESSAGE))
            .collect()
    }

    /// Render `event` for each session and queue it. Sessions with the same
    /// rendering-relevant capabilities share the encoded line.
    pub fn deliver(&mut self, event: &Event, to: impl IntoIterator<Item = SessionId>) {
        let mut rendered: Vec<(CapSet, Arc<[u8]>)> = Vec::new();
        for id in to {
            let Some(session) = self.sessions.get(&id) else {
                continue;
            };
            let key = session.caps.intersect(RENDER_CAPS);
            let line = match rendered.iter().find(|(k, _)| *k == key) {
                Some((_, line)) => Arc::clone(line),
                None => {
                    let line = event.render(key);
                    rendered.push((key, Arc::clone(&line)));
                    line
                }
            };
            self.out.push_back(Output::Send { to: id, line });
        }
    }

    pub fn log(&mut self, text: String) {
        self.out.push_back(Output::Log(text));
    }

    /// `ERROR :Closing Link: <host> (<reason>)`.
    pub fn error(&mut self, id: SessionId, reason: &str) {
        let text = format!("Closing Link: {} ({reason})", self.user_of(id).host);
        self.reply(id, None, "ERROR", [text.as_str()]);
    }

    pub fn next_msgid(&mut self) -> String {
        let id = format!("{:x}-{:x}", self.config.created_unix, self.next_msgid);
        self.next_msgid += 1;
        id
    }

    pub fn schedule(&mut self, at: Instant, module: usize, token: u64) {
        self.timers
            .push(Reverse((at, self.next_timer, module, token)));
        self.next_timer += 1;
    }

    pub fn next_timer(&self) -> Option<Instant> {
        self.timers.peek().map(|Reverse((at, ..))| *at)
    }

    /// The next timer due at `now`: (module, token).
    pub fn pop_due_timer(&mut self, now: Instant) -> Option<(usize, u64)> {
        let Reverse((at, _, module, token)) = *self.timers.peek()?;
        if at > now {
            return None;
        }
        self.timers.pop();
        Some((module, token))
    }

    pub fn spawn_job(&mut self, module: usize, job: Job) -> JobId {
        self.spawn_job_for(JobOwner::Module(module), job)
    }

    pub fn spawn_job_for(&mut self, owner: JobOwner, job: Job) -> JobId {
        let id = JobId(self.next_job);
        self.next_job += 1;
        self.jobs.insert(id, owner);
        self.out.push_back(Output::Job { id, job });
        id
    }

    /// Tell those who MONITOR `nick` that it is online now (with its
    /// `nick!user@host`) or offline.
    pub fn monitor_notify(&mut self, nick: &str, online: Option<&str>) {
        let Some(watchers) = self.monitors.get(&key(nick)) else {
            return;
        };
        let mut watchers: Vec<UserId> = watchers.iter().copied().collect();
        watchers.sort_unstable();
        for session in self.sessions_of(watchers) {
            match online {
                Some(prefix) => self.numeric(session, RPL_MONONLINE, [prefix]),
                None => self.numeric(session, RPL_MONOFFLINE, [nick]),
            }
        }
    }

    /// Keep a user's current nick for WHOWAS (it quits or changes nick).
    pub fn remember_whowas(&mut self, id: UserId) {
        let Some(u) = self
            .users
            .get(&id)
            .filter(|u| u.registered && u.pseudo.is_none())
        else {
            return;
        };
        let entry = WhowasEntry {
            nick: u.nick().to_string(),
            user: u.user.clone().unwrap_or_default(),
            host: u.host.clone(),
            realname: u.realname.clone(),
            left_at: self.now.unix(),
        };
        self.whowas.push_front(entry);
        self.whowas.truncate(self.config.limits.whowas);
    }

    // ---- users and sessions ----

    pub fn new_user(&mut self, host: String) -> UserId {
        let id = UserId(self.next_user);
        self.next_user += 1;
        self.users.insert(id, User::new(id, host, self.now.instant));
        id
    }

    pub fn mark_registered(&mut self, id: UserId) {
        let now = self.now;
        let u = self.user_mut(id);
        if u.registered {
            return;
        }
        u.registered = true;
        u.signon = now.unix();
        u.last_active = now.instant;
        let invisible = u.invisible;
        if u.pseudo.is_none() {
            self.counts.registered += 1;
            if invisible {
                self.counts.invisible += 1;
            }
        }
    }

    pub fn set_invisible(&mut self, id: UserId, on: bool) {
        let u = self.user_mut(id);
        if u.invisible == on {
            return;
        }
        u.invisible = on;
        if u.registered && u.pseudo.is_none() {
            if on {
                self.counts.invisible += 1;
            } else {
                self.counts.invisible -= 1;
            }
        }
    }

    /// Take a user out of a channel, deleting the channel when it empties.
    pub fn leave_channel(&mut self, id: UserId, chan: &IrcKey) {
        if let Some(ch) = self.channels.get_mut(chan) {
            ch.members.remove(&id);
            if ch.members.is_empty() {
                self.channels.remove(chan);
            }
        }
        if let Some(u) = self.users.get_mut(&id) {
            u.channels.retain(|k| k != chan);
        }
    }

    /// Close a session: with `error`, send `ERROR` and close the connection.
    /// A user left without sessions is removed (QUIT to its neighbours).
    pub fn remove_session(&mut self, id: SessionId, reason: &str, error: Option<&str>) {
        let Some(session) = self.sessions.get(&id) else {
            return;
        };
        let uid = session.user;
        if let Some(key) = session.counted
            && let Some(addr) = self.addresses.get_mut(&key)
        {
            addr.open = addr.open.saturating_sub(1);
        }
        if let Some(err) = error {
            self.error(id, err);
            self.out.push_back(Output::Close { session: id });
        }
        self.sessions.remove(&id);
        self.hooks.push_back(HookCall::SessionClosed {
            session: id,
            user: uid,
            reason: reason.to_string(),
        });
        let u = self.user_mut(uid);
        u.sessions.retain(|&s| s != id);
        if u.sessions.is_empty() {
            self.remove_user(uid, reason);
        }
    }

    /// Remove a user: QUIT to everyone sharing a channel, out of its
    /// channels, nick freed.
    pub fn remove_user(&mut self, id: UserId, reason: &str) {
        let Some(user) = self.users.get(&id) else {
            return;
        };
        if user.registered {
            let prefix = user.prefix();
            let event = self.event_from(id, "QUIT", [reason]);
            let to = self.sessions_of(self.neighbours(id));
            self.deliver(&event, to);
            self.log(format!("{prefix} quit: {reason}"));
            self.remember_whowas(id);
        }
        let user = self.users.remove(&id).expect("checked above");
        for target in &user.monitoring {
            let k = key(target);
            if let Some(watchers) = self.monitors.get_mut(&k) {
                watchers.remove(&id);
                if watchers.is_empty() {
                    self.monitors.remove(&k);
                }
            }
        }
        if user.registered {
            self.monitor_notify(user.nick(), None);
        }
        if user.registered && user.pseudo.is_none() {
            self.counts.registered -= 1;
            if user.invisible {
                self.counts.invisible -= 1;
            }
        }
        for chan in &user.channels {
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
        if let Some(nick) = &user.nick
            && self.nicks.get(&key(nick)) == Some(&id)
        {
            self.nicks.remove(&key(nick));
        }
    }
}
