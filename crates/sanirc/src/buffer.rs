//! Buffers: scrollback plus (usually) an input target.

use std::collections::VecDeque;

use gpui::{Hsla, ListAlignment, ListState, SharedString, px};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use crate::selection::{TextPos, TextSelection};

const MAX_LINES: usize = 5000;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Message,
    Action,
    Notice,
    Event,
    Error,
    Raw,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub time: SharedString,
    /// Left column: nick, or a marker like `*`, `-->`, `!`.
    pub prefix: SharedString,
    pub prefix_color: Option<Hsla>,
    /// Decoded text, formatting codes still embedded.
    pub text: SharedString,
    pub kind: LineKind,
    pub highlight: bool,
    /// Sender of a message, notice or action, for nick context actions.
    pub nick: Option<SharedString>,
}

impl Line {
    pub fn new(
        kind: LineKind,
        prefix: impl Into<SharedString>,
        text: impl Into<SharedString>,
    ) -> Self {
        Self {
            time: format_time(None),
            prefix: prefix.into(),
            prefix_color: None,
            text: text.into(),
            kind,
            highlight: false,
            nick: None,
        }
    }

    pub fn event(text: impl Into<SharedString>) -> Self {
        Self::new(LineKind::Event, "*", text)
    }

    pub fn error(text: impl Into<SharedString>) -> Self {
        Self::new(LineKind::Error, "!", text)
    }

    pub fn at(mut self, time: Option<Timestamp>) -> Self {
        self.time = format_time(time);
        self
    }

    pub fn colored(mut self, color: Hsla) -> Self {
        self.prefix_color = Some(color);
        self
    }

    pub fn with_nick(mut self, nick: impl Into<SharedString>) -> Self {
        self.nick = Some(nick.into());
        self
    }

    pub fn highlighted(mut self, highlight: bool) -> Self {
        self.highlight = highlight;
        self
    }
}

pub fn format_time(time: Option<Timestamp>) -> SharedString {
    let zoned = match time {
        Some(t) => t.to_zoned_datetime(TimeZone::system()),
        None => ZonedDateTime::now(),
    };
    zoned.strftime("%H:%M").to_string().into()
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
        }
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
        if self.lines.len() > MAX_LINES {
            self.lines.pop_front();
            self.list.splice(0..1, 0);
            self.first_id += 1;
            self.trim_selection();
        }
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
