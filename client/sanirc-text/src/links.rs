//! Link detection in displayed message text (`docs/client/features/search-and-urls.md`).
//!
//! Works on text with formatting codes already removed, so codes inside a URL
//! don't break it. Detected: URLs with a known scheme, `www.` addresses and
//! channel names. Bare domains (needs the public-suffix list), e-mail addresses
//! and IP addresses are not detected yet.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Url,
    Channel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Byte range in the text.
    pub range: Range<usize>,
    pub kind: LinkKind,
    /// What to open: the URL (with a scheme added for `www.`), or the channel.
    pub target: String,
}

const SCHEMES: &[&str] = &[
    "https://",
    "http://",
    "ftp://",
    "ircs://",
    "irc://",
    "gopher://",
    "gemini://",
    "mailto:",
    "magnet:",
];

/// Punctuation that usually ends a sentence rather than a link.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '"'];

/// All links in `text`, in order. `chantypes` are the channel prefixes of the
/// network (`CHANTYPES`).
pub fn detect(text: &str, chantypes: &[u8]) -> Vec<Link> {
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let boundary = prev.is_none_or(|p| !p.is_alphanumeric() && p != '_');
        prev = Some(c);
        if !boundary {
            continue;
        }
        let rest = &text[i..];
        let found = url_at(rest).or_else(|| {
            let channel_start = prev_allows_channel(text, i) && c.is_ascii();
            (channel_start && chantypes.contains(&(c as u8)))
                .then(|| channel_at(rest))
                .flatten()
        });
        if let Some(mut link) = found {
            let len = link.range.end;
            link.range = i..i + len;
            out.push(link);
            // Skip the rest of the link.
            while iter.peek().is_some_and(|&(j, _)| j < i + len) {
                prev = iter.next().map(|(_, c)| c);
            }
        }
    }
    out
}

/// The link starting at the beginning of `s`, with a range relative to `s`.
fn url_at(s: &str) -> Option<Link> {
    // `get` returns None inside a multi-byte character.
    let lower_prefix = |p: &str| s.get(..p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p));
    let (prefix_len, www) = if let Some(scheme) = SCHEMES.iter().find(|p| lower_prefix(p)) {
        (scheme.len(), false)
    } else if lower_prefix("www.") {
        (4, true)
    } else {
        return None;
    };
    let end = s
        .char_indices()
        .find(|&(_, c)| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"'))
        .map_or(s.len(), |(i, _)| i);
    let len = trim_trailing(&s[..end]);
    // Nothing after the scheme (or a bare `www.`): not a link.
    if len <= prefix_len || (www && !s[prefix_len..len].contains('.')) {
        return None;
    }
    let text = &s[..len];
    Some(Link {
        range: 0..len,
        kind: LinkKind::Url,
        target: if www {
            format!("http://{text}")
        } else {
            text.to_string()
        },
    })
}

/// A channel name must follow the start of the text, whitespace or an opening
/// bracket/quote, so `C#` and `foo#bar` don't link.
fn prev_allows_channel(text: &str, i: usize) -> bool {
    text[..i]
        .chars()
        .next_back()
        .is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '[' | '{' | '<' | '"' | '\''))
}

fn channel_at(s: &str) -> Option<Link> {
    let end = s
        .char_indices()
        .skip(1)
        .find(|&(_, c)| c.is_whitespace() || c.is_control() || c == ',')
        .map_or(s.len(), |(i, _)| i);
    let len = trim_trailing(&s[..end]);
    let name = &s[..len];
    // `#` alone, or only digits (`issue #12`), is not a channel.
    if name.len() < 2 || name[1..].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Link {
        range: 0..len,
        kind: LinkKind::Channel,
        target: name.to_string(),
    })
}

/// Length of `s` without trailing punctuation and unbalanced closing brackets
/// (balanced ones stay: `https://en.wikipedia.org/wiki/Rust_(language)`).
fn trim_trailing(s: &str) -> usize {
    let mut end = s.len();
    loop {
        let Some(last) = s[..end].chars().next_back() else {
            return end;
        };
        let unbalanced = |open: char, close: char| {
            last == close && s[..end].matches(open).count() < s[..end].matches(close).count()
        };
        if TRAILING.contains(&last)
            || unbalanced('(', ')')
            || unbalanced('[', ']')
            || unbalanced('{', '}')
        {
            end -= last.len_utf8();
        } else {
            return end;
        }
    }
}

/// The link containing byte `offset`, if any.
pub fn link_at(links: &[Link], offset: usize) -> Option<&Link> {
    links
        .iter()
        .find(|l| l.range.start <= offset && offset < l.range.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(&str, LinkKind)> {
        detect(text, b"#&")
            .into_iter()
            .map(|l| (&text[l.range], l.kind))
            .collect()
    }

    #[test]
    fn urls() {
        assert_eq!(
            found("see https://example.com/a?b=c, ok"),
            vec![("https://example.com/a?b=c", LinkKind::Url)]
        );
        assert_eq!(
            found("(https://en.wikipedia.org/wiki/Rust_(language))."),
            vec![(
                "https://en.wikipedia.org/wiki/Rust_(language)",
                LinkKind::Url
            )]
        );
        assert_eq!(
            found("HTTP://X.ORG!"),
            vec![("HTTP://X.ORG", LinkKind::Url)]
        );
        assert_eq!(
            found("<https://a.b/c>"),
            vec![("https://a.b/c", LinkKind::Url)]
        );
        assert!(found("http:// nothing").is_empty());
        assert!(found("xhttps://a.b").is_empty());
        assert_eq!(
            found("mailto:me@example.com"),
            vec![("mailto:me@example.com", LinkKind::Url)]
        );
    }

    #[test]
    fn www_gets_a_scheme() {
        let links = detect("go to www.example.com/x.", b"#");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "http://www.example.com/x");
        assert!(detect("www. is not", b"#").is_empty());
    }

    #[test]
    fn channels() {
        assert_eq!(
            found("join #rust, or &local."),
            vec![("#rust", LinkKind::Channel), ("&local", LinkKind::Channel)]
        );
        assert!(found("C# and foo#bar and issue #12 and #").is_empty());
        assert_eq!(found("(#chan)"), vec![("#chan", LinkKind::Channel)]);
        // A URL fragment is part of the URL, not a channel.
        assert_eq!(
            found("https://a.b/#frag"),
            vec![("https://a.b/#frag", LinkKind::Url)]
        );
    }

    #[test]
    fn multibyte_text() {
        assert_eq!(
            found("ünïcödé https://ä.example/ö …"),
            vec![("https://ä.example/ö", LinkKind::Url)]
        );
    }

    #[test]
    fn lookup() {
        let links = detect("a https://x.y b", b"#");
        assert!(link_at(&links, 1).is_none());
        assert_eq!(link_at(&links, 2).unwrap().target, "https://x.y");
        assert!(link_at(&links, 13).is_none());
    }
}
