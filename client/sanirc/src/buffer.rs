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
}

pub use sanirc_text::LineKind;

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
    pub fn push(&mut self, line: Line, level: Activity, visible: bool, seen: bool) {
        // A marker above the very first line would tell nothing.
        if !seen && self.marker.is_none() && !self.lines.is_empty() {
            self.marker = Some(self.line_id(self.lines.len()));
        }
        self.lines.push_back(line);
        let n = self.lines.len();
        self.list.splice(n - 1..n - 1, 1);
        self.trim();
        if !visible {
            self.activity = self.activity.max(level);
        }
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
