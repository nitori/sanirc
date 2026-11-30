//! Buffers: scrollback plus (usually) an input target.

use std::collections::VecDeque;

use gpui::{Hsla, ListAlignment, ListState, SharedString, px};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use sanirc_text::{RichText, Templates, TextEvent};

use crate::selection::{TextPos, TextSelection};

/// Lines kept per buffer until the setting (`display.scrollback_lines`) says
/// otherwise.
const DEFAULT_MAX_LINES: usize = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    #[default]
    None,
    Events,
    Messages,
    Highlight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Status,
    Server,
    Channel,
    Query,
    /// Protocol lines of one network, for debugging.
    Raw,
    /// Notices from the server, with `display.server_notice_target = dedicated`.
    ServerNotices,
}

pub use sanirc_text::LineKind;

/// Whether a message of ours reached the server (`echo-message`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delivery {
    /// Delivered (or not ours, or no echo to wait for).
    #[default]
    Sent,
    /// Shown before the server confirmed it; looks like a sent line.
    Pending,
    /// Still no echo a few seconds after sending: dimmed.
    Late,
    /// The server refused it: red.
    Failed,
    /// No answer came (disconnected, or given up): dimmed.
    Unconfirmed,
}

impl Delivery {
    /// Still waiting for the echo: such lines stay below everything else.
    pub fn waiting(self) -> bool {
        matches!(self, Delivery::Pending | Delivery::Late)
    }
}

/// One displayed line: time, left column and body.
#[derive(Clone, Debug)]
pub struct Line {
    /// When it happened (server time if the server sent one).
    pub time: Timestamp,
    pub kind: LineKind,
    /// Left column: a nick (as a nick entity), or a marker like `*`, `-->`, `!`.
    pub prefix: RichText,
    /// The message or event text, parsed once and enriched with links and nicks.
    pub body: RichText,
    /// Colour of the left column when it isn't derived from a nick.
    pub prefix_color: Option<Hsla>,
    pub highlight: bool,
    /// What the line is about, if it came from a text event; kept so the line
    /// can be re-rendered with other templates.
    pub event: Option<TextEvent>,
    /// A message of ours sent with `echo-message`: the connection's id for
    /// it, to find the line when the echo (or its refusal) comes.
    pub echo: Option<u64>,
    pub delivery: Delivery,
}

impl Line {
    /// A line from strings; `text` may contain IRC formatting codes.
    pub fn new(kind: LineKind, prefix: impl AsRef<str>, text: impl AsRef<str>) -> Self {
        Self::rich(
            kind,
            RichText::plain(prefix.as_ref()),
            RichText::from_irc(text.as_ref()),
        )
    }

    pub fn rich(kind: LineKind, prefix: RichText, body: RichText) -> Self {
        Self {
            time: Timestamp::now(),
            kind,
            prefix,
            body,
            prefix_color: None,
            highlight: false,
            event: None,
            echo: None,
            delivery: Delivery::Sent,
        }
    }

    /// A line for a text event, formatted with `templates`.
    pub fn from_event(templates: &Templates, event: TextEvent) -> Self {
        let (prefix, body) = templates.render(&event);
        let mut line = Self::rich(event.kind().line_kind(), prefix, body);
        line.event = Some(event);
        line
    }

    pub fn event(text: impl AsRef<str>) -> Self {
        Self::new(LineKind::Event, "*", text)
    }

    pub fn error(text: impl AsRef<str>) -> Self {
        Self::new(LineKind::Error, "!", text)
    }

    pub fn at(mut self, time: Option<Timestamp>) -> Self {
        if let Some(t) = time {
            self.time = t;
        }
        self
    }

    pub fn colored(mut self, color: Hsla) -> Self {
        self.prefix_color = Some(color);
        self
    }

    pub fn highlighted(mut self, highlight: bool) -> Self {
        self.highlight = highlight;
        self
    }

    /// A message of ours waiting for echo `id`.
    pub fn pending(mut self, id: u64) -> Self {
        self.echo = Some(id);
        self.delivery = Delivery::Pending;
        self
    }

    /// The time as shown in the time column.
    pub fn time_text(&self) -> String {
        format_time(self.time)
    }
}

pub fn format_time(time: Timestamp) -> String {
    time.to_zoned_datetime(TimeZone::system())
        .strftime("%H:%M")
        .to_string()
}

pub struct Buffer {
    pub kind: BufferKind,
    /// Channel or nick as raw bytes (empty for server/status buffers).
    pub target: Vec<u8>,
    pub title: SharedString,
    pub lines: VecDeque<Line>,
    /// Id of `lines[0]`; ids stay stable when old lines are dropped.
    pub first_id: u64,
    pub list: ListState,
    pub selection: Option<TextSelection>,
    /// Id of the first line the user hasn't seen; the marker line is drawn
    /// above it.
    pub marker: Option<u64>,
    pub activity: Activity,
    /// Channels: currently joined.
    pub joined: bool,
    /// Older lines are dropped beyond this many.
    max_lines: usize,
}

impl Buffer {
    pub fn new(kind: BufferKind, target: Vec<u8>, title: impl Into<SharedString>) -> Self {
        Self {
            kind,
            target,
            title: title.into(),
            lines: VecDeque::new(),
            first_id: 0,
            list: ListState::new(0, ListAlignment::Bottom, px(512.)),
            selection: None,
            marker: None,
            activity: Activity::None,
            joined: false,
            max_lines: DEFAULT_MAX_LINES,
        }
    }

    /// Keep at most `max` lines (at least one), dropping the oldest now if needed.
    pub fn set_max_lines(&mut self, max: usize) {
        self.max_lines = max.max(1);
        self.trim();
    }

    fn trim(&mut self) {
        let excess = self.lines.len().saturating_sub(self.max_lines);
        if excess == 0 {
            return;
        }
        self.lines.drain(..excess);
        self.list.splice(0..excess, 0);
        self.first_id += excess as u64;
        self.trim_selection();
    }

    /// Append a line. `visible`: the buffer is selected, so no activity is
    /// recorded. `seen`: it is also on screen and scrolled to the bottom in the
    /// focused window; otherwise the line may start a marker.
    ///
    /// Our messages still waiting for their echo stay at the end: other lines
    /// go above them, since the server had them first. That way the order
    /// becomes the server's once the echoes arrive.
    pub fn push(&mut self, line: Line, level: Activity, visible: bool, seen: bool) {
        let ix = if line.delivery.waiting() {
            self.lines.len()
        } else {
            self.settled_end()
        };
        // A marker above the very first line would tell nothing.
        if !seen && self.marker.is_none() && !self.lines.is_empty() {
            self.marker = Some(self.line_id(ix));
        }
        self.lines.insert(ix, line);
        self.list.splice(ix..ix, 1);
        self.trim();
        if !visible {
            self.activity = self.activity.max(level);
        }
    }

    /// Where the lines waiting for their echo start (the end if none are).
    fn settled_end(&self) -> usize {
        let waiting = self
            .lines
            .iter()
            .rev()
            .take_while(|l| l.delivery.waiting())
            .count();
        self.lines.len() - waiting
    }

    /// The answer for our message `echo` came: mark its line. A line that is
    /// no longer waiting leaves the end and goes just above the lines still
    /// waiting, which is where the server put it. `time`: the server's.
    /// Whether the line is here.
    pub fn settle(&mut self, echo: u64, delivery: Delivery, time: Option<Timestamp>) -> bool {
        let Some(ix) = self.lines.iter().rposition(|l| l.echo == Some(echo)) else {
            return false;
        };
        let line = &mut self.lines[ix];
        let was_waiting = line.delivery.waiting();
        line.delivery = delivery;
        if let Some(t) = time {
            line.time = t;
        }
        if was_waiting && !delivery.waiting() {
            let line = self.lines.remove(ix).expect("found above");
            self.list.splice(ix..ix + 1, 0);
            let at = self.settled_end();
            self.lines.insert(at, line);
            self.list.splice(at..at, 1);
        } else {
            self.list.splice(ix..ix + 1, 1);
        }
        true
    }

    pub fn clear(&mut self) {
        self.first_id += self.lines.len() as u64;
        self.lines.clear();
        self.list.reset(0);
        self.selection = None;
        self.marker = None;
    }

    /// Forget the measured line heights (the line layout changed, e.g. the nick
    /// column width), keeping the scroll position.
    pub fn remeasure(&self) {
        let n = self.list.item_count();
        let top = self.list.logical_scroll_top();
        self.list.splice(0..n, n);
        // Following the bottom survives the splice; a scrolled-up view doesn't.
        if top.item_ix < n {
            self.list.scroll_to(top);
        }
    }

    /// The view follows the newest line (not scrolled up).
    pub fn at_bottom(&self) -> bool {
        self.list.logical_scroll_top().item_ix >= self.list.item_count()
    }

    pub fn line_id(&self, ix: usize) -> u64 {
        self.first_id + ix as u64
    }

    pub fn line(&self, id: u64) -> Option<&Line> {
        let ix = usize::try_from(id.checked_sub(self.first_id)?).ok()?;
        self.lines.get(ix)
    }

    /// Keep the selection inside the lines that still exist.
    fn trim_selection(&mut self) {
        let first = TextPos::new(self.first_id, 0);
        if let Some(sel) = &mut self.selection {
            if sel.end <= first {
                self.selection = None;
            } else if sel.start < first {
                sel.start = first;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(b: &Buffer) -> Vec<&str> {
        b.lines.iter().map(|l| l.body.text()).collect()
    }

    #[test]
    fn our_waiting_messages_stay_below_until_settled() {
        let mut b = Buffer::new(BufferKind::Channel, b"#c".to_vec(), "#c");
        let push = |b: &mut Buffer, line: Line| b.push(line, Activity::None, true, true);
        push(&mut b, Line::event("a"));
        push(&mut b, Line::event("mine 1").pending(1));
        push(&mut b, Line::event("mine 2").pending(2));
        // The server had it before ours.
        push(&mut b, Line::event("theirs"));
        assert_eq!(texts(&b), ["a", "theirs", "mine 1", "mine 2"]);
        // Late: still waiting, still at the end.
        assert!(b.settle(1, Delivery::Late, None));
        assert_eq!(texts(&b), ["a", "theirs", "mine 1", "mine 2"]);
        // Confirmed while 1 still waits: above it.
        assert!(b.settle(2, Delivery::Sent, None));
        assert_eq!(texts(&b), ["a", "theirs", "mine 2", "mine 1"]);
        push(&mut b, Line::event("later"));
        assert_eq!(texts(&b), ["a", "theirs", "mine 2", "later", "mine 1"]);
        // Refused: no longer waiting, so new lines go below it.
        assert!(b.settle(1, Delivery::Failed, None));
        push(&mut b, Line::event("last"));
        assert_eq!(
            texts(&b),
            ["a", "theirs", "mine 2", "later", "mine 1", "last"]
        );
        assert_eq!(b.lines[4].delivery, Delivery::Failed);
        assert!(!b.settle(99, Delivery::Sent, None));
    }
}
