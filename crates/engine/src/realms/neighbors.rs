//! Which pieces of land are neighbours, by land or by sea.

use std::collections::BTreeMap;

use super::grid::great_circle_km;

/// Neighbouring territories with the length of their common border (`km`).
pub(super) type Borders = BTreeMap<(u32, u32), f64>;

/// Trade and travel between two distinct territories, smaller index first.
#[derive(Debug, Clone, Copy)]
pub(super) struct Link {
    pub(super) ends: [usize; 2],
    pub(super) days: f64,
    pub(super) traffic: f64,
    pub(super) is_sea: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Neighbor {
    pub(super) index: usize,
    /// Length of the common border (`km`), zero across the sea.
    pub(super) border_km: f64,
    pub(super) days: f64,
    /// Trade between the two, from 0 to 1.
    pub(super) trade: f64,
}

/// Neighbours of each territory: those that touch it by land, and those that a sea route of at
/// most `most_sea_days` joins to it. `units` are their centers, and `wild_km_per_day` is the speed
/// across borders that no route crosses.
pub(super) fn join_neighbors(
    units: &[[f64; 3]],
    borders: &Borders,
    links: &[Link],
    wild_km_per_day: f64,
    most_sea_days: f64,
) -> Vec<Vec<Neighbor>> {
    let mut traffic: Vec<f64> = links.iter().map(|l| l.traffic).collect();
    traffic.sort_unstable_by(f64::total_cmp);
    let typical = traffic.get(traffic.len() / 2).copied().unwrap_or(1.0);
    let mut joined: BTreeMap<(usize, usize), (f64, f64, f64)> = BTreeMap::new();
    for (&(a, b), &km) in borders {
        let (a, b) = (a as usize, b as usize);
        let apart_km = great_circle_km(units[a], units[b]);
        joined.insert((a, b), (km, apart_km / wild_km_per_day, 0.0));
    }
    for link in links {
        let pair = (link.ends[0], link.ends[1]);
        let counts = if link.is_sea {
            link.days <= most_sea_days
        } else {
            // Otherwise the way leads through land that belongs to nobody.
            joined.contains_key(&pair)
        };
        if !counts {
            continue;
        }
        let trade = link.traffic / (link.traffic + typical.max(f64::MIN_POSITIVE));
        let slot = joined.entry(pair).or_insert((0.0, link.days, trade));
        slot.1 = slot.1.min(link.days);
        slot.2 = slot.2.max(trade);
    }
    let mut neighbors = vec![Vec::new(); units.len()];
    for ((a, b), (border_km, days, trade)) in joined {
        for (from, index) in [(a, b), (b, a)] {
            neighbors[from].push(Neighbor {
                index,
                border_km,
                days,
                trade,
            });
        }
    }
    neighbors
}

/// Nodes `0..count` in a row, each `days` from the next.
#[cfg(test)]
pub(super) fn chain(count: usize, days: f64) -> Vec<Vec<Neighbor>> {
    let mut neighbors = vec![Vec::new(); count];
    for a in 1..count {
        for (from, index) in [(a - 1, a), (a, a - 1)] {
            neighbors[from].push(Neighbor {
                index,
                border_km: 1.0,
                days,
                trade: 0.0,
            });
        }
    }
    neighbors
}
