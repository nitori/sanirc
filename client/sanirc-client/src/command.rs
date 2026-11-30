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
    /// A raw line typed by the user (`/quote`). Validated before sending.
    Raw(Vec<u8>),
}
