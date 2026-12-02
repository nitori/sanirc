//! The floating scroll bar over the scrollback: where its thumb goes, and when
//! it shows (docs/client/features/message-display.md, "Scrollback"). The
//! workspace measures the view and paints it.

use std::time::{Duration, Instant};

use gpui::{Pixels, px};

/// Width of the strip on the right edge that shows and grabs the bar.
pub const STRIP: Pixels = px(12.);
/// Width of the thumb, and while hovered or dragged.
pub const THUMB: Pixels = px(6.);
pub const THUMB_ACTIVE: Pixels = px(8.);
/// Between the thumb and the right edge.
pub const INSET: Pixels = px(2.);
/// The thumb is never shorter than this.
pub const MIN_THUMB: Pixels = px(32.);
/// Shown this long after the last scroll, hover or drag, then fading out.
pub const LINGER: Duration = Duration::from_millis(1000);
const FADE: Duration = Duration::from_millis(250);

/// The content around the view, in pixels: measured on screen, estimated
/// beyond it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub above: Pixels,
    pub view: Pixels,
    pub below: Pixels,
}

impl Metrics {
    /// How far the view can scroll.
    pub fn range(&self) -> Pixels {
        self.above + self.below
    }
}

/// The thumb on its track, from the track's top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub top: Pixels,
    pub len: Pixels,
}

impl Thumb {
    pub fn contains(&self, y: Pixels) -> bool {
        y >= self.top && y < self.top + self.len
    }
}

/// The thumb on a track `track` long; none when everything fits.
pub fn thumb(track: Pixels, m: Metrics) -> Option<Thumb> {
    let range = m.range();
    if range < px(1.) || track <= MIN_THUMB {
        return None;
    }
    let len = (track * (m.view / (range + m.view)))
        .max(MIN_THUMB)
        .min(track);
    Some(Thumb {
        top: (track - len) * (m.above / range),
        len,
    })
}

/// How far down the scroll range a thumb `len` long at `top` is, 0 to 1.
pub fn fraction(track: Pixels, len: Pixels, top: Pixels) -> f32 {
    let free = track - len;
    if free <= px(0.) {
        return 1.;
    }
    (top / free).clamp(0., 1.)
}

/// A drag of the thumb. The thumb follows the mouse; its length and the
/// scroll range stay as they were when it started.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    /// Where the thumb was grabbed, from its top.
    pub grab: Pixels,
    /// The track's top in the window, and its length.
    pub track_top: Pixels,
    pub track: Pixels,
    pub thumb: Thumb,
    pub range: Pixels,
    /// The height of one row, for turning pixels into lines.
    pub row: Pixels,
}

impl Drag {
    /// Move the thumb with the mouse at `y`; how far down the range it is.
    pub fn move_to(&mut self, y: Pixels) -> f32 {
        let top = (y - self.track_top - self.grab)
            .max(px(0.))
            .min(self.track - self.thumb.len);
        self.thumb.top = top;
        fraction(self.track, self.thumb.len, top)
    }
}

/// When the bar shows.
#[derive(Debug, Default)]
pub struct Visibility {
    /// Shown until then, then fading out.
    until: Option<Instant>,
    /// The mouse is over the strip.
    pub hovered: bool,
    pub drag: Option<Drag>,
}

impl Visibility {
    /// Show it for a while from `now` (the view scrolled, or a hover or drag
    /// ended).
    pub fn linger(&mut self, now: Instant) {
        self.until = Some(now + LINGER);
    }

    /// Hovered or not; whether that changed.
    pub fn hover(&mut self, hovered: bool, now: Instant) -> bool {
        if self.hovered == hovered {
            return false;
        }
        self.hovered = hovered;
        if !hovered {
            self.linger(now);
        }
        true
    }

    /// 1 while shown, falling to 0 as it fades out.
    pub fn opacity(&self, now: Instant) -> f32 {
        if self.hovered || self.drag.is_some() {
            return 1.;
        }
        match self.until {
            Some(until) if now <= until => 1.,
            Some(until) => {
                1. - (now.duration_since(until).as_secs_f32() / FADE.as_secs_f32()).min(1.)
            }
            None => 0.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(above: f32, view: f32, below: f32) -> Metrics {
        Metrics {
            above: px(above),
            view: px(view),
            below: px(below),
        }
    }

    #[test]
    fn thumb_shows_the_view_in_the_content() {
        // Everything fits: no thumb.
        assert_eq!(thumb(px(400.), metrics(0., 400., 0.)), None);
        // A quarter of the content, at the top, the middle, the bottom.
        let at = |above, below| {
            let t = thumb(px(400.), metrics(above, 100., below)).unwrap();
            (f32::from(t.top), f32::from(t.len))
        };
        assert_eq!(at(0., 300.), (0., 100.));
        assert_eq!(at(150., 150.), (150., 100.));
        assert_eq!(at(300., 0.), (300., 100.));
        // Long content: the thumb keeps its minimum length and still reaches
        // both ends.
        assert_eq!(at(0., 99_900.), (0., 32.));
        assert_eq!(at(99_900., 0.), (368., 32.));
    }

    #[test]
    fn dragging_maps_back_to_the_range() {
        let m = metrics(0., 100., 300.);
        let t = thumb(px(400.), m).unwrap();
        let mut drag = Drag {
            grab: px(10.),
            track_top: px(50.),
            track: px(400.),
            thumb: t,
            range: m.range(),
            row: px(18.),
        };
        assert_eq!(drag.move_to(px(60.)), 0.);
        assert_eq!(drag.move_to(px(210.)), 0.5);
        assert_eq!(drag.thumb.top, px(150.));
        // Past the ends: clamped.
        assert_eq!(drag.move_to(px(1000.)), 1.);
        assert_eq!(drag.thumb.top, px(300.));
        assert_eq!(drag.move_to(px(0.)), 0.);
    }

    #[test]
    fn shows_while_used_then_fades() {
        let now = Instant::now();
        let mut v = Visibility::default();
        assert_eq!(v.opacity(now), 0.);
        v.linger(now);
        assert_eq!(v.opacity(now + LINGER), 1.);
        assert!(v.opacity(now + LINGER + FADE / 2) < 1.);
        assert_eq!(v.opacity(now + LINGER + FADE), 0.);
        // Hovering keeps it; leaving starts the linger again.
        assert!(v.hover(true, now));
        assert!(!v.hover(true, now));
        assert_eq!(v.opacity(now + LINGER * 5), 1.);
        assert!(v.hover(false, now + LINGER * 5));
        assert_eq!(v.opacity(now + LINGER * 6), 1.);
        assert_eq!(v.opacity(now + LINGER * 6 + FADE), 0.);
    }
}
