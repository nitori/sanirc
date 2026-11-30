//! Text event templates (`docs/client/features/text-events.md#template-language`).
//!
//! | Code | Meaning |
//! |---|---|
//! | `$1` … `$9` | Argument *n* |
//! | `$t` | Separator between the left column and the body |
//! | `%B %I %U %S %M %R %O` | Bold, italic, underline, strikethrough, monospace, reverse, reset |
//! | `%C<fg>[,<bg>]` | Palette colour, as in IRC colour codes |
//! | `%%` | A literal `%` |
//!
//! `%H` (hidden text) is not supported yet and is dropped.

use sanirc_proto::formatting;

use crate::{Inline, RichText, Run};

/// A template argument. The kind decides what it becomes in the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    /// A nick: becomes a nick entity (nick menu, colour in the left column).
    Nick(String),
    /// A channel name: becomes a channel entity.
    Channel(String),
    /// User text that may contain IRC formatting codes (messages, reasons).
    Text(String),
    /// Text shown as-is: hostmasks, numbers, protocol lines.
    Plain(String),
}

impl Arg {
    fn inlines(&self, style: formatting::Style) -> Vec<Inline> {
        let run = |text: &str| Run {
            text: text.to_string(),
            style,
        };
        match self {
            _ if self.is_empty() => Vec::new(),
            Arg::Nick(n) => vec![Inline::Nick {
                nick: n.clone(),
                content: vec![run(n)],
            }],
            Arg::Channel(c) => vec![Inline::Channel {
                name: c.clone(),
                content: vec![run(c)],
            }],
            Arg::Plain(p) => vec![Inline::Text(run(p))],
            // The text's own formatting wins; unformatted parts take the
            // template's style.
            Arg::Text(t) => RichText::from_irc(t)
                .into_inlines()
                .into_iter()
                .map(|i| match i {
                    Inline::Text(mut r) if r.style.is_plain() => {
                        r.style = style;
                        Inline::Text(r)
                    }
                    other => other,
                })
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Arg::Nick(s) | Arg::Channel(s) | Arg::Text(s) | Arg::Plain(s) => s.is_empty(),
        }
    }
}

/// Placeholder for argument `n` while the template's own formatting is
/// parsed: a private-use character that templates don't contain.
fn placeholder(n: u32) -> char {
    char::from_u32(0xE000 + n).unwrap_or('\u{E000}')
}

fn placeholder_index(c: char) -> Option<usize> {
    let n = (c as u32).checked_sub(0xE000)?;
    (1..=9).contains(&n).then_some(n as usize)
}

/// Render `template` with `args` into the left column and the body.
pub fn render(template: &str, args: &[Arg]) -> (RichText, RichText) {
    match template.split_once("$t") {
        Some((left, body)) => (render_part(left, args), render_part(body, args)),
        None => (RichText::default(), render_part(template, args)),
    }
}

fn render_part(template: &str, args: &[Arg]) -> RichText {
    // Template codes → IRC formatting codes, arguments → placeholders, then
    // reuse the formatting parser for the styles.
    let mut irc = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('$', Some(d @ '1'..='9')) => {
                chars.next();
                irc.push(placeholder(d.to_digit(10).unwrap_or(0)));
            }
            ('%', Some(code)) => {
                chars.next();
                match code {
                    'B' => irc.push(formatting::BOLD),
                    'I' => irc.push(formatting::ITALIC),
                    'U' => irc.push(formatting::UNDERLINE),
                    'S' => irc.push(formatting::STRIKETHROUGH),
                    'M' => irc.push(formatting::MONOSPACE),
                    'R' => irc.push(formatting::REVERSE),
                    'O' => irc.push(formatting::RESET),
                    'C' => irc.push(formatting::COLOR),
                    'H' => {}
                    '%' => irc.push('%'),
                    other => {
                        irc.push('%');
                        irc.push(other);
                    }
                }
            }
            _ => irc.push(c),
        }
    }

    let (plain, spans) = formatting::parse(&irc);
    let mut inlines = Vec::new();
    for span in spans {
        let text = &plain[span.range];
        let mut literal = String::new();
        for c in text.chars() {
            match placeholder_index(c) {
                Some(n) => {
                    if !literal.is_empty() {
                        inlines.push(Inline::Text(Run {
                            text: std::mem::take(&mut literal),
                            style: span.style,
                        }));
                    }
                    if let Some(arg) = args.get(n - 1) {
                        inlines.extend(arg.inlines(span.style));
                    }
                }
                None => literal.push(c),
            }
        }
        if !literal.is_empty() {
            inlines.push(Inline::Text(Run {
                text: literal,
                style: span.style,
            }));
        }
    }
    RichText::new(inlines)
}

/// Check a template against the number of arguments its event has.
pub fn validate(template: &str, arg_count: usize) -> Result<(), String> {
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$'
            && let Some(d) = chars.peek().and_then(|d| d.to_digit(10))
        {
            chars.next();
            if d == 0 || d as usize > arg_count {
                return Err(format!(
                    "${d} is not an argument of this event (it has {arg_count})"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_and_entities() {
        let (left, body) = render(
            "-->$t$1 ($3) has joined $2",
            &[
                Arg::Nick("dave".into()),
                Arg::Channel("#rust".into()),
                Arg::Plain("dave@example.org".into()),
            ],
        );
        assert_eq!(left.text(), "-->");
        assert_eq!(body.text(), "dave (dave@example.org) has joined #rust");
        assert_eq!(body.first_nick(), Some("dave"));
        assert!(matches!(
            body.entity_at(body.len() - 1),
            Some((_, Inline::Channel { name, .. })) if name == "#rust"
        ));
    }

    #[test]
    fn nick_in_left_column() {
        let (left, body) = render(
            "$1$t$2",
            &[Arg::Nick("alice".into()), Arg::Text("hi \x02there".into())],
        );
        assert_eq!(left.first_nick(), Some("alice"));
        assert_eq!(body.text(), "hi there");
        let bold: Vec<bool> = body.runs().map(|(_, s, _)| s.bold).collect();
        assert_eq!(bold, vec![false, true]);
    }

    #[test]
    fn template_styles_apply_to_arguments() {
        let (_, body) = render("%B$1%B said", &[Arg::Nick("bob".into())]);
        let runs: Vec<_> = body
            .runs()
            .map(|(r, s, _)| (body.text()[r].to_string(), s.bold))
            .collect();
        assert_eq!(
            runs,
            vec![("bob".to_string(), true), (" said".to_string(), false)]
        );
        let (_, body) = render("%C04red%O 100%%", &[]);
        assert_eq!(body.text(), "red 100%");
    }

    #[test]
    fn no_separator_and_missing_args() {
        let (left, body) = render("Topic: $2", &[Arg::Plain("x".into())]);
        assert!(left.is_empty());
        assert_eq!(body.text(), "Topic: ");
    }

    #[test]
    fn validation() {
        assert!(validate("$1 and $2$t%B$3", 3).is_ok());
        assert!(validate("$4", 3).is_err());
        assert!(validate("$0", 3).is_err());
        assert!(validate("costs $", 0).is_ok());
    }
}
