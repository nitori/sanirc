//! Telling others we are typing (`+typing`,
//! `docs/client/features/input.md#typing-indicators`): `active` while the
//! user types (at most every few seconds), `paused` after a while without
//! typing, `done` when the line is sent, cleared or left for another buffer.
//! GPUI-free; the workspace feeds it edits and ticks and sends what it says.

use std::time::{Duration, Instant};

use sanirc_client::Typing;

/// `active` is repeated at most this often while typing goes on.
pub const ACTIVE_EVERY: Duration = Duration::from_secs(3);
/// Without an edit this long, `paused`.
pub const PAUSE_AFTER: Duration = Duration::from_secs(5);

/// Where typing happens: a network (its id) and a target there.
pub type Place = (u64, Vec<u8>);

#[derive(Debug, Default)]
pub struct TypingSender {
    /// Where we last said something, and what.
    place: Option<Place>,
    state: Option<Typing>,
    last_active: Option<Instant>,
    last_edit: Option<Instant>,
}

impl TypingSender {
    /// The input changed. `place`: where it would be sent (`None`: not a
    /// channel or query, or a command); `typing`: there is text.
    pub fn edit(
        &mut self,
        place: Option<Place>,
        typing: bool,
        now: Instant,
    ) -> Vec<(Place, Typing)> {
        let mut out = self.leave_unless(place.as_ref());
        let Some(place) = place else {
            return out;
        };
        if !typing {
            out.extend(self.finish());
            return out;
        }
        self.last_edit = Some(now);
        let due = self.state != Some(Typing::Active)
            || self
                .last_active
                .is_none_or(|t| now.duration_since(t) >= ACTIVE_EVERY);
        if due {
            self.place = Some(place.clone());
            self.state = Some(Typing::Active);
            self.last_active = Some(now);
            out.push((place, Typing::Active));
        }
        out
    }

    /// The line was sent (or the buffer changed): `done`, if anything was said.
    pub fn finish(&mut self) -> Vec<(Place, Typing)> {
        let said = self.state.filter(|s| *s != Typing::Done);
        let place = self.place.take();
        self.state = None;
        self.last_active = None;
        self.last_edit = None;
        match (said, place) {
            (Some(_), Some(place)) => vec![(place, Typing::Done)],
            _ => Vec::new(),
        }
    }

    /// When [`tick`](Self::tick) has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        match self.state {
            Some(Typing::Active) => self.last_edit.map(|t| t + PAUSE_AFTER),
            _ => None,
        }
    }

    /// Time passed: `paused` if typing stopped a while ago.
    pub fn tick(&mut self, now: Instant) -> Vec<(Place, Typing)> {
        if self.deadline().is_some_and(|due| now >= due)
            && let Some(place) = self.place.clone()
        {
            self.state = Some(Typing::Paused);
            return vec![(place, Typing::Paused)];
        }
        Vec::new()
    }

    /// Typing moved elsewhere (or stopped being a message): `done` where it was.
    fn leave_unless(&mut self, place: Option<&Place>) -> Vec<(Place, Typing)> {
        if self.place.is_some() && self.place.as_ref() != place {
            self.finish()
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here() -> Place {
        (1, b"#c".to_vec())
    }

    #[test]
    fn active_paused_done() {
        let t0 = Instant::now();
        let mut s = TypingSender::default();
        assert_eq!(s.edit(Some(here()), true, t0), [(here(), Typing::Active)]);
        // Not again right away.
        assert!(
            s.edit(Some(here()), true, t0 + Duration::from_secs(1))
                .is_empty()
        );
        assert_eq!(
            s.edit(Some(here()), true, t0 + ACTIVE_EVERY),
            [(here(), Typing::Active)]
        );
        let last = t0 + ACTIVE_EVERY;
        assert_eq!(s.deadline(), Some(last + PAUSE_AFTER));
        assert!(s.tick(last + Duration::from_secs(4)).is_empty());
        assert_eq!(s.tick(last + PAUSE_AFTER), [(here(), Typing::Paused)]);
        assert_eq!(s.deadline(), None);
        // Typing again after a pause: active at once.
        let t1 = last + Duration::from_secs(20);
        assert_eq!(s.edit(Some(here()), true, t1), [(here(), Typing::Active)]);
        assert_eq!(s.finish(), [(here(), Typing::Done)]);
        assert!(s.finish().is_empty());
    }

    #[test]
    fn clearing_or_moving_ends_it() {
        let t0 = Instant::now();
        let mut s = TypingSender::default();
        s.edit(Some(here()), true, t0);
        // Emptied: done.
        assert_eq!(s.edit(Some(here()), false, t0), [(here(), Typing::Done)]);
        s.edit(Some(here()), true, t0);
        // Now a command (or another buffer): done here.
        assert_eq!(s.edit(None, true, t0), [(here(), Typing::Done)]);
        let other: Place = (1, b"bob".to_vec());
        s.edit(Some(here()), true, t0);
        assert_eq!(
            s.edit(Some(other.clone()), true, t0),
            [(here(), Typing::Done), (other, Typing::Active)]
        );
        // Nothing said: nothing to end.
        let mut quiet = TypingSender::default();
        assert!(quiet.edit(Some(here()), false, t0).is_empty());
    }
}
