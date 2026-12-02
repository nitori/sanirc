//! Buffers: scrollback plus (usually) an input target.

use std::collections::{HashSet, VecDeque};
use std::ops::Range;

use gpui::{Hsla, ListAlignment, ListState, SharedString, px};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use sanirc_config::JoinPartMode;
use sanirc_text::{RichText, Templates, TextEvent, runs};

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
    /// A join, part, quit or nick change line: the run of them it belongs to
    /// (the id of the run's first line), which can be collapsed or hidden.
    /// Set when the line is added to a buffer.
    pub run: Option<u64>,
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
            run: None,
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
    /// How runs of join, part, quit and nick change lines appear.
    joinpart: JoinPartMode,
    /// The runs expanded by the user (by run id); only used when collapsing.
    expanded: HashSet<u64>,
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
            joinpart: JoinPartMode::default(),
            expanded: HashSet::new(),
            max_lines: DEFAULT_MAX_LINES,
        }
    }

    /// Show, collapse or hide the runs, including the lines already here.
    pub fn set_joinpart(&mut self, mode: JoinPartMode) {
        if self.joinpart != mode {
            self.joinpart = mode;
            self.remeasure();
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
    ///
    /// A join, part, quit or nick change line joins the run of the line before
    /// it, or starts one. Hidden ones (mode hide) count as nothing new.
    pub fn push(&mut self, mut line: Line, level: Activity, visible: bool, seen: bool) {
        let ix = if line.delivery.waiting() {
            self.lines.len()
        } else {
            self.settled_end()
        };
        let mut grows = None;
        if line.event.as_ref().is_some_and(runs::in_run) {
            let before = ix.checked_sub(1).and_then(|i| self.lines[i].run);
            grows = before;
            line.run = Some(before.unwrap_or(self.line_id(ix)));
        }
        let hidden = line.run.is_some() && self.joinpart == JoinPartMode::Hide;
        // A marker above the very first line would tell nothing.
        if !seen && !hidden && self.marker.is_none() && !self.lines.is_empty() {
            self.marker = Some(self.line_id(ix));
        }
        self.lines.insert(ix, line);
        self.list.splice(ix..ix, 1);
        self.trim();
        // The run's summary changed: measure its first line again.
        if let Some(run) = grows {
            let head = self.index_of(run).unwrap_or(0);
            self.list.splice(head..head + 1, 1);
        }
        if !visible && !hidden {
            self.activity = self.activity.max(level);
        }
    }

    /// The index of line `id`, if it is still here.
    fn index_of(&self, id: u64) -> Option<usize> {
        let ix = usize::try_from(id.checked_sub(self.first_id)?).ok()?;
        (ix < self.lines.len()).then_some(ix)
    }

    /// The first line of its run (also when the run's real first line was
    /// dropped from the scrollback).
    fn run_head(&self, ix: usize) -> bool {
        let run = self.lines[ix].run;
        run.is_some() && (ix == 0 || self.lines[ix - 1].run != run)
    }

    /// Where the run of line `ix` ends (exclusive).
    fn run_end(&self, ix: usize) -> usize {
        let run = self.lines[ix].run;
        ix + self.lines.range(ix..).take_while(|l| l.run == run).count()
    }

    /// When collapsing and line `ix` starts a run of two or more: the run's
    /// lines, which line `ix` sums up, and whether they are shown below it.
    pub fn summary(&self, ix: usize) -> Option<(Range<usize>, bool)> {
        if self.joinpart != JoinPartMode::Collapse || ix >= self.lines.len() || !self.run_head(ix) {
            return None;
        }
        let end = self.run_end(ix);
        let run = self.lines[ix].run?;
        (end - ix >= 2).then(|| (ix..end, self.expanded.contains(&run)))
    }

    /// Line `ix` isn't drawn: hidden, or inside a collapsed run (whose first
    /// line draws the summary instead).
    pub fn hidden(&self, ix: usize) -> bool {
        let Some(run) = self.lines.get(ix).and_then(|l| l.run) else {
            return false;
        };
        match self.joinpart {
            JoinPartMode::Show => false,
            JoinPartMode::Hide => true,
            JoinPartMode::Collapse => !self.run_head(ix) && !self.expanded.contains(&run),
        }
    }

    /// Line `ix` is drawn as itself: not hidden, and not the first line of a
    /// collapsed run (which draws only the summary).
    pub fn line_shown(&self, ix: usize) -> bool {
        !self.hidden(ix) && !matches!(self.summary(ix), Some((_, false)))
    }

    /// The rows line `ix` takes, counting a wrapped line as one: none when
    /// hidden, two for the first line of an expanded run (the summary, then
    /// the line itself). The scroll bar estimates with this.
    pub fn rows(&self, ix: usize) -> u32 {
        if ix >= self.lines.len() || self.hidden(ix) {
            0
        } else if matches!(self.summary(ix), Some((_, true))) {
            2
        } else {
            1
        }
    }

    /// The rows above line `first` and below line `last`.
    pub fn rows_outside(&self, first: usize, last: usize) -> (u32, u32) {
        let above = (0..first).map(|ix| self.rows(ix)).sum();
        let below = (last + 1..self.lines.len()).map(|ix| self.rows(ix)).sum();
        (above, below)
    }

    /// The line `row` rows from the top, and how many rows into it that is;
    /// none past the last line.
    pub fn line_at_row(&self, row: f32) -> Option<(usize, f32)> {
        let mut start = 0.;
        for ix in 0..self.lines.len() {
            let rows = self.rows(ix) as f32;
            if rows > 0. && row < start + rows {
                return Some((ix, (row - start).max(0.)));
            }
            start += rows;
        }
        None
    }

    /// Expand or collapse the run whose first shown line is line `id`.
    pub fn toggle_run(&mut self, id: u64) {
        let Some(ix) = self.index_of(id) else { return };
        let Some(run) = self.lines[ix].run else {
            return;
        };
        if !self.expanded.remove(&run) {
            self.expanded.insert(run);
        }
        let end = self.run_end(ix);
        self.list.splice(ix..end, end - ix);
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
        self.expanded.clear();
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

    fn join(nick: &str) -> Line {
        let mut line = Line::event(format!("{nick} joined"));
        line.event = Some(TextEvent::Join {
            nick: nick.into(),
            channel: "#c".into(),
            host: "h".into(),
        });
        line
    }

    fn runs(b: &Buffer) -> Vec<Option<u64>> {
        b.lines.iter().map(|l| l.run).collect()
    }

    #[test]
    fn runs_form_and_collapse() {
        let mut b = Buffer::new(BufferKind::Channel, b"#c".to_vec(), "#c");
        let push = |b: &mut Buffer, line: Line| b.push(line, Activity::Events, false, false);
        push(&mut b, Line::event("hello"));
        push(&mut b, join("a"));
        push(&mut b, Line::event("message"));
        push(&mut b, join("b"));
        push(&mut b, join("c"));
        push(&mut b, join("d"));
        assert_eq!(runs(&b), [None, Some(1), None, Some(3), Some(3), Some(3)]);
        // Collapse (the default): a single line stays, a run of three shows
        // as its first line.
        assert_eq!(b.summary(1), None);
        assert!(!b.hidden(1));
        assert_eq!(b.summary(3), Some((3..6, false)));
        assert_eq!(b.summary(4), None);
        assert_eq!(
            (0..6).map(|i| b.hidden(i)).collect::<Vec<_>>(),
            [false, false, false, false, true, true]
        );
        b.toggle_run(3);
        assert_eq!(b.summary(3), Some((3..6, true)));
        assert!(!b.hidden(4) && !b.hidden(5));
        b.toggle_run(3);
        assert!(b.hidden(4));

        b.set_joinpart(JoinPartMode::Show);
        assert_eq!(b.summary(3), None);
        assert!((0..6).all(|i| !b.hidden(i)));
        b.set_joinpart(JoinPartMode::Hide);
        assert_eq!(
            (0..6).map(|i| b.hidden(i)).collect::<Vec<_>>(),
            [false, true, false, true, true, true]
        );
    }

    #[test]
    fn rows_follow_what_is_drawn() {
        let mut b = Buffer::new(BufferKind::Channel, b"#c".to_vec(), "#c");
        let push = |b: &mut Buffer, line: Line| b.push(line, Activity::Events, false, false);
        push(&mut b, Line::event("hello"));
        push(&mut b, join("a"));
        push(&mut b, join("b"));
        push(&mut b, join("c"));
        push(&mut b, Line::event("bye"));
        let rows = |b: &Buffer| (0..5).map(|i| b.rows(i)).collect::<Vec<_>>();
        // Collapsed: the run is its summary.
        assert_eq!(rows(&b), [1, 1, 0, 0, 1]);
        assert_eq!(b.rows_outside(1, 1), (1, 1));
        assert_eq!(b.line_at_row(0.5), Some((0, 0.5)));
        assert_eq!(b.line_at_row(2.25), Some((4, 0.25)));
        assert_eq!(b.line_at_row(3.), None);
        // Expanded: the summary and every line.
        b.toggle_run(1);
        assert_eq!(rows(&b), [1, 2, 1, 1, 1]);
        assert_eq!(b.rows_outside(0, 2), (0, 2));
        assert_eq!(b.line_at_row(2.5), Some((1, 1.5)));
        b.set_joinpart(JoinPartMode::Hide);
        assert_eq!(rows(&b), [1, 0, 0, 0, 1]);
        assert_eq!(b.line_at_row(1.), Some((4, 0.)));
    }

    #[test]
    fn runs_survive_trimming_and_waiting_messages() {
        let mut b = Buffer::new(BufferKind::Channel, b"#c".to_vec(), "#c");
        let push = |b: &mut Buffer, line: Line| b.push(line, Activity::None, true, true);
        push(&mut b, join("a"));
        push(&mut b, join("b"));
        // Ours, still waiting: later joins go above it, into the run.
        push(&mut b, Line::event("mine").pending(1));
        push(&mut b, join("c"));
        assert_eq!(runs(&b), [Some(0), Some(0), Some(0), None]);
        assert_eq!(b.summary(0), Some((0..3, false)));
        assert!(b.settle(1, Delivery::Sent, None));
        // The run's real first line goes: the next one sums it up.
        b.set_max_lines(3);
        assert_eq!(texts(&b), ["b joined", "c joined", "mine"]);
        assert_eq!(b.summary(0), Some((0..2, false)));
        assert!(b.hidden(1));
        // After our message, a new run starts.
        b.set_max_lines(10);
        push(&mut b, join("d"));
        assert_eq!(texts(&b), ["b joined", "c joined", "mine", "d joined"]);
        assert_eq!(runs(&b)[2..], [None, Some(b.line_id(3))]);
    }

    #[test]
    fn hidden_lines_are_nothing_new() {
        let mut b = Buffer::new(BufferKind::Channel, b"#c".to_vec(), "#c");
        b.set_joinpart(JoinPartMode::Hide);
        b.push(Line::event("hello"), Activity::None, true, true);
        b.push(join("a"), Activity::Events, false, false);
        assert_eq!((b.activity, b.marker), (Activity::None, None));
        b.set_joinpart(JoinPartMode::Collapse);
        b.push(join("b"), Activity::Events, false, false);
        assert_eq!((b.activity, b.marker), (Activity::Events, Some(2)));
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
