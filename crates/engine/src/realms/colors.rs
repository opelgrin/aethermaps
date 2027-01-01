//! Colours of realms, so that neighbours can be told apart.

use std::collections::BTreeMap;

use crate::palette::REALM_COLORS;

use super::grid::StepKind;
use super::ground::Ground;
use super::travel::NOBODY;

/// Step between the colours that successive domains try first. It shares no factor with the number
/// of colours, so all of them appear.
const FIRST_COLOR_STEP: usize = 5;

/// How two domains touch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Contact {
    pub(super) on_land: bool,
}

/// Picks an index into [`REALM_COLORS`] for each domain: a sovereign realm with its vassals.
///
/// `domain_at` holds the domain of each cell, or [`NOBODY`]. Domains that already have a color in
/// `kept` keep it. Others avoid the colors of their neighbours on land, then of those across
/// coastal waters, and then the ones used most.
pub(super) fn assign(ground: &Ground, domain_at: &[u32], kept: &[Option<u8>]) -> Vec<u8> {
    choose(&find_neighbors(ground, domain_at, kept.len()), kept)
}

/// Like [`assign`], with the domains that touch each one.
pub(super) fn choose(neighbors: &[BTreeMap<u32, Contact>], kept: &[Option<u8>]) -> Vec<u8> {
    let mut colors = kept.to_vec();
    let mut uses = [0_usize; REALM_COLORS.len()];
    for &color in kept.iter().flatten() {
        uses[usize::from(color) % REALM_COLORS.len()] += 1;
    }
    while let Some(domain) = most_constrained(neighbors, &colors) {
        let mut clashes = [(0_usize, 0_usize); REALM_COLORS.len()];
        for (&other, contact) in &neighbors[domain] {
            if let Some(color) = colors[other as usize] {
                let clash = &mut clashes[usize::from(color) % REALM_COLORS.len()];
                if contact.on_land {
                    clash.0 += 1;
                } else {
                    clash.1 += 1;
                }
            }
        }
        let first = domain * FIRST_COLOR_STEP;
        let color = (0..REALM_COLORS.len())
            .map(|k| (first + k) % REALM_COLORS.len())
            .min_by_key(|&c| (clashes[c], uses[c]))
            .unwrap_or(0);
        uses[color] += 1;
        colors[domain] = u8::try_from(color).ok();
    }
    colors.into_iter().map(Option::unwrap_or_default).collect()
}

/// The domain without a color that has the most colored neighbours on land.
fn most_constrained(neighbors: &[BTreeMap<u32, Contact>], colors: &[Option<u8>]) -> Option<usize> {
    let on_land = |domain: usize, only_colored: bool| {
        neighbors[domain]
            .iter()
            .filter(|(other, c)| c.on_land && (!only_colored || colors[**other as usize].is_some()))
            .count()
    };
    (0..colors.len())
        .filter(|&d| colors[d].is_none())
        .max_by_key(|&d| (on_land(d, true), on_land(d, false), std::cmp::Reverse(d)))
}

fn find_neighbors(ground: &Ground, domain_at: &[u32], count: usize) -> Vec<BTreeMap<u32, Contact>> {
    let mut neighbors = vec![BTreeMap::<u32, Contact>::new(); count];
    for cell in (0..domain_at.len()).filter(|&c| domain_at[c] != NOBODY) {
        ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            let (a, b) = (domain_at[cell], domain_at[to]);
            if step.kind == StepKind::Side && b != NOBODY && a != b {
                let on_land = !ground.water[cell] && !ground.water[to];
                neighbors[a as usize].entry(b).or_default().on_land |= on_land;
                neighbors[b as usize].entry(a).or_default().on_land |= on_land;
            }
        });
    }
    neighbors
}
