//! Runs of join, part, quit and nick change lines, and the summary line a
//! collapsed run shows
//! (`docs/client/features/message-display.md#join-part-and-quit-messages`).

use std::collections::HashMap;

use crate::TextEvent;

/// Names listed per group before "and N more".
const MAX_NAMES: usize = 6;

/// Whether a line for this event can be part of a run: other users joining,
/// leaving, quitting or changing their nick. (Our own join and nick change
/// are separate events and end a run, like kicks and everything else.)
pub fn in_run(event: &TextEvent) -> bool {
    matches!(
        event,
        TextEvent::Join { .. }
            | TextEvent::Part { .. }
            | TextEvent::Quit { .. }
            | TextEvent::NickChange { .. }
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Left {
    Part,
    Quit,
}

/// One person through the run, followed across nick changes.
struct Person {
    /// The nick they had when the run first saw them.
    first: String,
    /// The nick they have now (or had when they left).
    nick: String,
    /// In the channel before the run.
    before: bool,
    /// In the channel after it.
    now: bool,
    /// How they last left, if they did.
    left: Option<Left>,
}

/// The summary of a run: who joined, left, quit, did both, or changed their
/// nick, e.g. `alice, bob joined · carol left · eve → eve2`. Events that
/// aren't [`in_run`] are skipped. `fold` maps a nick to the key it is
/// compared by (the connection's casemapping).
pub fn summarize<'a>(
    events: impl IntoIterator<Item = &'a TextEvent>,
    fold: impl Fn(&str) -> String,
) -> String {
    let mut run = People {
        people: Vec::new(),
        by_nick: HashMap::new(),
        fold,
    };
    for event in events {
        match event {
            TextEvent::Join { nick, .. } => {
                run.person(nick, false).now = true;
            }
            TextEvent::Part { nick, .. } => run.leave(nick, Left::Part),
            TextEvent::Quit { nick, .. } => run.leave(nick, Left::Quit),
            TextEvent::NickChange { old, new } => run.rename(old, new),
            _ => {}
        }
    }
    groups(&run.people)
}

/// The people a run has seen, found by their current nick.
struct People<F> {
    people: Vec<Person>,
    /// Folded current nick → index in `people`.
    by_nick: HashMap<String, usize>,
    fold: F,
}

impl<F: Fn(&str) -> String> People<F> {
    /// The person with `nick`; added if the run hasn't seen them, `before`
    /// telling whether they were in the channel already.
    fn person(&mut self, nick: &str, before: bool) -> &mut Person {
        let people = &mut self.people;
        let i = *self.by_nick.entry((self.fold)(nick)).or_insert_with(|| {
            people.push(Person {
                first: nick.to_string(),
                nick: nick.to_string(),
                before,
                now: before,
                left: None,
            });
            people.len() - 1
        });
        &mut self.people[i]
    }

    fn leave(&mut self, nick: &str, how: Left) {
        let p = self.person(nick, true);
        p.now = false;
        p.left = Some(how);
    }

    fn rename(&mut self, old: &str, new: &str) {
        new.clone_into(&mut self.person(old, true).nick);
        if let Some(i) = self.by_nick.remove(&(self.fold)(old)) {
            self.by_nick.insert((self.fold)(new), i);
        }
    }
}

/// The groups, in their order, joined with ` · `.
fn groups(people: &[Person]) -> String {
    let mut joined = Vec::new();
    let mut parted = Vec::new();
    let mut quit = Vec::new();
    let mut came_and_went = Vec::new();
    let mut rejoined = Vec::new();
    let mut renamed = Vec::new();
    for p in people {
        match (p.before, p.now) {
            (false, true) => joined.push(p.nick.clone()),
            (true, false) if p.left == Some(Left::Quit) => quit.push(p.nick.clone()),
            (true, false) => parted.push(p.nick.clone()),
            (false, false) => came_and_went.push(p.nick.clone()),
            (true, true) if p.left.is_some() => rejoined.push(p.nick.clone()),
            (true, true) if p.first != p.nick => renamed.push(format!("{} → {}", p.first, p.nick)),
            // Changed their nick and back: nothing to tell.
            (true, true) => {}
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (names, verb) in [
        (joined, " joined"),
        (parted, " left"),
        (quit, " quit"),
        (came_and_went, " joined and left"),
        (rejoined, " rejoined"),
        (renamed, ""),
    ] {
        if !names.is_empty() {
            out.push(format!("{}{verb}", list(&names)));
        }
    }
    out.join(" · ")
}

/// `a, b, c`, or the first [`MAX_NAMES`] and "and N more".
fn list(names: &[String]) -> String {
    if names.len() <= MAX_NAMES {
        return names.join(", ");
    }
    format!(
        "{} and {} more",
        names[..MAX_NAMES].join(", "),
        names.len() - MAX_NAMES
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(nick: &str) -> TextEvent {
        TextEvent::Join {
            nick: nick.into(),
            channel: "#c".into(),
            host: "h".into(),
        }
    }

    fn part(nick: &str) -> TextEvent {
        TextEvent::Part {
            nick: nick.into(),
            host: "h".into(),
            channel: "#c".into(),
            reason: None,
        }
    }

    fn quit(nick: &str) -> TextEvent {
        TextEvent::Quit {
            nick: nick.into(),
            reason: "bye".into(),
            host: "h".into(),
        }
    }

    fn nick(old: &str, new: &str) -> TextEvent {
        TextEvent::NickChange {
            old: old.into(),
            new: new.into(),
        }
    }

    fn summary(events: &[TextEvent]) -> String {
        summarize(events, |n| n.to_ascii_lowercase())
    }

    #[test]
    fn groups_in_order() {
        let events = [
            quit("dave"),
            join("alice"),
            nick("eve", "eve2"),
            part("carol"),
            join("bob"),
        ];
        assert_eq!(
            summary(&events),
            "alice, bob joined · carol left · dave quit · eve → eve2"
        );
    }

    #[test]
    fn both_ways_within_a_run() {
        let events = [
            join("alice"),
            quit("bob"),
            part("Alice"),
            join("BOB"),
            join("carol"),
            quit("carol"),
        ];
        assert_eq!(
            summary(&events),
            "alice, carol joined and left · bob rejoined"
        );
    }

    #[test]
    fn people_are_followed_through_nick_changes() {
        let events = [
            join("alice"),
            nick("alice", "alice_away"),
            nick("bob", "bob2"),
            nick("BOB2", "bob3"),
            nick("carol", "carol2"),
            nick("carol2", "carol"),
            nick("dave", "dave2"),
            part("dave2"),
        ];
        assert_eq!(
            summary(&events),
            "alice_away joined · dave2 left · bob → bob3"
        );
    }

    #[test]
    fn long_groups_are_cut() {
        let events: Vec<TextEvent> = (1..=9).map(|i| join(&format!("n{i}"))).collect();
        assert_eq!(summary(&events), "n1, n2, n3, n4, n5, n6 and 3 more joined");
    }

    #[test]
    fn what_belongs_in_a_run() {
        assert!(in_run(&join("a")));
        assert!(in_run(&nick("a", "b")));
        assert!(!in_run(&TextEvent::YourNickChange {
            old: "a".into(),
            new: "b".into()
        }));
        assert!(!in_run(&TextEvent::Kick {
            kicker: "a".into(),
            target: "b".into(),
            channel: "#c".into(),
            reason: String::new(),
        }));
        let message = TextEvent::ChannelMessage {
            nick: "a".into(),
            text: "hi".into(),
        };
        assert!(!in_run(&message));
        assert_eq!(summary(&[message, join("a"), join("b")]), "a, b joined");
    }
}
