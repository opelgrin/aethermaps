//! Undo and redo of political maps, apart from those of the terrain.

use std::collections::VecDeque;

use crate::realms::{RealmIdCounters, SavedRealms, SavedRegionRealms};

/// Most steps back that a history remembers.
pub(super) const MAX_UNDO_STEPS: usize = 64;

/// A map that counts its revisions and never uses a permanent ID twice.
pub(super) trait Versioned {
    /// Next unused ID of everything on the map.
    type NextIds: Copy + Default;

    fn revision(&self) -> u64;
    fn next_ids(&self) -> Self::NextIds;
    fn stamp(&mut self, revision: u64, next_ids: Self::NextIds);
    fn max_ids(a: Self::NextIds, b: Self::NextIds) -> Self::NextIds;
}

impl Versioned for SavedRealms {
    type NextIds = RealmIdCounters;

    fn revision(&self) -> u64 {
        self.revision
    }

    fn next_ids(&self) -> RealmIdCounters {
        self.next_ids
    }

    fn stamp(&mut self, revision: u64, next_ids: RealmIdCounters) {
        self.revision = revision;
        self.next_ids = next_ids;
    }

    fn max_ids(a: RealmIdCounters, b: RealmIdCounters) -> RealmIdCounters {
        a.max(b)
    }
}

impl Versioned for SavedRegionRealms {
    type NextIds = u32;

    fn revision(&self) -> u64 {
        self.revision
    }

    fn next_ids(&self) -> u32 {
        self.next_id
    }

    fn stamp(&mut self, revision: u64, next_id: u32) {
        self.revision = revision;
        self.next_id = next_id;
    }

    fn max_ids(a: u32, b: u32) -> u32 {
        a.max(b)
    }
}

/// Earlier and undone maps, where `None` stands for having none. Like the history of the terrain,
/// it is not saved.
#[derive(Debug)]
pub(super) struct SnapshotHistory<T: Versioned> {
    undo: VecDeque<Option<T>>,
    redo: Vec<Option<T>>,
    /// Highest revision that was ever on show.
    revision: u64,
    /// IDs that were never used, also not by a map that was undone since.
    next_ids: T::NextIds,
}

impl<T: Versioned> Default for SnapshotHistory<T> {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            revision: 0,
            next_ids: T::NextIds::default(),
        }
    }
}

impl<T: Versioned> SnapshotHistory<T> {
    /// An empty history for a world that was opened with a map.
    pub(super) fn of_loaded(map: Option<&T>) -> Self {
        Self {
            revision: map.map_or(0, T::revision),
            next_ids: map.map_or_else(T::NextIds::default, T::next_ids),
            ..Self::default()
        }
    }

    pub(super) const fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    pub(super) const fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub(super) const fn next_ids(&self) -> T::NextIds {
        self.next_ids
    }

    /// Puts `next` in the place of `current`, which undo goes back to.
    pub(super) fn replace(&mut self, current: &mut Option<T>, next: Option<T>) {
        self.redo.clear();
        let earlier = self.show(current, next);
        self.undo.push_back(earlier);
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
    }

    /// Goes one step back; `false` if there is none.
    pub(super) fn undo(&mut self, current: &mut Option<T>) -> bool {
        let Some(earlier) = self.undo.pop_back() else {
            return false;
        };
        let undone = self.show(current, earlier);
        self.redo.push(undone);
        true
    }

    /// Takes back one [`Self::undo`]; `false` if there is none.
    pub(super) fn redo(&mut self, current: &mut Option<T>) -> bool {
        let Some(later) = self.redo.pop() else {
            return false;
        };
        let earlier = self.show(current, later);
        self.undo.push_back(earlier);
        true
    }

    /// Puts `next` on show and returns what was there before.
    ///
    /// `next` gets a revision that was never on show, so that views refresh, and is kept from using
    /// the ID of something that is gone. What was there before may have come without this history,
    /// as with a new or updated region.
    fn show(&mut self, current: &mut Option<T>, next: Option<T>) -> Option<T> {
        let shown = current.as_ref().map_or(0, T::revision);
        self.revision = self.revision.max(shown) + 1;
        let previous = std::mem::replace(current, next);
        if let Some(map) = current {
            self.next_ids = T::max_ids(self.next_ids, map.next_ids());
            map.stamp(self.revision, self.next_ids);
        }
        previous
    }
}
