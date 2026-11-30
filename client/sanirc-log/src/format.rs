//! Line formats of the chat and raw logs.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use sanirc_proto::formatting;
use sanirc_text::TextEvent;

/// A chat log line for `event` at `time` (local time), formatting codes
/// stripped; `None` for events that aren't part of a conversation.
///
/// ```text
/// [2026-11-29 14:03:12] <bob> hello there
/// [2026-11-29 14:03:15] * bob waves
/// [2026-11-29 14:03:20] -bob- a notice
/// [2026-11-29 14:04:01] --> carol (c@host) joined #chan
/// ```
pub fn chat_line(time: Timestamp, event: &TextEvent, tz: &TimeZone) -> Option<String> {
    let s = formatting::strip;
    let reason = |r: &str| {
        if r.is_empty() {
            String::new()
        } else {
            format!(" ({})", s(r))
        }
    };
    let body = match event {
        TextEvent::ChannelMessage { nick, text }
        | TextEvent::YourMessage { nick, text }
        | TextEvent::PrivateMessage { nick, text } => format!("<{nick}> {}", s(text)),
        TextEvent::ChannelAction { nick, text }
        | TextEvent::YourAction { nick, text }
        | TextEvent::PrivateAction { nick, text } => format!("* {nick} {}", s(text)),
        TextEvent::Notice { nick, text } => format!("-{nick}- {}", s(text)),
        TextEvent::NoticeSent { target, text } => format!("-> -{target}- {}", s(text)),
        TextEvent::YouJoin {
            nick,
            channel,
            host,
        }
        | TextEvent::Join {
            nick,
            channel,
            host,
        } => format!("--> {nick} ({host}) joined {channel}"),
        TextEvent::Part {
            nick,
            host,
            channel,
            reason: r,
        } => format!(
            "<-- {nick} ({host}) left {channel}{}",
            reason(r.as_deref().unwrap_or_default())
        ),
        TextEvent::Kick {
            kicker,
            target,
            channel,
            reason: r,
        }
        | TextEvent::YouKicked {
            kicker,
            target,
            channel,
            reason: r,
        } => format!("<-- {kicker} kicked {target} from {channel}{}", reason(r)),
        TextEvent::Quit {
            nick,
            reason: r,
            host,
        } => format!("<-- {nick} ({host}) quit{}", reason(r)),
        TextEvent::NickChange { old, new } | TextEvent::YourNickChange { old, new } => {
            format!("-- {old} is now known as {new}")
        }
        TextEvent::TopicChange {
            nick,
            topic,
            channel,
        } => format!("-- {nick} changed the topic of {channel} to: {}", s(topic)),
        TextEvent::Mode {
            setter,
            modes,
            target,
        } => format!(
            "-- {} sets mode {modes} on {target}",
            setter.as_deref().unwrap_or("server")
        ),
        _ => return None,
    };
    let stamp = time
        .to_zoned_datetime(tz.clone())
        .strftime("%Y-%m-%d %H:%M:%S");
    Some(format!("[{stamp}] {body}"))
}

/// The nick change line in the log of the new nick's conversation (the old
/// nick's log gets the usual "is now known as" from [`chat_line`]).
pub fn renamed_from_line(time: Timestamp, old: &str, new: &str, tz: &TimeZone) -> String {
    let stamp = time
        .to_zoned_datetime(tz.clone())
        .strftime("%Y-%m-%d %H:%M:%S");
    format!("[{stamp}] -- {new} was previously known as {old}")
}

/// A raw log line: local time with milliseconds and offset, direction (`<` in,
/// `>` out), then the line as on the wire.
pub fn raw_line(time: Timestamp, outgoing: bool, line: &[u8], tz: &TimeZone) -> Vec<u8> {
    raw_entry(time, if outgoing { b" > " } else { b" < " }, line, tz)
}

/// A note of sanirc's own in the raw log, marked `*`: connection attempts and
/// their outcome, which have no protocol line of their own.
pub fn raw_note(time: Timestamp, text: &str, tz: &TimeZone) -> Vec<u8> {
    raw_entry(time, b" * ", text.as_bytes(), tz)
}

fn raw_entry(time: Timestamp, mark: &[u8], line: &[u8], tz: &TimeZone) -> Vec<u8> {
    let stamp = time
        .to_zoned_datetime(tz.clone())
        .strftime("%Y-%m-%dT%H:%M:%S%.3f%:z")
        .to_string();
    let mut out = Vec::with_capacity(stamp.len() + line.len() + mark.len());
    out.extend_from_slice(stamp.as_bytes());
    out.extend_from_slice(mark);
    out.extend_from_slice(line);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Timestamp {
        "2026-11-29T13:03:12.5Z".parse().unwrap()
    }

    fn s(v: &str) -> String {
        v.to_string()
    }

    #[test]
    fn chat_lines() {
        let tz = TimeZone::UTC;
        let line = |e: TextEvent| chat_line(t(), &e, &tz);
        assert_eq!(
            line(TextEvent::ChannelMessage {
                nick: s("bob"),
                text: s("\x02hello\x02 there"),
            })
            .unwrap(),
            "[2026-11-29 13:03:12] <bob> hello there"
        );
        assert_eq!(
            line(TextEvent::PrivateAction {
                nick: s("bob"),
                text: s("waves"),
            })
            .unwrap(),
            "[2026-11-29 13:03:12] * bob waves"
        );
        assert_eq!(
            line(TextEvent::Part {
                nick: s("bob"),
                host: s("b@h"),
                channel: s("#c"),
                reason: None,
            })
            .unwrap(),
            "[2026-11-29 13:03:12] <-- bob (b@h) left #c"
        );
        assert_eq!(
            line(TextEvent::Quit {
                nick: s("bob"),
                reason: s("bye"),
                host: s("b@h"),
            })
            .unwrap(),
            "[2026-11-29 13:03:12] <-- bob (b@h) quit (bye)"
        );
        assert_eq!(line(TextEvent::ServerText { text: s("x") }), None);
        assert_eq!(
            line(TextEvent::NickChange {
                old: s("nickA"),
                new: s("nickB"),
            })
            .unwrap(),
            "[2026-11-29 13:03:12] -- nickA is now known as nickB"
        );
        assert_eq!(
            renamed_from_line(t(), "nickA", "nickB", &tz),
            "[2026-11-29 13:03:12] -- nickB was previously known as nickA"
        );
    }

    #[test]
    fn raw_lines() {
        let line = raw_line(t(), false, b":srv PING :x", &TimeZone::UTC);
        assert_eq!(
            line,
            b"2026-11-29T13:03:12.500+00:00 < :srv PING :x".to_vec()
        );
        let line = raw_line(t(), true, b"PONG :x", &TimeZone::UTC);
        assert!(line.ends_with(b" > PONG :x"));
        let line = raw_note(t(), "Connected to 192.0.2.1:6697", &TimeZone::UTC);
        assert_eq!(
            line,
            b"2026-11-29T13:03:12.500+00:00 * Connected to 192.0.2.1:6697".to_vec()
        );
    }
}
