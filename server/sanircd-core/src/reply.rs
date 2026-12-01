//! Building lines: events and their rendering per recipient, encoding with
//! length fitting, numerics, and the replies several commands share (welcome
//! burst, MOTD, LUSERS, NAMES).

use std::sync::Arc;

use sanirc_proto::numeric::*;
use sanirc_proto::{Command, Message, Source, Tags};

use crate::caps::{
    ACCOUNT_TAG, AWAY_NOTIFY, CHGHOST, CapId, CapSet, EXTENDED_JOIN, MESSAGE_TAGS, MULTI_PREFIX,
    SERVER_TIME, USERHOST_IN_NAMES,
};
use crate::core::Core;
use crate::modes;
use crate::rank;
use crate::server::{SessionId, UserId};

/// The longest line, CRLF included, without tags.
pub const MAX_LINE: usize = 512;

/// At most this many tokens per `005` line.
const ISUPPORT_PER_LINE: usize = 13;

/// Verbs with a free text parameter, and its position. When it is there (as
/// the last parameter) it always gets the `:` of a trailing parameter, as
/// clients are used to, even when it is one word.
const TEXT_VERBS: &[(&str, usize)] = &[
    ("AWAY", 0),
    ("CAP", 2),
    ("ERROR", 0),
    // extended-join: the real name.
    ("JOIN", 2),
    ("KICK", 2),
    ("NOTICE", 1),
    ("PART", 1),
    ("PONG", 1),
    ("PRIVMSG", 1),
    ("QUIT", 0),
    ("SETNAME", 0),
    ("TOPIC", 1),
    ("WALLOPS", 0),
];

/// Numerics whose last parameter is a value, not text: no forced `:`.
const VALUE_NUMERICS: &[u16] = &[
    RPL_MYINFO,
    RPL_CHANNELMODEIS,
    RPL_CREATIONTIME,
    RPL_TOPICWHOTIME,
    RPL_INVITING,
    RPL_BANLIST,
    RPL_EXCEPTLIST,
    RPL_INVITELIST,
];

/// Verbs whose last parameter is always a description, however many come
/// before it: standard replies, and the account-registration replies.
const TEXT_LAST_VERBS: &[&str] = &["FAIL", "WARN", "NOTE", "REGISTER", "VERIFY"];

fn text_last(command: &Command, params: usize) -> bool {
    match command {
        Command::Verb(v) => {
            (params > 0 && TEXT_LAST_VERBS.contains(&v.as_str()))
                || TEXT_VERBS
                    .iter()
                    .any(|&(verb, at)| verb == v && at + 1 == params)
        }
        Command::Numeric(n) => params > 0 && !VALUE_NUMERICS.contains(n),
    }
}

/// Something to send: a line before rendering. One event goes to many
/// recipients; each gets it rendered for its capabilities (tags now, other
/// shapes later), and recipients with the same relevant capabilities share
/// the encoded bytes.
#[derive(Clone, Debug)]
pub struct Event {
    pub source: Option<String>,
    pub command: Command,
    pub params: Vec<String>,
    /// Server time in Unix milliseconds (`server-time`).
    pub time_ms: i64,
    /// Set on events users cause (messages, joins, …), not on replies.
    pub msgid: Option<String>,
    /// The source user's account (`account-tag`).
    pub account: Option<String>,
    /// Other parameters for sessions with a capability, e.g. JOIN with
    /// account and real name for `extended-join`.
    pub alt: Option<(CapId, Vec<String>)>,
    /// Client-only tags (`+…`) relayed from the sender (`message-tags`).
    pub client_tags: Tags,
}

impl Event {
    /// The line as a session with `caps` gets it.
    pub fn render(&self, caps: CapSet) -> Arc<[u8]> {
        let mut tags = Tags::new();
        if caps.has(SERVER_TIME) {
            tags.insert("time", Some(server_time(self.time_ms)));
        }
        if caps.has(MESSAGE_TAGS) {
            if let Some(id) = &self.msgid {
                tags.insert("msgid", Some(id.clone()));
            }
            for tag in self.client_tags.iter() {
                tags.insert(tag.key.clone(), tag.value.clone());
            }
        }
        if caps.has(ACCOUNT_TAG)
            && let Some(account) = &self.account
        {
            tags.insert("account", Some(account.clone()));
        }
        let params = match &self.alt {
            Some((cap, alt)) if caps.has(*cap) => alt.clone(),
            _ => self.params.clone(),
        };
        encode(self.source.as_deref(), self.command.clone(), params, tags)
    }
}

/// Encode a line. Middle parameters are made safe (cut at a space, no leading
/// `:`, `*` when empty), so a value echoed from a client can't break the line.
/// The last parameter is cut, on a character boundary, so the line without
/// its tags fits in [`MAX_LINE`]. Text (see [`TEXT_VERBS`]) is always sent as
/// a trailing parameter.
pub fn encode(
    source: Option<&str>,
    command: Command,
    params: Vec<String>,
    tags: Tags,
) -> Arc<[u8]> {
    let force_trailing = text_last(&command, params.len());
    let last = params.len().saturating_sub(1);
    let params = params
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let p = if i < last { middle(p) } else { p };
            p.replace(['\r', '\n', '\0'], "").into_bytes()
        })
        .collect();
    let mut msg = Message {
        tags,
        source: source.map(Source::new),
        command,
        params,
    };
    // Everything that could fail to encode was made safe above (tag keys are
    // the server's own).
    let mut bytes = msg.encode().expect("sanitised line encodes");
    // `@tags ` doesn't count towards the 512 bytes.
    let tags_len = if msg.tags.is_empty() {
        0
    } else {
        bytes.iter().position(|&b| b == b' ').map_or(0, |p| p + 1)
    };
    let max = MAX_LINE + tags_len - usize::from(force_trailing);
    while bytes.len() > max {
        let excess = bytes.len() - max;
        let Some(last) = msg.params.last_mut().filter(|p| !p.is_empty()) else {
            break;
        };
        let mut keep = last.len().saturating_sub(excess);
        while keep > 0 && last[keep] & 0xC0 == 0x80 {
            keep -= 1;
        }
        last.truncate(keep);
        bytes = msg.encode().expect("sanitised line encodes");
    }
    if force_trailing && let Some(last) = msg.params.last() {
        let has_colon = last.is_empty() || last.contains(&b' ') || last.starts_with(b":");
        if !has_colon {
            // `… <last>\r\n` → `… :<last>\r\n`
            let at = bytes.len() - 2 - last.len();
            bytes.insert(at, b':');
        }
    }
    bytes.into()
}

fn middle(p: String) -> String {
    let p = p
        .split(' ')
        .next()
        .unwrap_or_default()
        .trim_start_matches(':');
    if p.is_empty() { "*".into() } else { p.into() }
}

pub fn strings<I>(params: I) -> Vec<String>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    params.into_iter().map(|p| p.as_ref().to_string()).collect()
}

impl Core {
    /// An event caused by a user (or a pseudo-user): it gets a message ID.
    pub(crate) fn user_event<I>(&mut self, source: &str, verb: &str, params: I) -> Event
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let msgid = self.next_msgid();
        Event {
            source: Some(source.to_string()),
            command: Command::verb(verb),
            params: strings(params),
            time_ms: self.now.unix_ms,
            msgid: Some(msgid),
            account: None,
            alt: None,
            client_tags: Tags::new(),
        }
    }

    /// An event caused by a user: its prefix as the source, its account
    /// for `account-tag`, and a message ID.
    pub(crate) fn event_from<I>(&mut self, user: UserId, verb: &str, params: I) -> Event
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let u = self.user(user);
        let (prefix, account) = (u.prefix(), u.account.clone());
        let mut event = self.user_event(&prefix, verb, params);
        event.account = account;
        event
    }

    /// A server notice (`*** Notice -- …`) to every user with `+s`, and the
    /// log.
    pub(crate) fn server_notice(&mut self, text: &str) {
        self.log(format!("server notice: {text}"));
        let mut to: Vec<(UserId, String, Vec<SessionId>)> = self
            .users
            .values()
            .filter(|u| u.snotices)
            .map(|u| (u.id, u.nick().to_string(), u.sessions.clone()))
            .collect();
        to.sort_unstable_by_key(|(id, ..)| *id);
        let line = format!("*** Notice -- {text}");
        for (_, nick, sessions) in to {
            for session in sessions {
                self.reply(session, None, "NOTICE", [nick.as_str(), line.as_str()]);
            }
        }
    }

    /// `:prefix JOIN #chan`, with account and real name for `extended-join`.
    pub(crate) fn join_event(&mut self, user: UserId, channel: &str) -> Event {
        let mut event = self.event_from(user, "JOIN", [channel]);
        let u = self.user(user);
        let account = u.account.clone().unwrap_or_else(|| "*".into());
        event.alt = Some((
            EXTENDED_JOIN,
            vec![channel.to_string(), account, u.realname.clone()],
        ));
        event
    }

    /// Change a user's user name and host (`chghost`). Those with the
    /// capability get `CHGHOST`; neighbours without it see the user quit and
    /// rejoin (with their ranks and away state again), so their copy of the
    /// hostmask stays right. `false` for values that can't be part of a
    /// hostmask.
    pub(crate) fn change_userhost(&mut self, uid: UserId, username: &str, host: &str) -> bool {
        let valid = |s: &str| {
            !s.is_empty()
                && !s.starts_with(':')
                && !s.contains([' ', '!', '@', ',', '*', '?', '\r', '\n', '\0'])
        };
        if !valid(username) || !valid(host) {
            return false;
        }
        let Some(u) = self.users.get(&uid) else {
            return false;
        };
        if u.user.as_deref() == Some(username) && u.host == host {
            return true;
        }
        if !u.registered {
            let u = self.user_mut(uid);
            u.user = Some(username.to_string());
            u.host = host.to_string();
            return true;
        }
        let old = u.prefix();
        let near = self.sessions_of(self.neighbours(uid));
        let mut told = near.clone();
        told.extend(u.sessions.iter().copied());
        let told = self.with_cap(told, CHGHOST);
        let mut rejoin = near;
        rejoin.retain(|s| !self.sessions[s].caps.has(CHGHOST));
        // Both from the old prefix, so built before the change.
        let chghost = self.event_from(uid, "CHGHOST", [username, host]);
        let quit = (!rejoin.is_empty()).then(|| self.event_from(uid, "QUIT", ["Changing host"]));
        let u = self.user_mut(uid);
        u.user = Some(username.to_string());
        u.host = host.to_string();
        let new = u.prefix();
        self.deliver(&chghost, told);
        if let Some(quit) = quit {
            self.deliver(&quit, rejoin.clone());
            let nick = self.user(uid).nick().to_string();
            let away = self.user(uid).away.clone();
            let server = self.config.name.clone();
            for chan in self.user(uid).channels.clone() {
                let Some(ch) = self.channels.get(&chan) else {
                    continue;
                };
                let (name, ranks) = (ch.name.clone(), ch.ranks(uid).unwrap_or_default());
                let mut to = self.channel_sessions(&chan, Some(uid));
                to.retain(|s| rejoin.contains(s));
                if to.is_empty() {
                    continue;
                }
                let join = self.join_event(uid, &name);
                self.deliver(&join, to.clone());
                let letters = ranks.modes();
                if !letters.is_empty() {
                    let mut params = vec![name.clone(), format!("+{letters}")];
                    params.extend(letters.chars().map(|_| nick.clone()));
                    let mode = self.user_event(&server, "MODE", params);
                    self.deliver(&mode, to.clone());
                }
                if let Some(away) = &away {
                    let to = self.with_cap(to, AWAY_NOTIFY);
                    if !to.is_empty() {
                        let event = self.event_from(uid, "AWAY", [away]);
                        self.deliver(&event, to);
                    }
                }
            }
        }
        self.log(format!("{old} is now {new}"));
        true
    }

    /// Tell those who enabled `cap` about a change to `user`: its
    /// neighbours and its own sessions (but not `skip`) get
    /// `:prefix <verb> <params>`. Nothing is built (no msgid used) when nobody
    /// would get it.
    pub(crate) fn notify(
        &mut self,
        user: UserId,
        skip: Option<SessionId>,
        cap: CapId,
        verb: &str,
        params: Vec<String>,
    ) {
        let mut to = self.sessions_of(self.neighbours(user));
        to.extend(
            self.user(user)
                .sessions
                .iter()
                .filter(|&&s| Some(s) != skip),
        );
        let to = self.with_cap(to, cap);
        if !to.is_empty() {
            let event = self.event_from(user, verb, params);
            self.deliver(&event, to);
        }
    }

    /// Recompute a user's cloaks (address, host name) and bring the host
    /// others see in line: with `+x` the host name's cloak, else the
    /// address's; without `+x` (or without cloaking) the real host. The only
    /// place that decides the shown host, so it never passes through an
    /// uncloaked state. Before registration it just sets it; after, the
    /// change goes out as CHGHOST (or quit and rejoin), and the user's own
    /// sessions get `396`.
    pub(crate) fn refresh_host(&mut self, uid: UserId) {
        let Some(u) = self.users.get(&uid) else {
            return;
        };
        let (mut ip_cloak, mut host_cloak) = (None, None);
        if let (Some(c), Some(ip)) = (&self.config.cloak, u.ip) {
            ip_cloak = Some(c.ip(ip));
            if u.real_host != crate::user::host_of(ip) {
                host_cloak = Some(c.host(&u.real_host));
            }
        }
        let cloak = host_cloak.clone().or_else(|| ip_cloak.clone());
        let shown = match cloak {
            Some(cloak) if u.cloaked => cloak,
            _ => u.real_host.clone(),
        };
        let (registered, username, changed) = (u.registered, u.user().to_string(), u.host != shown);
        let u = self.user_mut(uid);
        u.ip_cloak = ip_cloak;
        u.host_cloak = host_cloak;
        if !changed {
            return;
        }
        if !registered {
            u.host = shown;
            return;
        }
        if self.change_userhost(uid, &username, &shown) {
            for session in self.user(uid).sessions.clone() {
                self.numeric(
                    session,
                    RPL_VISIBLEHOST,
                    [shown.as_str(), "is now your displayed host"],
                );
            }
        }
    }

    /// Turn user mode `+x` on or off for a module (services): the user's
    /// sessions get the MODE line, then the host changes. Nothing without
    /// cloaking.
    pub(crate) fn set_cloaked(&mut self, uid: UserId, on: bool) {
        if self.config.cloak.is_none() {
            return;
        }
        let Some(u) = self.users.get_mut(&uid) else {
            return;
        };
        if u.cloaked == on {
            return;
        }
        u.cloaked = on;
        if u.registered {
            let nick = u.nick().to_string();
            let letters = if on { "+x" } else { "-x" };
            let event = self.event_from(uid, "MODE", [nick.as_str(), letters]);
            let to = self.sessions_of([uid]);
            self.deliver(&event, to);
        }
        self.refresh_host(uid);
    }

    /// `NOTICE <nick> :<text>` from the server to one session (`*` before a
    /// nick is set).
    pub(crate) fn notice_to(&mut self, to: SessionId, text: &str) {
        let nick = self.user_of(to).nick().to_string();
        self.reply(to, None, "NOTICE", [nick.as_str(), text]);
    }

    /// Send a line with a verb to one session. Without a source, the server
    /// is the source (except for `ERROR`).
    pub(crate) fn reply<I>(&mut self, to: SessionId, source: Option<&str>, verb: &str, params: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let source = match source {
            Some(s) => Some(s.to_string()),
            None if verb == "ERROR" => None,
            None => Some(self.config.name.clone()),
        };
        let event = Event {
            source,
            command: Command::verb(verb),
            params: strings(params),
            time_ms: self.now.unix_ms,
            msgid: None,
            account: None,
            alt: None,
            client_tags: Tags::new(),
        };
        self.deliver(&event, [to]);
    }

    /// A numeric reply: the server as source, the user's nick (or `*`) as
    /// the first parameter.
    pub(crate) fn numeric<I>(&mut self, to: SessionId, numeric: u16, params: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let mut all = vec![self.user_of(to).nick().to_string()];
        all.extend(strings(params));
        let event = Event {
            source: Some(self.config.name.clone()),
            command: Command::Numeric(numeric),
            params: all,
            time_ms: self.now.unix_ms,
            msgid: None,
            account: None,
            alt: None,
            client_tags: Tags::new(),
        };
        self.deliver(&event, [to]);
    }

    pub(crate) fn isupport_tokens(&self) -> Vec<String> {
        let l = &self.config.limits;
        let mut tokens = vec![
            format!("AWAYLEN={}", l.away_len),
            "CASEMAPPING=ascii".into(),
            format!("CHANLIMIT=#:{}", l.channels_per_client),
            format!("CHANMODES={}", modes::chanmodes_token()),
            format!("CHANNELLEN={}", l.channel_len),
            "CHANTYPES=#".into(),
            "EXCEPTS=e".into(),
            "INVEX=I".into(),
            format!("KICKLEN={}", l.kick_len),
            "KNOCK".into(),
            format!("MAXLIST=beI:{}", l.max_list),
            format!("MODES={}", l.modes_per_command),
            format!("MONITOR={}", l.monitor),
            format!("NAMELEN={}", l.realname_len),
            format!("NETWORK={}", self.config.network),
            format!("NICKLEN={}", l.nick_len),
            format!("PREFIX={}", rank::prefix_token()),
            format!(
                "TARGMAX=JOIN:,KICK:,NAMES:,NOTICE:{0},PART:,PRIVMSG:{0},WHOIS:1",
                l.max_targets
            ),
            format!("TOPICLEN={}", l.topic_len),
            format!("USERLEN={}", l.user_len),
            "UTF8ONLY".into(),
        ];
        tokens.extend(self.module_isupport.iter().cloned());
        tokens
    }

    /// `001`–`005`, LUSERS and the MOTD.
    pub(crate) fn welcome(&mut self, id: SessionId) {
        let (network, name, version) = (
            self.config.network.clone(),
            self.config.name.clone(),
            self.config.version.clone(),
        );
        let prefix = self.user_of(id).prefix();
        let created = utc_date(self.config.created_unix);
        self.numeric(
            id,
            RPL_WELCOME,
            [format!("Welcome to the {network} IRC Network {prefix}")],
        );
        self.numeric(
            id,
            RPL_YOURHOST,
            [format!("Your host is {name}, running version {version}")],
        );
        self.numeric(
            id,
            RPL_CREATED,
            [format!("This server was created {created}")],
        );
        self.numeric(
            id,
            RPL_MYINFO,
            [
                name,
                version,
                modes::user_modes(self.config.cloak.is_some()).into(),
                modes::all_letters(),
                modes::param_letters(),
            ],
        );
        self.isupport(id);
        self.lusers(id);
        self.motd(id);
    }

    /// The `005` lines.
    pub(crate) fn isupport(&mut self, id: SessionId) {
        let tokens = self.isupport_tokens();
        for chunk in tokens.chunks(ISUPPORT_PER_LINE) {
            let mut params = chunk.to_vec();
            params.push("are supported by this server".into());
            self.numeric(id, RPL_ISUPPORT, params);
        }
    }

    pub(crate) fn lusers(&mut self, id: SessionId) {
        let invisible = self.counts.invisible;
        let visible = self.counts.registered - invisible;
        let total = self.sessions.len();
        let channels = self.channels.len();
        self.numeric(
            id,
            RPL_LUSERCLIENT,
            [format!(
                "There are {visible} users and {invisible} invisible on 1 servers"
            )],
        );
        let opers = self.users.values().filter(|u| u.oper.is_some()).count();
        if opers > 0 {
            self.numeric(
                id,
                RPL_LUSEROP,
                [opers.to_string(), "operator(s) online".into()],
            );
        }
        self.numeric(
            id,
            RPL_LUSERCHANNELS,
            [channels.to_string(), "channels formed".into()],
        );
        self.numeric(
            id,
            RPL_LUSERME,
            [format!("I have {total} clients and 0 servers")],
        );
    }

    pub(crate) fn motd(&mut self, id: SessionId) {
        if self.config.motd.is_empty() {
            self.numeric(id, ERR_NOMOTD, ["MOTD File is missing"]);
            return;
        }
        let name = self.config.name.clone();
        self.numeric(
            id,
            RPL_MOTDSTART,
            [format!("- {name} Message of the day -")],
        );
        for line in self.config.motd.clone() {
            self.numeric(id, RPL_MOTD, [format!("- {line}")]);
        }
        self.numeric(id, RPL_ENDOFMOTD, ["End of /MOTD command."]);
    }

    /// `353` lines (as many as needed) and `366` for one channel. Members of
    /// the channel see everyone; others see nobody of a secret channel, and
    /// no invisible users. With `multi-prefix`, every rank's symbol is shown.
    pub(crate) fn names(&mut self, id: SessionId, name: &str) {
        let k = crate::core::key(name);
        let uid = self.session(id).user;
        let all_prefixes = self.session(id).caps.has(MULTI_PREFIX);
        let masks = self.session(id).caps.has(USERHOST_IN_NAMES);
        let mut shown = name.to_string();
        if let Some(ch) = self.channels.get(&k) {
            shown = ch.name.clone();
            let member = ch.is_member(uid);
            if member || !ch.has(modes::SECRET) {
                let symbol = if ch.has(modes::SECRET) { "@" } else { "=" };
                let entries: Vec<String> = ch
                    .members
                    .iter()
                    .filter_map(|(m, ranks)| {
                        let u = self.users.get(m)?;
                        if !member && u.invisible {
                            return None;
                        }
                        let mut e = ranks.prefix(all_prefixes);
                        if masks {
                            e.push_str(&u.prefix());
                        } else {
                            e.push_str(u.nick());
                        }
                        Some(e)
                    })
                    .collect();
                // ":server 353 nick = #chan :" around the list.
                let overhead =
                    self.config.name.len() + self.user(uid).nick().len() + shown.len() + 16;
                for chunk in pack(&entries, MAX_LINE - overhead) {
                    self.numeric(id, RPL_NAMREPLY, [symbol, shown.as_str(), chunk.as_str()]);
                }
            }
        }
        self.numeric(id, RPL_ENDOFNAMES, [shown.as_str(), "End of /NAMES list"]);
    }
}

/// Join words with spaces into lines of at most `budget` bytes.
pub fn pack(words: &[String], budget: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for w in words {
        if !cur.is_empty() && cur.len() + 1 + w.len() > budget {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(w);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Days since 1970-01-01 to (year, month, day), after Howard Hinnant.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `2026-11-30 12:00:00 UTC`.
pub fn utc_date(unix: i64) -> String {
    let (year, month, day) = civil(unix.div_euclid(86_400));
    let secs = unix.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The `server-time` format: `2026-11-30T12:00:00.000Z`.
pub fn server_time(unix_ms: i64) -> String {
    let secs = unix_ms.div_euclid(1000);
    let ms = unix_ms.rem_euclid(1000);
    let (year, month, day) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &[u8]) -> &str {
        std::str::from_utf8(line).unwrap()
    }

    fn enc(source: &str, command: Command, params: &[&str]) -> Arc<[u8]> {
        encode(Some(source), command, strings(params), Tags::new())
    }

    #[test]
    fn middle_params_are_made_safe() {
        let line = enc(
            "srv",
            Command::Numeric(401),
            &["me", "a b", "", ":x", "No such nick"],
        );
        assert_eq!(text(&line), ":srv 401 me a * x :No such nick\r\n");
    }

    #[test]
    fn text_is_always_trailing() {
        let line = enc("n!u@h", Command::verb("PRIVMSG"), &["#c", "hi"]);
        assert_eq!(text(&line), ":n!u@h PRIVMSG #c :hi\r\n");
        let line = enc("srv", Command::Numeric(353), &["me", "=", "#c", "@me"]);
        assert_eq!(text(&line), ":srv 353 me = #c :@me\r\n");
        let line = enc("srv", Command::Numeric(329), &["me", "#c", "123"]);
        assert_eq!(text(&line), ":srv 329 me #c 123\r\n");
        let line = enc("n!u@h", Command::verb("MODE"), &["#c", "+o", "bob"]);
        assert_eq!(text(&line), ":n!u@h MODE #c +o bob\r\n");
        let line = enc("n!u@h", Command::verb("PART"), &["#c"]);
        assert_eq!(text(&line), ":n!u@h PART #c\r\n");
        let line = enc("n!u@h", Command::verb("PART"), &["#c", "bye"]);
        assert_eq!(text(&line), ":n!u@h PART #c :bye\r\n");
        let body = "x".repeat(600);
        let line = enc("n!u@h", Command::verb("PRIVMSG"), &["#c", &body]);
        assert_eq!(line.len(), MAX_LINE);
    }

    #[test]
    fn long_lines_are_cut_on_a_char_boundary() {
        let body = "ä".repeat(400);
        let line = enc(
            "nick!user@host",
            Command::verb("PRIVMSG"),
            &["#chan", &body],
        );
        assert!(line.len() <= MAX_LINE, "{}", line.len());
        assert!(line.len() >= MAX_LINE - 1);
        assert!(text(&line).ends_with("ä\r\n"));
    }

    #[test]
    fn tags_do_not_count_towards_the_limit() {
        let mut tags = Tags::new();
        tags.insert("time", Some(server_time(0)));
        let body = "x".repeat(600);
        let line = encode(
            Some("n!u@h"),
            Command::verb("PRIVMSG"),
            strings(["#c", body.as_str()]),
            tags,
        );
        let s = text(&line);
        assert!(s.starts_with("@time=1970-01-01T00:00:00.000Z :n!u@h PRIVMSG #c :xxx"));
        let tag_part = s.find(' ').unwrap() + 1;
        assert_eq!(line.len() - tag_part, MAX_LINE);
    }

    #[test]
    fn rendering_per_caps() {
        let event = Event {
            source: Some("n!u@h".into()),
            command: Command::verb("PRIVMSG"),
            params: strings(["#c", "hi"]),
            time_ms: 1_800_000_000_123,
            msgid: Some("abc".into()),
            account: Some("acc".into()),
            alt: None,
            client_tags: Tags::new(),
        };
        assert_eq!(
            text(&event.render(CapSet::default())),
            ":n!u@h PRIVMSG #c :hi\r\n"
        );
        let mut tagged = CapSet::default();
        tagged.insert(crate::caps::ACCOUNT_TAG);
        assert_eq!(
            text(&event.render(tagged)),
            "@account=acc :n!u@h PRIVMSG #c :hi\r\n"
        );
        let mut caps = CapSet::default();
        caps.insert(SERVER_TIME);
        assert_eq!(
            text(&event.render(caps)),
            "@time=2027-01-15T08:00:00.123Z :n!u@h PRIVMSG #c :hi\r\n"
        );
        caps.insert(MESSAGE_TAGS);
        assert_eq!(
            text(&event.render(caps)),
            "@time=2027-01-15T08:00:00.123Z;msgid=abc :n!u@h PRIVMSG #c :hi\r\n"
        );
    }

    #[test]
    fn alternative_parameters() {
        let event = Event {
            source: Some("n!u@h".into()),
            command: Command::verb("JOIN"),
            params: strings(["#c"]),
            time_ms: 0,
            msgid: None,
            account: None,
            alt: Some((
                crate::caps::EXTENDED_JOIN,
                strings(["#c", "*", "Real Name"]),
            )),
            client_tags: Tags::new(),
        };
        assert_eq!(text(&event.render(CapSet::default())), ":n!u@h JOIN #c\r\n");
        let mut caps = CapSet::default();
        caps.insert(crate::caps::EXTENDED_JOIN);
        assert_eq!(text(&event.render(caps)), ":n!u@h JOIN #c * :Real Name\r\n");
        let event = Event {
            alt: Some((crate::caps::EXTENDED_JOIN, strings(["#c", "acc", "Bob"]))),
            ..event
        };
        assert_eq!(text(&event.render(caps)), ":n!u@h JOIN #c acc :Bob\r\n");
    }

    #[test]
    fn packing() {
        let words: Vec<String> = ["aa", "bb", "cc"].map(String::from).to_vec();
        assert_eq!(pack(&words, 5), vec!["aa bb", "cc"]);
        assert_eq!(pack(&words, 100), vec!["aa bb cc"]);
        assert!(pack(&[], 10).is_empty());
    }

    #[test]
    fn dates() {
        assert_eq!(utc_date(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc_date(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(utc_date(1_800_000_000), "2027-01-15 08:00:00 UTC");
        assert_eq!(server_time(951_782_400_007), "2000-02-29T00:00:00.007Z");
    }
}
