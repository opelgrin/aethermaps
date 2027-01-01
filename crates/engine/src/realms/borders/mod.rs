//! Draws the borders between provinces as smooth lines.
//!
//! Provinces are made of raster cells. Their edges are traced into lines that meet in shared
//! junctions (`trace`), moved onto the rivers they run along (`snap`), and smoothed together
//! (`net`). Wherever lines would then cross each other or a coast (`check`), they go back towards
//! the edges of the cells, which never cross. `finder` turns the lines into provinces again.

mod check;
mod finder;
mod net;
mod snap;
#[cfg(test)]
mod tests;
mod trace;

use std::collections::HashSet;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::grid::Grid;

use super::NO_PROVINCE;
use super::ground::Ground;
use check::Piece;
use net::{Drawn, Net};
use snap::Snapper;

pub use finder::{ProvinceFinder, ProvinceRow};

/// A line between two provinces, or between a province and land or sea that nobody rules.
///
/// Lines meet in shared end points, or close by repeating their first point. The way from one
/// point to the next is straight on a map of latitude and longitude. No two lines cross.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Border {
    /// Ids of the provinces to the left and to the right along the line.
    pub provinces: [Option<u32>; 2],
    /// Latitude and longitude (`deg`) of each point.
    pub line: Vec<[f32; 2]>,
}

/// Attempts with less and less smoothing.
const SMOOTH_ROUNDS: usize = 5;

/// Borders between the provinces of `province_of`, with `id` giving the id of each index. Borders
/// keep out of the merged cells in `cities`.
pub(super) fn draw(
    ground: &Ground,
    province_of: &Grid<u16>,
    cities: &HashSet<usize>,
    id: impl Fn(usize) -> u32,
) -> Vec<Border> {
    let arcs = trace::trace(province_of, &ground.grid.geom);
    let lines = draw_avoiding_conflicts(|avoid| {
        let snapped = Snapper::new(ground, &arcs, cities, avoid).snap();
        let mut net = Net::new(ground, &arcs, &snapped);
        net.smooth(cities);
        settle(&mut net, ground.grid.geom.h)
    });
    let owner = |raster: u32| {
        let index = province_of.as_slice()[raster as usize];
        (index != NO_PROVINCE).then(|| id(usize::from(index)))
    };
    arcs.iter()
        .zip(lines)
        .map(|(arc, line)| Border {
            provinces: arc.beside[0].map(owner),
            line,
        })
        .collect()
}

/// Retries border drawing with a monotonically growing set of conflicting river cells until no
/// new conflicts appear.
fn draw_avoiding_conflicts<T>(mut attempt: impl FnMut(&HashSet<u32>) -> (T, Vec<u32>)) -> T {
    let mut avoid = HashSet::new();
    loop {
        let (lines, conflicts) = attempt(&avoid);
        let known = avoid.len();
        avoid.extend(conflicts);
        if avoid.len() == known {
            return lines;
        }
    }
}

/// Smooths less where lines cross. Returns the lines, and the rivers of those that still do.
fn settle(net: &mut Net<'_>, rows: usize) -> (Vec<Vec<[f32; 2]>>, Vec<u32>) {
    let mut round = 0;
    loop {
        let (lines, drawn) = net.draw();
        let pieces: Vec<Piece> = drawn.iter().map(|d| d.piece).collect();
        let crossings = check::crossings(&pieces, rows);
        let crossed: Vec<&Drawn> = crossings
            .iter()
            .flat_map(|&(a, b)| [&drawn[a as usize], &drawn[b as usize]])
            .collect();
        round += 1;
        if round > SMOOTH_ROUNDS {
            return (lines, crossed.iter().flat_map(|d| d.rivers()).collect());
        }
        let strayed: Vec<&Drawn> = drawn.par_iter().filter(|d| net.strays(d)).collect();
        let mut changed = false;
        for piece in crossed.iter().chain(&strayed) {
            changed |= net.relax(piece);
        }
        if !changed {
            return (lines, crossed.iter().flat_map(|d| d.rivers()).collect());
        }
    }
}

/// Number of places where lines cross or touch other than at their ends.
#[cfg(test)]
fn count_crossings(borders: &[Border], rows: usize) -> usize {
    let pieces: Vec<Piece> = borders
        .iter()
        .flat_map(|b| b.line.windows(2))
        .map(|p| Piece::new([p[0], p[1]]))
        .collect();
    check::crossings(&pieces, rows).len()
}
