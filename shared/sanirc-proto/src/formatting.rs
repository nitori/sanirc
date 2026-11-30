//! IRC text formatting codes (bold, colours, …) → plain text plus style spans.
//!
//! Operates on decoded text: all formatting codes are ASCII control characters,
//! so they survive decoding unchanged.

use std::ops::Range;

pub const BOLD: char = '\x02';
pub const COLOR: char = '\x03';
pub const HEX_COLOR: char = '\x04';
pub const RESET: char = '\x0f';
pub const MONOSPACE: char = '\x11';
pub const REVERSE: char = '\x16';
pub const ITALIC: char = '\x1d';
pub const STRIKETHROUGH: char = '\x1e';
pub const UNDERLINE: char = '\x1f';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// Palette index 0–98 (99 means "default" and is represented as `None`).
    Palette(u8),
    /// `0xRRGGBB` from a hex colour code.
    Rgb(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub monospace: bool,
    pub reverse: bool,
    pub fg: Option<Color>,
    pub bg: Option<Color>,
}

impl Style {
    pub fn is_plain(&self) -> bool {
        *self == Style::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// Byte range into the returned plain text.
    pub range: Range<usize>,
    pub style: Style,
}

/// Parse formatting codes. Returns the visible text and contiguous spans
/// covering it. Other C0 control characters (except tab) are dropped.
pub fn parse(input: &str) -> (String, Vec<Span>) {
    let mut out = String::with_capacity(input.len());
    let mut spans: Vec<Span> = Vec::new();
    let mut style = Style::default();
    let mut span_start = 0;
    let mut chars = input.char_indices().peekable();

    let mut close = |out: &String, style: Style, span_start: &mut usize| {
        if out.len() > *span_start {
            match spans.last_mut() {
                Some(last) if last.style == style && last.range.end == *span_start => {
                    last.range.end = out.len()
                }
                _ => spans.push(Span {
                    range: *span_start..out.len(),
                    style,
                }),
            }
        }
        *span_start = out.len();
    };

    while let Some((i, c)) = chars.next() {
        let before = style;
        match c {
            BOLD => style.bold = !style.bold,
            ITALIC => style.italic = !style.italic,
            UNDERLINE => style.underline = !style.underline,
            STRIKETHROUGH => style.strikethrough = !style.strikethrough,
            MONOSPACE => style.monospace = !style.monospace,
            REVERSE => style.reverse = !style.reverse,
            RESET => style = Style::default(),
            COLOR => {
                let rest = &input[i + 1..];
                match parse_palette_colors(rest) {
                    Some((fg, bg, consumed)) => {
                        style.fg = fg;
                        if let Some(bg) = bg {
                            style.bg = bg;
                        }
                        skip(&mut chars, consumed);
                    }
                    None => {
                        style.fg = None;
                        style.bg = None;
                    }
                }
            }
            HEX_COLOR => {
                let rest = &input[i + 1..];
                match parse_hex_colors(rest) {
                    Some((fg, bg, consumed)) => {
                        style.fg = Some(Color::Rgb(fg));
                        if let Some(bg) = bg {
                            style.bg = Some(Color::Rgb(bg));
                        }
                        skip(&mut chars, consumed);
                    }
                    None => {
                        style.fg = None;
                        style.bg = None;
                    }
                }
            }
            c if c.is_control() && c != '\t' && (c as u32) < 0x20 => {}
            c => {
                out.push(c);
                continue;
            }
        }
        if style != before {
            close(&out, before, &mut span_start);
        }
    }
    close(&out, style, &mut span_start);
    (out, spans)
}

/// Remove all formatting codes.
pub fn strip(input: &str) -> String {
    parse(input).0
}

fn skip(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>, n: usize) {
    for _ in 0..n {
        chars.next();
    }
}

fn digits(s: &str) -> usize {
    s.bytes().take(2).take_while(u8::is_ascii_digit).count()
}

fn palette(s: &str) -> Option<Color> {
    match s.parse::<u8>().ok()? {
        99 => None,
        n => Some(Color::Palette(n)),
    }
}

/// `FG[,BG]` with 1–2 digits each. Returns (fg, bg, bytes consumed).
fn parse_palette_colors(s: &str) -> Option<(Option<Color>, Option<Option<Color>>, usize)> {
    let n = digits(s);
    if n == 0 {
        return None;
    }
    let fg = palette(&s[..n]);
    let rest = &s[n..];
    if let Some(after) = rest.strip_prefix(',') {
        let m = digits(after);
        if m > 0 {
            return Some((fg, Some(palette(&after[..m])), n + 1 + m));
        }
    }
    Some((fg, None, n))
}

fn hex6(s: &str) -> Option<u32> {
    let h = s.get(..6)?;
    if h.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(h, 16).ok()
    } else {
        None
    }
}

fn parse_hex_colors(s: &str) -> Option<(u32, Option<u32>, usize)> {
    let fg = hex6(s)?;
    if let Some(bg) = s[6..].strip_prefix(',').and_then(hex6) {
        return Some((fg, Some(bg), 13));
    }
    Some((fg, None, 6))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styles(input: &str) -> Vec<(String, Style)> {
        let (text, spans) = parse(input);
        spans
            .into_iter()
            .map(|s| (text[s.range].to_string(), s.style))
            .collect()
    }

    #[test]
    fn plain() {
        let (text, spans) = parse("hello world");
        assert_eq!(text, "hello world");
        assert_eq!(spans.len(), 1);
        assert!(spans[0].style.is_plain());
    }

    #[test]
    fn bold_toggle_and_reset() {
        let s = styles("a\x02b\x02c\x02d\x0fe");
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        assert_eq!(
            s,
            vec![
                ("a".into(), Style::default()),
                ("b".into(), bold),
                ("c".into(), Style::default()),
                ("d".into(), bold),
                ("e".into(), Style::default()),
            ]
        );
    }

    #[test]
    fn colors() {
        let s = styles("\x0304red\x0303,01green on black\x03plain");
        assert_eq!(s[0].0, "red");
        assert_eq!(s[0].1.fg, Some(Color::Palette(4)));
        assert_eq!(s[1].1.fg, Some(Color::Palette(3)));
        assert_eq!(s[1].1.bg, Some(Color::Palette(1)));
        assert_eq!(s[2], ("plain".into(), Style::default()));
    }

    #[test]
    fn color_edge_cases() {
        // Three digits: only two are consumed.
        let (text, _) = parse("\x03123");
        assert_eq!(text, "3");
        // A comma without digits is literal text.
        let (text, spans) = parse("\x034,x");
        assert_eq!(text, ",x");
        assert_eq!(spans[0].style.fg, Some(Color::Palette(4)));
        // 99 is the default colour.
        let (_, spans) = parse("\x0399x");
        assert_eq!(spans[0].style.fg, None);
    }

    #[test]
    fn hex_color() {
        let s = styles("\x04FF8800orange\x04x");
        assert_eq!(s[0].1.fg, Some(Color::Rgb(0xFF8800)));
        assert_eq!(s[1], ("x".into(), Style::default()));
    }

    #[test]
    fn strips_other_controls_keeps_unicode() {
        assert_eq!(
            strip("caf\u{e9}\x07 \x1d\u{1F600}\x1d\tok"),
            "caf\u{e9} \u{1F600}\tok"
        );
    }
}
