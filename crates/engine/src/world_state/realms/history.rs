//! Undo and redo of the political map, apart from those of the terrain.

use std::collections::VecDeque;

use crate::realms::{RealmIdCounters, SavedRealms};

/// Most steps back that a world remembers.
pub(super) const MAX_REALMS_UNDO_STEPS: usize = 64;

/// Earlier and undone political maps, where `None` stands for a world without one. Like the
/// history of the terrain, it is not saved.
#[derive(Debug, Default)]
pub(in crate::world_state) struct RealmsHistory {
    undo: VecDeque<Option<SavedRealms>>,
    redo: Vec<Option<SavedRealms>>,
    /// Counts all maps that this world has shown.
    revision: u64,
    /// IDs that were never used, also not by a map that was undone since.
    next_ids: RealmIdCounters,
}

impl RealmsHistory {
    /// An empty history for a world that was opened with a map.
    pub(in crate::world_state) fn of_loaded(map: Option<&SavedRealms>) -> Self {
        Self {
            revision: map.map_or(0, |map| map.revision),
            next_ids: map.map_or_else(RealmIdCounters::default, |map| map.next_ids),
            ..Self::default()
        }
    }

    pub(in crate::world_state) const fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    pub(in crate::world_state) const fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub(super) const fn next_ids(&self) -> RealmIdCounters {
        self.next_ids
    }

    /// Puts `next` in the place of `current`, which undo goes back to.
    pub(super) fn replace(&mut self, current: &mut Option<SavedRealms>, next: Option<SavedRealms>) {
        self.redo.clear();
        self.undo.push_back(std::mem::replace(current, next));
        if self.undo.len() > MAX_REALMS_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.stamp(current);
    }

    /// Goes one step back; `false` if there is none.
    pub(super) fn undo(&mut self, current: &mut Option<SavedRealms>) -> bool {
        let Some(earlier) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push(std::mem::replace(current, earlier));
        self.stamp(current);
        true
    }

    /// Takes back one [`Self::undo`]; `false` if there is none.
    pub(super) fn redo(&mut self, current: &mut Option<SavedRealms>) -> bool {
        let Some(later) = self.redo.pop() else {
            return false;
        };
        self.undo.push_back(std::mem::replace(current, later));
        self.stamp(current);
        true
    }

    /// Numbers the map on show, and keeps it from using the ID of something that is gone.
    fn stamp(&mut self, current: &mut Option<SavedRealms>) {
        self.revision += 1;
        if let Some(map) = current {
            map.revision = self.revision;
            self.next_ids = self.next_ids.max(map.next_ids);
            map.next_ids = self.next_ids;
        }
    }
}
