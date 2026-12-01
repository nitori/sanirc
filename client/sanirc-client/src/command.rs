/// A typing state (`+typing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    Active,
    Paused,
    Done,
}

impl Typing {
    pub fn value(self) -> &'static str {
        match self {
            Typing::Active => "active",
            Typing::Paused => "paused",
            Typing::Done => "done",
        }
    }

    pub fn from_value(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Typing::Active),
            "paused" => Some(Typing::Paused),
            "done" => Some(Typing::Done),
            _ => None,
        }
    }
}

/// Things the user (or UI) asks the connection to do.
///
/// Targets are bytes so that names learned from the server (possibly in a legacy
/// encoding) round-trip exactly. Free text is a `String` and is sent as UTF-8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientCommand {
    Join {
        channel: Vec<u8>,
        key: Option<Vec<u8>>,
    },
    Part {
        channel: Vec<u8>,
        reason: Option<String>,
    },
    Privmsg {
        target: Vec<u8>,
        text: String,
    },
    Notice {
        target: Vec<u8>,
        text: String,
    },
    Action {
        target: Vec<u8>,
        text: String,
    },
    Topic {
        channel: Vec<u8>,
        topic: Option<String>,
    },
    Nick(String),
    Quit(Option<String>),
    /// Tell `target` we are typing (`+typing` in a TAGMSG); only with
    /// `message-tags`, otherwise nothing is sent.
    Typing {
        target: Vec<u8>,
        state: Typing,
    },
    /// Watch a nick (the notify list): MONITOR, or the next ISON round.
    NotifyAdd(String),
    /// Stop watching a nick.
    NotifyRemove(String),
    /// Log in as an IRC operator with the configured login
    /// ([`ConnectionConfig::oper`](crate::ConnectionConfig::oper)).
    Oper,
    /// Join the auto-join channels now, if
    /// [`ConnectionConfig::hold_autojoin`](crate::ConnectionConfig::hold_autojoin)
    /// held them after registration (once; otherwise nothing).
    Autojoin,
    /// A raw line typed by the user (`/quote`). Validated before sending.
    Raw(Vec<u8>),
    /// A line typed by the user whose replies the application routes: with
    /// `labeled-response` it is sent labeled, and the replies carry the label
    /// (see [`request_id`](crate::request_id)); [`Event::RequestDone`](crate::Event::RequestDone)
    /// says when they're complete. Validated like [`Raw`](Self::Raw).
    Request {
        line: Vec<u8>,
        id: u64,
    },
}
