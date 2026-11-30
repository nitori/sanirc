//! Building lines: encoding with length fitting, numerics, and the replies
//! several commands share (welcome burst, MOTD, LUSERS, NAMES).

use std::sync::Arc;

use sanirc_proto::numeric::*;
use sanirc_proto::{Command, Message, Source, Tags};

use crate::modes;
use crate::rank;
use crate::server::{ClientId, Server};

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
    ("KICK", 2),
    ("NOTICE", 1),
    ("PART", 1),
    ("PONG", 1),
    ("PRIVMSG", 1),
    ("QUIT", 0),
    ("TOPIC", 1),
];

/// Numerics whose last parameter is a value, not text: no forced `:`.
const VALUE_NUMERICS: &[u16] = &[
    RPL_MYINFO,
    RPL_CHANNELMODEIS,
    RPL_CREATIONTIME,
    RPL_TOPICWHOTIME,
    RPL_INVITING,
    RPL_BANLIST,
];

fn text_last(command: &Command, params: usize) -> bool {
    match command {
        Command::Verb(v) => TEXT_VERBS
            .iter()
            .any(|&(verb, at)| verb == v && at + 1 == params),
        Command::Numeric(n) => params > 0 && !VALUE_NUMERICS.contains(n),
    }
}

/// Encode a line. Middle parameters are made safe (cut at a space, no leading
/// `:`, `*` when empty), so a value echoed from a client can't break the line.
/// The last parameter is cut, on a character boundary, so the whole line fits
/// in [`MAX_LINE`]. Text (see [`TEXT_VERBS`]) is always sent as a trailing
/// parameter.
pub fn encode(source: Option<&str>, command: Command, params: Vec<String>) -> Arc<[u8]> {
    let force_trailing = text_last(&command, params.len());
    let max = MAX_LINE - usize::from(force_trailing);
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
        tags: Tags::new(),
        source: source.map(Source::new),
        command,
        params,
    };
    // Everything that could fail to encode was made safe above.
    let mut bytes = msg.encode().expect("sanitised line encodes");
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

fn strings<I>(params: I) -> Vec<String>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    params.into_iter().map(|p| p.as_ref().to_string()).collect()
}

impl Server {
    /// A line with a verb, e.g. `:nick!user@host PRIVMSG #c :hi`.
    pub(crate) fn line<I>(&self, source: Option<&str>, verb: &str, params: I) -> Arc<[u8]>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        encode(source, Command::verb(verb), strings(params))
    }

    /// Send a line with a verb to one client. Without a source, the server
    /// is the source (except for `ERROR`).
    pub(crate) fn send_to<I>(&mut self, to: ClientId, source: Option<&str>, verb: &str, params: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let source = match source {
            Some(s) => Some(s.to_string()),
            None if verb == "ERROR" => None,
            None => Some(self.config.name.clone()),
        };
        let line = self.line(source.as_deref(), verb, params);
        self.send_line(to, &line);
    }

    /// A numeric reply: the server as source, the client's nick (or `*`)
    /// as the first parameter.
    pub(crate) fn numeric<I>(&mut self, to: ClientId, numeric: u16, params: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let mut all = vec![self.client(to).nick().to_string()];
        all.extend(strings(params));
        let line = encode(Some(&self.config.name), Command::Numeric(numeric), all);
        self.send_line(to, &line);
    }

    pub(crate) fn isupport_tokens(&self) -> Vec<String> {
        let l = &self.config.limits;
        vec![
            format!("AWAYLEN={}", l.away_len),
            "CASEMAPPING=ascii".into(),
            format!("CHANLIMIT=#:{}", l.channels_per_client),
            format!("CHANMODES={}", modes::chanmodes_token()),
            format!("CHANNELLEN={}", l.channel_len),
            "CHANTYPES=#".into(),
            format!("KICKLEN={}", l.kick_len),
            format!("MAXLIST=b:{}", l.max_list),
            format!("MODES={}", l.modes_per_command),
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
        ]
    }

    /// `001`–`005`, LUSERS and the MOTD.
    pub(crate) fn welcome(&mut self, id: ClientId) {
        let (network, name, version) = (
            self.config.network.clone(),
            self.config.name.clone(),
            self.config.version.clone(),
        );
        let prefix = self.client(id).prefix();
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
                modes::USER_MODES.into(),
                modes::all_letters(),
                modes::param_letters(),
            ],
        );
        let tokens = self.isupport_tokens();
        for chunk in tokens.chunks(ISUPPORT_PER_LINE) {
            let mut params = chunk.to_vec();
            params.push("are supported by this server".into());
            self.numeric(id, RPL_ISUPPORT, params);
        }
        self.lusers(id);
        self.motd(id);
    }

    pub(crate) fn lusers(&mut self, id: ClientId) {
        let registered = self.clients.values().filter(|c| c.registered);
        let invisible = registered.clone().filter(|c| c.invisible).count();
        let visible = registered.count() - invisible;
        let total = self.clients.len();
        let channels = self.channels.len();
        self.numeric(
            id,
            RPL_LUSERCLIENT,
            [format!(
                "There are {visible} users and {invisible} invisible on 1 servers"
            )],
        );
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

    pub(crate) fn motd(&mut self, id: ClientId) {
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
    /// no invisible users.
    pub(crate) fn names(&mut self, id: ClientId, name: &str) {
        let k = crate::server::key(name);
        let mut shown = name.to_string();
        if let Some(ch) = self.channels.get(&k) {
            shown = ch.name.clone();
            let member = ch.is_member(id);
            if member || !ch.has(modes::SECRET) {
                let symbol = if ch.has(modes::SECRET) { "@" } else { "=" };
                let entries: Vec<String> = ch
                    .members
                    .iter()
                    .filter_map(|(m, ranks)| {
                        let c = self.clients.get(m)?;
                        if !member && c.invisible {
                            return None;
                        }
                        let mut e = String::new();
                        e.extend(ranks.symbol());
                        e.push_str(c.nick());
                        Some(e)
                    })
                    .collect();
                // ":server 353 nick = #chan :" around the list.
                let overhead =
                    self.config.name.len() + self.client(id).nick().len() + shown.len() + 16;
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

/// `2026-11-30 12:00:00 UTC`.
pub fn utc_date(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Days to civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &[u8]) -> &str {
        std::str::from_utf8(line).unwrap()
    }

    #[test]
    fn middle_params_are_made_safe() {
        let line = encode(
            Some("srv"),
            Command::Numeric(401),
            vec![
                "me".into(),
                "a b".into(),
                "".into(),
                ":x".into(),
                "No such nick".into(),
            ],
        );
        assert_eq!(text(&line), ":srv 401 me a * x :No such nick\r\n");
    }

    #[test]
    fn text_is_always_trailing() {
        let line = encode(
            Some("n!u@h"),
            Command::verb("PRIVMSG"),
            vec!["#c".into(), "hi".into()],
        );
        assert_eq!(text(&line), ":n!u@h PRIVMSG #c :hi\r\n");
        let line = encode(
            Some("srv"),
            Command::Numeric(353),
            vec!["me".into(), "=".into(), "#c".into(), "@me".into()],
        );
        assert_eq!(text(&line), ":srv 353 me = #c :@me\r\n");
        let line = encode(
            Some("srv"),
            Command::Numeric(329),
            vec!["me".into(), "#c".into(), "123".into()],
        );
        assert_eq!(text(&line), ":srv 329 me #c 123\r\n");
        let line = encode(
            Some("n!u@h"),
            Command::verb("MODE"),
            vec!["#c".into(), "+o".into(), "bob".into()],
        );
        assert_eq!(text(&line), ":n!u@h MODE #c +o bob\r\n");
        let line = encode(Some("n!u@h"), Command::verb("PART"), vec!["#c".into()]);
        assert_eq!(text(&line), ":n!u@h PART #c\r\n");
        let line = encode(
            Some("n!u@h"),
            Command::verb("PART"),
            vec!["#c".into(), "bye".into()],
        );
        assert_eq!(text(&line), ":n!u@h PART #c :bye\r\n");
        let body = "x".repeat(600);
        let line = encode(
            Some("n!u@h"),
            Command::verb("PRIVMSG"),
            vec!["#c".into(), body],
        );
        assert_eq!(line.len(), MAX_LINE);
    }

    #[test]
    fn long_lines_are_cut_on_a_char_boundary() {
        let body = "ä".repeat(400);
        let line = encode(
            Some("nick!user@host"),
            Command::verb("PRIVMSG"),
            vec!["#chan".into(), body],
        );
        assert!(line.len() <= MAX_LINE, "{}", line.len());
        assert!(line.len() >= MAX_LINE - 1);
        let s = text(&line);
        assert!(s.ends_with("ä\r\n"));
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
    }
}
