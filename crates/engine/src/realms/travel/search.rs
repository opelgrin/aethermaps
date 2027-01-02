//! Shortest times over many steps.

use std::collections::HashMap;

use super::{Direction, NO_EXTRA_HARBOURS, Travel, TravelMode};
use crate::d8::FloodQueue;
use crate::math::cell_u32;

/// Node or label that is not set.
pub(in crate::realms) const NOBODY: u32 = u32::MAX;

/// Shortest times from a set of starts, with buffers that are reused between searches.
///
/// Times are stored so that zeroed memory means "not reached": the system hands out such memory
/// without touching it, which keeps many small searches on a large grid cheap.
pub(in crate::realms) struct Search {
    time_bits: Vec<u32>,
    parent: Vec<u32>,
    reached: Vec<u32>,
    queue: FloodQueue,
}

const UNREACHED_BITS: u32 = f32::INFINITY.to_bits();

impl Search {
    pub(in crate::realms) fn new(travel: &Travel<'_>) -> Self {
        Self {
            time_bits: vec![0; travel.node_count()],
            parent: vec![0; travel.node_count()],
            reached: Vec::new(),
            queue: FloodQueue::default(),
        }
    }

    /// Days to `node`, infinite if it was not reached.
    #[inline]
    pub(in crate::realms) fn days(&self, node: usize) -> f32 {
        f32::from_bits(self.time_bits[node] ^ UNREACHED_BITS)
    }

    /// Node before `node` on the way from the start; starts lead to themselves.
    #[inline]
    pub(in crate::realms) fn parent(&self, node: usize) -> usize {
        self.parent[node] as usize
    }

    /// Nodes in the order they were reached, nearest first.
    pub(in crate::realms) fn reached(&self) -> &[u32] {
        &self.reached
    }

    /// Whether a way ends at `node`: boats that reach a port do not sail on through the land.
    pub(in crate::realms) fn ends_leg(
        &self,
        travel: &Travel<'_>,
        mode: TravelMode,
        node: usize,
    ) -> bool {
        mode == TravelMode::WaterOnly && self.parent(node) != node && !travel.is_afloat(node)
    }

    /// Finds the shortest path from `start` to `goal` within `max_days` using `mode`.
    pub(in crate::realms) fn run_to_with_mode(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        goal: usize,
        direction: Direction,
        mode: TravelMode,
        max_days: f32,
    ) -> bool {
        self.run_to_with_mode_and_harbours(
            travel,
            start,
            goal,
            direction,
            mode,
            max_days,
            NO_EXTRA_HARBOURS,
        )
    }

    /// Like [`Self::run_to_with_mode`], additionally treating `extra_harbours` as harbours without
    /// mutating `travel`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors run_to_with_mode plus a 2-slot temporary harbour override"
    )]
    pub(in crate::realms) fn run_to_with_mode_and_harbours(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        goal: usize,
        direction: Direction,
        mode: TravelMode,
        max_days: f32,
        extra_harbours: [usize; 2],
    ) -> bool {
        let trip = Trip {
            direction,
            mode,
            max_days,
            extra_harbours,
        };
        let settle = |node| {
            if node == goal {
                Settled::Goal
            } else {
                Settled::Open
            }
        };
        self.explore::<true, true>(travel, [start], trip, |_, _, days| days, settle)
            .is_some()
    }

    /// Finds the shortest path from `start` to `goal` within `max_days`, stopping as soon as
    /// `goal` is settled. Returns whether `goal` was reached.
    #[cfg(test)]
    pub(in crate::realms) fn run_to(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        goal: usize,
        direction: Direction,
        max_days: f32,
    ) -> bool {
        self.run_to_with_mode(travel, start, goal, direction, TravelMode::Mixed, max_days)
    }

    /// Finds the nearest node to `start` within `max_days` that `is_goal` accepts, and the shortest
    /// path to it. A step counts as `weigh(from, to, days)`, which must not be less than zero and
    /// closes the way if it is infinite.
    pub(in crate::realms) fn run_to_first(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        direction: Direction,
        max_days: f32,
        weigh: impl Fn(usize, usize, f32) -> f32,
        is_goal: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        self.run_to_first_with_harbours(
            travel,
            start,
            direction,
            max_days,
            NO_EXTRA_HARBOURS,
            weigh,
            is_goal,
        )
    }

    /// Like [`Self::run_to_first`], additionally treating `extra_harbours` as harbours without
    /// mutating `travel`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors run_to_first plus a 2-slot temporary harbour override"
    )]
    pub(in crate::realms) fn run_to_first_with_harbours(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        direction: Direction,
        max_days: f32,
        extra_harbours: [usize; 2],
        weigh: impl Fn(usize, usize, f32) -> f32,
        is_goal: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let trip = Trip {
            extra_harbours,
            ..Trip::mixed(direction, max_days)
        };
        let settle = |node| {
            if is_goal(node) {
                Settled::Goal
            } else {
                Settled::Open
            }
        };
        self.explore::<true, true>(travel, [start], trip, weigh, settle)
    }

    /// Finds all nodes within `max_days` of the starts, passing only through those that `enter`.
    pub(in crate::realms) fn run(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.run_all::<true, true>(travel, starts, Trip::mixed(direction, max_days), enter);
    }

    /// Like [`Self::run`], skipping parent-pointer writes for callers that only need `reached()`
    /// and `days()`.
    pub(in crate::realms) fn run_distances(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.run_all::<true, false>(travel, starts, Trip::mixed(direction, max_days), enter);
    }

    /// Like [`Self::run`], restricting steps to `mode`.
    pub(in crate::realms) fn run_with_mode(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        mode: TravelMode,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        let trip = Trip {
            direction,
            mode,
            max_days,
            extra_harbours: NO_EXTRA_HARBOURS,
        };
        self.run_all::<true, true>(travel, starts, trip, enter);
    }

    /// Like [`Self::run`], using terrain relief and river crossings without climate drag.
    pub(in crate::realms) fn run_terrain(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.run_all::<false, false>(travel, starts, Trip::mixed(direction, max_days), enter);
    }

    fn run_all<const WITH_CLIMATE: bool, const TRACK_PARENT: bool>(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        trip: Trip,
        enter: impl Fn(usize) -> bool,
    ) {
        let settle = |node| {
            if enter(node) {
                Settled::Open
            } else {
                Settled::Closed
            }
        };
        self.explore::<WITH_CLIMATE, TRACK_PARENT>(travel, starts, trip, |_, _, days| days, settle);
    }

    /// Reaches nodes from the starts, nearest first, until `settle` finds the goal, and returns it.
    /// A step counts as `weigh(from, to, days)`.
    #[inline]
    fn explore<const WITH_CLIMATE: bool, const TRACK_PARENT: bool>(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        trip: Trip,
        weigh: impl Fn(usize, usize, f32) -> f32,
        settle: impl Fn(usize) -> Settled,
    ) -> Option<usize> {
        self.clear();
        for start in starts {
            self.time_bits[start] = UNREACHED_BITS;
            if TRACK_PARENT {
                self.parent[start] = cell_u32(start);
            }
            self.queue.push(0.0, cell_u32(start));
        }
        while let Some((days, node)) = self.queue.pop() {
            let at = node as usize;
            if days > self.days(at) {
                continue;
            }
            self.reached.push(node);
            match settle(at) {
                Settled::Goal => return Some(at),
                Settled::Closed => continue,
                Settled::Open => {}
            }
            if TRACK_PARENT && self.ends_leg(travel, trip.mode, at) {
                continue;
            }
            let visit = |next: u32, step_days: f32| {
                let to = next as usize;
                let total = days + weigh(at, to, step_days);
                if total <= trip.max_days && total < self.days(to) {
                    self.time_bits[to] = total.to_bits() ^ UNREACHED_BITS;
                    if TRACK_PARENT {
                        self.parent[to] = node;
                    }
                    self.queue.push(total, next);
                }
            };
            travel.for_each_way_mode::<WITH_CLIMATE>(
                at,
                trip.direction,
                trip.mode,
                trip.extra_harbours,
                visit,
            );
        }
        None
    }

    /// Index of the city that each node was reached from, or [`NOBODY`]. The search must have
    /// started in `city_cells` or some of them.
    pub(in crate::realms) fn nearest_city(&self, city_cells: &[usize]) -> Vec<u32> {
        let index_of: HashMap<usize, u32> = city_cells.iter().copied().zip(0..).collect();
        let mut city_of = vec![NOBODY; self.time_bits.len()];
        for &node in &self.reached {
            let n = node as usize;
            let parent = self.parent(n);
            city_of[n] = if parent == n {
                index_of.get(&n).copied().unwrap_or(NOBODY)
            } else {
                city_of[parent]
            };
        }
        city_of
    }

    fn clear(&mut self) {
        // Every node with a time was reached, or is still queued if the search stopped at a goal.
        for node in self.reached.drain(..).chain(self.queue.drain_indices()) {
            self.time_bits[node as usize] = 0;
        }
    }
}

/// Which steps a search may take, and how far it goes.
#[derive(Clone, Copy)]
struct Trip {
    direction: Direction,
    mode: TravelMode,
    max_days: f32,
    extra_harbours: [usize; 2],
}

impl Trip {
    const fn mixed(direction: Direction, max_days: f32) -> Self {
        Self {
            direction,
            mode: TravelMode::Mixed,
            max_days,
            extra_harbours: NO_EXTRA_HARBOURS,
        }
    }
}

/// What a search does at a node once the shortest time to it is known.
enum Settled {
    /// Goes on from there.
    Open,
    /// Does not pass through.
    Closed,
    /// Stops.
    Goal,
}
