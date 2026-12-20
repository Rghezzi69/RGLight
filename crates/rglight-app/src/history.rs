//! Undo and redo for everything saved in a project: the room, furniture,
//! task areas, luminaire groups and the luminaire library.
//!
//! The history keeps whole snapshots rather than a list of edit commands, so
//! every way of changing the project (panel fields, dragging on the plan,
//! clicking to place, importing) is covered without each one having to record
//! itself. Luminaire data is shared between snapshots, so a step costs only a
//! copy of the room and the groups.
//!
//! A change becomes one step when it settles: a drag counts once, when the
//! mouse button is released, and typing in a field counts once, when the
//! field loses focus.

use crate::app::{LibraryEntry, Room};
use crate::groups::LuminaireGroup;
use std::sync::Arc;

/// Steps kept; the oldest are dropped first.
const LIMIT: usize = 200;

#[derive(Clone)]
pub struct Snapshot {
    pub room: Room,
    pub groups: Vec<LuminaireGroup>,
    pub library: Vec<Arc<LibraryEntry>>,
}

impl Snapshot {
    pub fn of(room: &Room, groups: &[LuminaireGroup], library: &[Arc<LibraryEntry>]) -> Self {
        Self { room: room.clone(), groups: groups.to_vec(), library: library.to_vec() }
    }

    fn matches(&self, room: &Room, groups: &[LuminaireGroup], library: &[Arc<LibraryEntry>]) -> bool {
        self.library.len() == library.len()
            && self.library.iter().zip(library).all(|(a, b)| Arc::ptr_eq(a, b))
            && self.groups == groups
            && self.room == *room
    }
}

struct Step {
    snapshot: Snapshot,
    /// What changed to reach the next state, for "Undo …" / "Redo …".
    label: String,
    id: u64,
}

#[derive(Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The settled state the stacks are relative to; None until the first frame.
    current: Option<(Snapshot, u64)>,
    next_id: u64,
    /// Id of the state last saved to or opened from disk.
    saved_id: Option<u64>,
}

impl History {
    /// Forget all steps and start from this state (new or opened project).
    pub fn reset(&mut self, now: Snapshot, saved: bool) {
        self.undo.clear();
        self.redo.clear();
        let id = self.fresh_id();
        self.current = Some((now, id));
        self.saved_id = saved.then_some(id);
    }

    /// Record the live state as a new step if it differs from the settled one.
    /// Call once per frame, with `busy` true while an edit is still going on
    /// (mouse button held or a text field focused).
    pub fn track(&mut self, room: &Room, groups: &[LuminaireGroup], library: &[Arc<LibraryEntry>], busy: bool) {
        match &self.current {
            None => {
                let id = self.fresh_id();
                self.current = Some((Snapshot::of(room, groups, library), id));
            }
            Some((s, _)) if s.matches(room, groups, library) => {}
            Some(_) if busy => {}
            Some(_) => self.commit(Snapshot::of(room, groups, library)),
        }
    }

    fn commit(&mut self, now: Snapshot) {
        let id = self.fresh_id();
        let (prev, prev_id) = self.current.replace((now, id)).expect("history has a current state");
        let label = describe(&prev, &self.current.as_ref().unwrap().0);
        self.undo.push(Step { snapshot: prev, label, id: prev_id });
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Go back one step. `live` is the state on screen, which may hold an
    /// edit not yet settled; that edit is what gets undone.
    pub fn undo(&mut self, live: Snapshot) -> Option<Snapshot> {
        self.settle(live);
        let step = self.undo.pop()?;
        let (now, now_id) = self.current.replace((step.snapshot.clone(), step.id))?;
        self.redo.push(Step { snapshot: now, label: step.label, id: now_id });
        Some(step.snapshot)
    }

    pub fn redo(&mut self, live: Snapshot) -> Option<Snapshot> {
        if self.current.as_ref().is_some_and(|(s, _)| !s.matches(&live.room, &live.groups, &live.library)) {
            // A fresh edit replaces whatever could have been redone.
            self.commit(live);
            return None;
        }
        let step = self.redo.pop()?;
        let (now, now_id) = self.current.replace((step.snapshot.clone(), step.id))?;
        self.undo.push(Step { snapshot: now, label: step.label, id: now_id });
        Some(step.snapshot)
    }

    fn settle(&mut self, live: Snapshot) {
        if self.current.as_ref().is_some_and(|(s, _)| !s.matches(&live.room, &live.groups, &live.library)) {
            self.commit(live);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    /// The state on screen has just been written to disk.
    pub fn mark_saved(&mut self, live: Snapshot) {
        self.settle(live);
        self.saved_id = self.current.as_ref().map(|(_, id)| *id);
    }

    /// True when the state on screen differs from the last one saved or opened.
    pub fn is_modified(&self, room: &Room, groups: &[LuminaireGroup], library: &[Arc<LibraryEntry>]) -> bool {
        match &self.current {
            Some((s, id)) => Some(*id) != self.saved_id || !s.matches(room, groups, library),
            None => false,
        }
    }

    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

/// A short name for the change from `a` to `b`.
fn describe(a: &Snapshot, b: &Snapshot) -> String {
    fn count_change(what: &str, n0: usize, n1: usize) -> Option<String> {
        match n1.cmp(&n0) {
            std::cmp::Ordering::Greater => Some(format!("add {what}")),
            std::cmp::Ordering::Less => Some(format!("remove {what}")),
            std::cmp::Ordering::Equal => None,
        }
    }
    let lib_same = a.library.len() == b.library.len() && a.library.iter().zip(&b.library).all(|(x, y)| Arc::ptr_eq(x, y));
    if !lib_same {
        return match b.library.len().cmp(&a.library.len()) {
            std::cmp::Ordering::Greater => "import luminaire".into(),
            std::cmp::Ordering::Less => "remove luminaire".into(),
            std::cmp::Ordering::Equal => "change luminaires".into(),
        };
    }
    if a.groups != b.groups {
        let points = |s: &Snapshot| s.groups.iter().map(|g| g.points.len()).sum::<usize>();
        return count_change("luminaire group", a.groups.len(), b.groups.len())
            .or_else(|| count_change("luminaire", points(a), points(b)))
            .unwrap_or_else(|| {
                let xy = |g: &crate::groups::LuminaireGroup| g.points.iter().map(|p| [p[0], p[1]]).collect::<Vec<_>>();
                let moved = a.groups.iter().zip(&b.groups).any(|(x, y)| xy(x) != xy(y));
                let turned = a.groups.iter().zip(&b.groups).any(|(x, y)| x.points != y.points);
                if moved {
                    "move luminaire".into()
                } else if turned {
                    "turn luminaire".into()
                } else {
                    "edit luminaire group".into()
                }
            });
    }
    let (ra, rb) = (&a.room, &b.room);
    if ra.furniture != rb.furniture {
        return count_change("furniture", ra.furniture.len(), rb.furniture.len()).unwrap_or_else(|| {
            let moved = ra.furniture.iter().zip(&rb.furniture).any(|(x, y)| (x.x, x.y) != (y.x, y.y));
            if moved { "move furniture".into() } else { "edit furniture".into() }
        });
    }
    if ra.areas != rb.areas {
        return count_change("task area", ra.areas.len(), rb.areas.len()).unwrap_or_else(|| {
            let moved = ra.areas.iter().zip(&rb.areas).any(|(x, y)| (x.x, x.y) != (y.x, y.y));
            if moved { "move task area".into() } else { "edit task area".into() }
        });
    }
    if (ra.task.as_str(), ra.ra, ra.standing) != (rb.task.as_str(), rb.ra, rb.standing)
        || ra.custom_requirement != rb.custom_requirement
    {
        return "change requirements".into();
    }
    "edit room".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(room: &Room) -> Snapshot {
        Snapshot::of(room, &[], &[])
    }

    #[test]
    fn edits_undo_and_redo_in_order() {
        let mut h = History::default();
        let mut room = Room::default();
        h.track(&room, &[], &[], false);
        assert!(!h.can_undo());
        room.length = 10.0;
        h.track(&room, &[], &[], false);
        room.width = 7.0;
        h.track(&room, &[], &[], false);
        assert_eq!(h.undo_label(), Some("edit room"));

        let back = h.undo(snap(&room)).unwrap();
        assert_eq!((back.room.length, back.room.width), (10.0, Room::default().width));
        let back = h.undo(snap(&back.room)).unwrap();
        assert_eq!(back.room.length, Room::default().length);
        assert!(h.undo(snap(&back.room)).is_none());

        let fwd = h.redo(snap(&back.room)).unwrap();
        assert_eq!(fwd.room.length, 10.0);
        let fwd = h.redo(snap(&fwd.room)).unwrap();
        assert_eq!(fwd.room.width, 7.0);
        assert!(!h.can_redo());
    }

    #[test]
    fn an_edit_in_progress_is_one_step() {
        let mut h = History::default();
        let mut room = Room::default();
        h.track(&room, &[], &[], false);
        for i in 1..=20 {
            room.length = 8.0 + i as f64 * 0.1;
            h.track(&room, &[], &[], true); // dragging
        }
        h.track(&room, &[], &[], false); // released
        let back = h.undo(snap(&room)).unwrap();
        assert_eq!(back.room.length, 8.0);
        assert!(!h.can_undo());
    }

    #[test]
    fn undo_while_busy_undoes_the_unsettled_edit() {
        let mut h = History::default();
        let mut room = Room::default();
        h.track(&room, &[], &[], false);
        room.height = 4.0;
        h.track(&room, &[], &[], true);
        let back = h.undo(snap(&room)).unwrap();
        assert_eq!(back.room.height, Room::default().height);
        let fwd = h.redo(snap(&back.room)).unwrap();
        assert_eq!(fwd.room.height, 4.0);
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut h = History::default();
        let mut room = Room::default();
        h.track(&room, &[], &[], false);
        room.length = 9.0;
        h.track(&room, &[], &[], false);
        room = h.undo(snap(&room)).unwrap().room;
        assert!(h.can_redo());
        room.width = 5.0;
        h.track(&room, &[], &[], false);
        assert!(!h.can_redo());
    }

    #[test]
    fn modified_follows_save_and_undo() {
        let mut h = History::default();
        let mut room = Room::default();
        h.reset(snap(&room), true);
        assert!(!h.is_modified(&room, &[], &[]));
        room.length = 9.0;
        assert!(h.is_modified(&room, &[], &[]));
        h.mark_saved(snap(&room));
        assert!(!h.is_modified(&room, &[], &[]));
        room = h.undo(snap(&room)).unwrap().room;
        assert!(h.is_modified(&room, &[], &[]));
        room = h.redo(snap(&room)).unwrap().room;
        assert!(!h.is_modified(&room, &[], &[]));
    }

    #[test]
    fn labels_name_the_change() {
        let mut h = History::default();
        let mut room = Room::default();
        h.track(&room, &[], &[], false);
        room.furniture.push(crate::room::FurnitureItem::default());
        h.track(&room, &[], &[], false);
        assert_eq!(h.undo_label(), Some("add furniture"));
        room.furniture[0].x += 1.0;
        h.track(&room, &[], &[], false);
        assert_eq!(h.undo_label(), Some("move furniture"));
        let groups = vec![LuminaireGroup::default()];
        h.track(&room, &groups, &[], false);
        assert_eq!(h.undo_label(), Some("add luminaire group"));
    }
}
