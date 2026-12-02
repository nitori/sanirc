//! Sample lines for the local test buffer (`/testbuffer`): every kind of line,
//! formatting, links and tricky text in one place, to check rendering,
//! selection, copying and context menus without a network.

use sanirc_text::{Templates, TextEvent};

use crate::buffer::{Line, LineKind};
use crate::theme;

/// Lines to show, and the index of the line the marker line goes above.
/// Messages and events go through `templates` like real ones.
pub fn lines(own_nick: &str, templates: &Templates) -> (Vec<Line>, usize) {
    let mut out = Vec::new();
    let section = |out: &mut Vec<Line>, title: &str| {
        out.push(Line::new(LineKind::Event, "──", format!("\x02{title}\x02")));
    };
    let event = |e: TextEvent| Line::from_event(templates, e);
    let msg = |nick: &str, text: &str| {
        event(TextEvent::ChannelMessage {
            nick: nick.into(),
            text: text.into(),
        })
    };
    let s = |v: &str| v.to_string();

    out.push(Line::event(
        "Sample lines for testing. Nothing here is sent anywhere; nick actions need a network.",
    ));
    out.push(Line::event(
        "Try: drag/double/triple-click to select, Ctrl+C, right-click on nicks, links, \
         selections and lines, Ctrl+Shift+M to jump to the marker.",
    ));

    section(&mut out, "Messages");
    out.push(msg("alice", "A plain message."));
    out.push(
        msg(
            "bob",
            &format!("{own_nick}: this mentions you, so the line is highlighted."),
        )
        .highlighted(true),
    );
    out.push(event(TextEvent::YourMessage {
        nick: s(own_nick),
        text: s("Your own message."),
    }));
    out.push(
        event(TextEvent::ChannelAction {
            nick: s("carol"),
            text: s("waves at everyone"),
        })
        .colored(theme::nick_color(b"carol")),
    );
    out.push(event(TextEvent::Notice {
        nick: s("NickServ"),
        text: s("This nickname is registered."),
    }));
    out.push(event(TextEvent::NoticeSent {
        target: s("alice"),
        text: s("A notice you sent."),
    }));
    out.push(event(TextEvent::ServerNotice {
        text: s("*** Looking up your hostname..."),
        server: s("irc.example.net"),
    }));
    out.push(event(TextEvent::CtcpRequest {
        nick: s("bob"),
        command: s("VERSION"),
        args: s(""),
    }));

    section(&mut out, "Events");
    out.push(
        event(TextEvent::Join {
            nick: s("dave"),
            channel: s("#sanirc"),
            host: s("dave@example.org"),
        })
        .colored(theme::nick_color(b"dave")),
    );
    out.push(event(TextEvent::Part {
        nick: s("erin"),
        host: s("erin@203.0.113.7"),
        channel: s("#sanirc"),
        reason: Some(s("see you \x02tomorrow\x02")),
    }));
    out.push(event(TextEvent::Quit {
        nick: s("frank"),
        reason: s("Ping timeout: 240 seconds"),
        host: s("frank@198.51.100.4"),
    }));
    out.push(event(TextEvent::Kick {
        kicker: s("alice"),
        target: s("spammer"),
        channel: s("#sanirc"),
        reason: s("no spam, see https://example.org/rules"),
    }));
    out.push(event(TextEvent::NickChange {
        old: s("grace"),
        new: s("grace_away"),
    }));
    out.push(event(TextEvent::TopicChange {
        nick: s("alice"),
        topic: s("Welcome to \x0304#sanirc\x03 | https://example.com"),
        channel: s("#sanirc"),
    }));
    out.push(event(TextEvent::Mode {
        setter: Some(s("alice")),
        modes: s("+o bob"),
        target: s("#sanirc"),
    }));
    out.push(event(TextEvent::ServerText {
        text: s("This server was created Mon Jan 1 2024"),
    }));
    out.push(event(TextEvent::ServerError {
        text: s("#secret Cannot join channel (+k)"),
    }));
    out.push(Line::error("A client error line, e.g. a failed command."));
    out.push(msg(
        "a_very_long_nickname_that_does_not_fit",
        "The nick column cuts off long nicks.",
    ));

    section(&mut out, "Joins and parts");
    out.push(Line::event(
        "The run below collapses into one line (Settings → Messages); click it to expand. \
         The join, part and quit above are a run of three.",
    ));
    let join = |nick: &str| {
        event(TextEvent::Join {
            nick: s(nick),
            channel: s("#sanirc"),
            host: format!("{nick}@example.org"),
        })
    };
    let part = |nick: &str| {
        event(TextEvent::Part {
            nick: s(nick),
            host: format!("{nick}@example.org"),
            channel: s("#sanirc"),
            reason: None,
        })
    };
    let quit = |nick: &str| {
        event(TextEvent::Quit {
            nick: s(nick),
            reason: s("Quit: bye"),
            host: format!("{nick}@example.org"),
        })
    };
    for nick in ["hana", "ivan", "jun", "kai", "lena", "mo", "nia", "otto"] {
        out.push(join(nick));
    }
    out.push(part("erin"));
    out.push(quit("frank"));
    out.push(join("pia"));
    out.push(part("pia"));
    out.push(quit("bob"));
    out.push(join("bob"));
    out.push(event(TextEvent::NickChange {
        old: s("carol"),
        new: s("carol_afk"),
    }));
    out.push(msg("alice", "A message ends the run."));

    section(&mut out, "Formatting");
    out.push(msg(
        "alice",
        "\x02bold\x02 \x1ditalic\x1d \x1funderline\x1f \x1estrikethrough\x1e \x11monospace\x11 \
         \x02\x1dbold italic\x1d\x02 \x16reverse\x16 and back to normal",
    ));
    let mut palette = String::new();
    for i in 0..16 {
        palette.push_str(&format!("\x03{i:02}{i:02} "));
    }
    out.push(msg("bob", &format!("Colours: {palette}")));
    let mut backgrounds = String::new();
    for i in 0..16 {
        backgrounds.push_str(&format!("\x0300,{i:02} {i:02} "));
    }
    out.push(msg("bob", &format!("Backgrounds:{backgrounds}\x0f")));
    out.push(msg(
        "carol",
        "\x04ff8800hex orange\x04 \x0404a5e5hex blue\x04 \x0304,01red on black\x03 \
         \x02bold \x0f reset mid-line",
    ));

    section(&mut out, "Links");
    out.push(msg(
        "dave",
        "Plain: https://example.com/path?query=1&x=y#fragment and http://example.org",
    ));
    out.push(msg(
        "dave",
        "In brackets: (https://en.wikipedia.org/wiki/Rust_(programming_language)) and <https://example.net/a>",
    ));
    out.push(msg(
        "dave",
        "Trailing punctuation stays out: see https://example.com/page. Or https://example.com/q?",
    ));
    out.push(msg(
        "erin",
        "Without scheme: www.example.com/docs, mail: mailto:someone@example.com, \
         irc: ircs://irc.libera.chat:6697/#sanirc",
    ));
    out.push(msg(
        "erin",
        "Formatting inside a URL doesn't break it: https://exa\x02mple\x02.com/\x0304red\x03/path",
    ));
    out.push(msg("erin", "Unicode URL: https://bücher.example/straße"));
    out.push(msg(
        "frank",
        "Channels: #sanirc, &local and (#rust). Not channels: C#, foo#bar, issue #12, #",
    ));
    out.push(msg(
        "frank",
        "Not linked: example.com (bare domains need the public-suffix list), user@example.com",
    ));

    section(&mut out, "Text");
    out.push(msg(
        "alice",
        "A long line that wraps: Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do \
         eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis \
         nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.",
    ));
    out.push(msg(
        "bob",
        "An unbroken word: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ));
    out.push(msg(
        "carol",
        "Unicode: Grüße, naïve, 你好世界, こんにちは, 안녕하세요, Привет, مرحبا, שלום",
    ));
    out.push(msg(
        "carol",
        "Emoji: 👋 🎉 👍🏽 👨‍👩‍👧 🏳️‍🌈 — combining: e\u{301} a\u{308} — wide: ＡＢＣ",
    ));
    out.push(msg(
        "dave",
        "Double-click selects words like nick: and (parenthesised) without the punctuation.",
    ));

    section(&mut out, "Marker");
    let marker = out.len();
    out.push(msg(
        "erin",
        "The marker line is drawn above this line, as if you hadn't seen it yet.",
    ));
    out.push(msg("frank", "Ctrl+M resets it; Ctrl+Shift+M jumps to it."));

    (out, marker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sanirc_text::{Inline, passes};

    #[test]
    fn sample_lines_parse_and_link() {
        let (lines, marker) = lines("me", &Templates::default());
        assert!(marker < lines.len());
        let mut urls = Vec::new();
        let mut channels = Vec::new();
        for line in lines {
            let body = passes::links(line.body, b"#&");
            for (_, inline) in body.entities() {
                match inline {
                    Inline::Link { target, .. } => urls.push(target.clone()),
                    Inline::Channel { name, .. } => channels.push(name.clone()),
                    _ => {}
                }
            }
        }
        assert!(urls.contains(&"https://example.com/path?query=1&x=y#fragment".to_string()));
        assert!(urls.contains(&"http://www.example.com/docs".to_string()));
        assert!(urls.contains(&"https://example.com/red/path".to_string()));
        assert!(urls.contains(&"https://bücher.example/straße".to_string()));
        for c in ["#sanirc", "&local", "#rust"] {
            assert!(channels.iter().any(|x| x == c), "{c} missing: {channels:?}");
        }
        assert!(!channels.iter().any(|x| x == "#12" || x == "#bar"));
    }
}
