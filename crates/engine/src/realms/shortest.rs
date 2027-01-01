//! Shortest travel times on graphs of cities or provinces.

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;

/// Lowers `days` to the travel time from `start` wherever that is at most `max_days` and shorter
/// than what is there. `ways` gives the nodes next to a node, and the days to them. With a `goal`,
/// stops once the time to it is final.
///
/// The queue rounds to `f32`, so it only sets the order of the nodes: whether a node is finished,
/// and the time at which the way goes on from it, must not depend on what the queue returns.
pub(super) fn shorten_days<W: IntoIterator<Item = (usize, f64)>>(
    start: usize,
    goal: Option<usize>,
    max_days: f64,
    days: &mut [f64],
    ways: impl Fn(usize) -> W,
) {
    let mut done = vec![false; days.len()];
    let mut queue = FloodQueue::default();
    days[start] = 0.0;
    queue.push(0.0, cell_u32(start));
    while let Some((_, node)) = queue.pop() {
        let node = node as usize;
        if std::mem::replace(&mut done[node], true) {
            continue;
        }
        if goal == Some(node) {
            return;
        }
        for (other, step_days) in ways(node) {
            let total = days[node] + step_days;
            if !done[other] && total < days[other] && total <= max_days {
                days[other] = total;
                queue.push(to_f32(total), cell_u32(other));
            }
        }
    }
}
