//! Buffers: scrollback plus (usually) an input target.

use std::collections::VecDeque;

use gpui::{Hsla, ListAlignment, ListState, SharedString, px};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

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
    pub list: ListState,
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
            list: ListState::new(0, ListAlignment::Bottom, px(512.)),
            activity: Activity::None,
            joined: false,
        }
    }

    /// Append a line. `visible`: the buffer is on screen, so no activity is recorded.
    pub fn push(&mut self, line: Line, level: Activity, visible: bool) {
        self.lines.push_back(line);
        let n = self.lines.len();
        self.list.splice(n - 1..n - 1, 1);
        if self.lines.len() > MAX_LINES {
            self.lines.pop_front();
            self.list.splice(0..1, 0);
        }
        if !visible {
            self.activity = self.activity.max(level);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.list.reset(0);
    }
}
