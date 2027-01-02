//! The rows on their way to new places, after the user moved a mail out of the
//! list or back into it. The list itself changes at once: this is only where
//! its rows are drawn until they are at rest.

use std::{collections::HashMap, time::Instant};

use gpui_kit::SharedString;
use tidemail_db::types::ThreadRow;

use crate::motion::{self, Place};

/// What stands in the list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Heading(SharedString),
    /// A thread.
    Row(i64),
}

/// A copy of what left the list, on its way out.
pub struct Gone {
    pub key: Key,
    /// Of a row, and if it was selected.
    pub row: Option<(ThreadRow, bool)>,
    /// Where it stood, in px from the top of the list on screen.
    pub top: f32,
    from: Place,
    since: Instant,
}

#[derive(Default)]
pub struct Glide {
    /// Where each row was drawn when the last motion started, if it was not
    /// yet at its new place.
    from: HashMap<Key, Place>,
    /// The start of that motion; it can be a moment ahead.
    start: Option<Instant>,
    pub gone: Vec<Gone>,
}

impl Glide {
    /// Something is not at rest. Forgets what is.
    pub fn moving(&mut self, now: Instant) -> bool {
        if self.start.is_some_and(|s| now.saturating_duration_since(s) >= motion::ROW_BACK) {
            self.from.clear();
            self.start = None;
        }
        self.gone.retain(|g| g.place(now).is_some());
        self.start.is_some() || !self.gone.is_empty()
    }

    /// Some rows in the list are not at their place.
    pub fn shifts(&self) -> bool {
        self.start.is_some()
    }

    /// Where `key` is drawn, beside its place in the list.
    pub fn place(&self, key: &Key, now: Instant) -> Place {
        match (self.from.get(key), self.start) {
            (Some(from), Some(start)) => {
                motion::row_settles(*from, now.saturating_duration_since(start))
            }
            _ => Place::REST,
        }
    }

    /// The user moved the threads `own`: what stood at `before` stands at
    /// `after` now, in px from the top of the list on screen. Everything starts
    /// from where it is drawn. `copy` gives what to keep of a row that left.
    pub fn change(
        &mut self,
        before: Vec<(Key, f32)>,
        after: &[(Key, f32)],
        own: &[i64],
        copy: impl Fn(i64) -> Option<(ThreadRow, bool)>,
        now: Instant,
    ) {
        self.moving(now);
        let mut drawn: HashMap<Key, (f32, Place)> = before
            .into_iter()
            .map(|(key, top)| {
                let place = self.place(&key, now);
                (key, (top, place))
            })
            .collect();
        // Of other rows that come or go, sync is the cause.
        let ours = |key: &Key| match key {
            Key::Heading(_) => true,
            Key::Row(id) => own.contains(id),
        };
        let mut from = HashMap::new();
        for (key, top) in after {
            let (old, place) = match drawn.remove(key) {
                Some(drawn) => drawn,
                None if !ours(key) => continue,
                // It can come back while it still leaves.
                None => match self.gone.iter().position(|g| g.key == *key) {
                    Some(ix) => {
                        let gone = self.gone.remove(ix);
                        (gone.top, gone.place(now).unwrap_or(Place::NEW))
                    }
                    None => (*top, Place::NEW),
                },
            };
            let place = Place { y: place.y + old - top, ..place };
            if place != Place::REST {
                from.insert(key.clone(), place);
            }
        }
        let left = drawn.into_iter().filter(|(key, _)| ours(key));
        let gone = self.gone.len();
        self.gone.extend(left.map(|(key, (top, from))| {
            let row = match key {
                Key::Row(id) => copy(id),
                Key::Heading(_) => None,
            };
            Gone { key, row, top, from, since: now }
        }));
        // A gap shows for a moment, but rows on their way do not stop for it.
        let waits = self.gone.len() > gone && self.start.is_none();
        let start = if waits { now + motion::GAP } else { now };
        self.start = (!from.is_empty()).then_some(start);
        self.from = from;
    }
}

impl Gone {
    /// `None`: it is out.
    pub fn place(&self, now: Instant) -> Option<Place> {
        motion::row_leaves(self.from, now.saturating_duration_since(self.since))
    }
}
