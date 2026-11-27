//! Sample lines for the local test buffer (`/testbuffer`): every kind of line,
//! formatting, links and tricky text in one place, to check rendering,
//! selection, copying and context menus without a network.

use sanirc_text::RichText;

use crate::buffer::{Line, LineKind};
use crate::theme;

/// Lines to show, and the index of the line the marker line goes above.
pub fn lines(own_nick: &str) -> (Vec<Line>, usize) {
    let mut out = Vec::new();
    let section = |out: &mut Vec<Line>, title: &str| {
        out.push(Line::new(LineKind::Event, "──", format!("\x02{title}\x02")));
    };
    let msg = |nick: &str, text: &str| {
        Line::new(LineKind::Message, nick, text)
            .colored(theme::nick_color(nick.as_bytes()))
            .with_nick(nick.to_string())
    };

    out.push(Line::event(
        "Sample lines for testing. Nothing here is sent anywhere; nick actions need a network.",
    ));
    out.push(Line::event(
        "Try: drag/double/triple-click to select, Ctrl+C, right-click on nicks, links, \
         selections and lines, Ctrl+Shift+M to jump to the marker.",
    ));

    section(&mut out, "Line kinds");
    out.push(msg("alice", "A plain message."));
    out.push(msg(
        "bob",
        &format!("{own_nick}: this mentions you, so the line is highlighted."),
    ));
    let last = out.len() - 1;
    out[last].highlight = true;
    out.push(
        Line::rich(
            LineKind::Action,
            RichText::plain("*"),
            RichText::builder()
                .nick("carol", "carol")
                .text(" waves at everyone")
                .build(),
        )
        .colored(theme::nick_color(b"carol")),
    );
    out.push(
        Line::new(
            LineKind::Notice,
            "-NickServ-",
            "This nickname is registered.",
        )
        .colored(theme::nick_color(b"NickServ"))
        .with_nick("NickServ"),
    );
    out.push(Line::new(
        LineKind::Notice,
        "-",
        "*** A server notice (no sender nick)",
    ));
    out.push(Line::new(
        LineKind::Event,
        "-->",
        "dave (dave@example.org) has joined #sanirc",
    ));
    out.push(Line::new(
        LineKind::Event,
        "<--",
        "erin (erin@203.0.113.7) has quit (Ping timeout: 240 seconds)",
    ));
    out.push(Line::event("frank is now known as frank_"));
    out.push(Line::error("An error line, e.g. a failed command."));
    out.push(msg(
        "a_very_long_nickname_that_does_not_fit",
        "The nick column cuts off long nicks.",
    ));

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
        let (lines, marker) = lines("me");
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
        // The join line links its channel too.
        assert_eq!(channels, ["#sanirc", "#sanirc", "&local", "#rust"]);
    }
}
