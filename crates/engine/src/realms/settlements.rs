//! Places cities one after another, best site first.

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_KM, to_f32};
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::grid::{StepKind, TravelGrid, floor_index, unit_at};
use super::travel::{Direction, Search, Travel};
use super::{Progress, RealmSettings, SiteKind};

/// Farthest that people bring food to a city (`days`). The share they bring falls evenly to zero.
pub(super) const MARKET_DAYS: f32 = 6.0;
/// Fewest people around a site that support a city.
pub(super) const FEWEST_PEOPLE: f64 = 65_000.0;
/// One candidate is considered in each patch of land of about this width (`km`).
const PATCH_KM: f64 = 60.0;
/// Smallest distance between cities relative to the flat-plain spacing, even across a ridge or
/// strait, so two world-scale cities do not stack on neighbouring cells.
pub(super) const CLOSEST_SHARE: f64 = 0.4;
/// Distance (`km`) from which a new city hardly changes what another site is worth.
const INFLUENCE_KM: f64 = 1_000.0;

/// Discharge (`m³/s`) from which a river mouth is worth most.
const GREAT_RIVER_M3PS: f32 = 10_000.0;
/// Depth of a pass between the heights beside it and the valleys it joins (`m`).
const PASS_M: f32 = 100.0;
/// Share of land around a coast that shelters it from the open sea.
const SHELTERED_LAND: f32 = 0.6;

/// Finished share of the work once every site has been assessed.
const ASSESSED: f64 = 0.15;
/// Parts that the candidates are split into for each thread. Some parts have much more land around
/// them than others.
const CHUNKS_PER_THREAD: usize = 4;
/// Smallest step of the progress that is worth telling.
const PROGRESS_STEP: f64 = 0.01;

/// How much the seed changes the worth of a site, and over what distance (`km`).
const CHANCE: f64 = 0.25;
const CHANCE_KM: f64 = 600.0;
const CHANCE_SALT: u64 = 0x6369_7479;

/// Parameters controlling greedy settlement placement at world or regional scale.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlacementConfig {
    /// Farthest that people bring food to a settlement (`days`).
    pub(super) market_days: f32,
    /// Fewest weighted people around a site that support a settlement.
    pub(super) fewest_people: f64,
    /// Candidate patch width (`km`).
    pub(super) patch_km: f64,
    /// Travel-time spacing between settlements on land and rivers (`days`).
    pub(super) spacing_days: f32,
    /// Smallest physical spacing relative to the flat-plain spacing.
    pub(super) closest_share: f64,
    /// Distance (`km`) within which a new settlement marks cached scores as stale. Fast rivers can
    /// carry its effect farther, so this only decides which scores are refreshed early.
    pub(super) influence_km: f64,
    /// Amplitude of site-quality seed variation.
    pub(super) chance: f64,
    /// Wavelength of site-quality seed variation (`km`).
    pub(super) chance_km: f64,
    pub(super) chance_salt: u64,
    pub(super) seed: u64,
}

impl PlacementConfig {
    pub(super) const fn world(settings: &RealmSettings) -> Self {
        Self {
            market_days: MARKET_DAYS,
            fewest_people: FEWEST_PEOPLE,
            patch_km: PATCH_KM,
            spacing_days: settings.city_spacing_days,
            closest_share: CLOSEST_SHARE,
            influence_km: INFLUENCE_KM,
            chance: CHANCE,
            chance_km: CHANCE_KM,
            chance_salt: CHANCE_SALT,
            seed: settings.seed,
        }
    }
}

/// An existing higher-tier settlement that depletes local rural catchment and blocks nearby sites
/// before a finer tier is placed.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreSeeded {
    pub(super) cell: usize,
    pub(super) market_days: f32,
    pub(super) block_days: f32,
}

/// Optional hooks customizing site scoring and anchor blocking during placement.
pub(super) struct PlacementHooks<'a> {
    pub(super) is_closed: &'a (dyn Fn(usize) -> bool + Sync),
    pub(super) scorer: &'a (dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
    /// Returns whether an anchor at `from_cell` blocks a candidate at `to_cell`.
    pub(super) can_block: &'a (dyn Fn(usize, usize) -> bool + Sync),
}

/// A chosen place for a city.
#[derive(Debug, Clone, Copy)]
pub(super) struct Site {
    pub(super) cell: usize,
    pub(super) kind: SiteKind,
    /// People who brought food here when the city was placed, weighted by how near they are.
    pub(super) people: f64,
}

struct Candidate {
    cell: usize,
    /// Center of the cell on the unit sphere.
    unit: [f64; 3],
    kind: SiteKind,
    /// Worth of the location beyond the people around it.
    bonus: f64,
    /// Whether a city was placed nearby since the site was last assessed.
    stale: bool,
    blocked: bool,
}

/// Places only the given cells, scoring each site's kind and nearby people without adding new ones.
pub(super) fn place_at(travel: &Travel<'_>, people: &[f64], cells: &[usize]) -> Vec<Site> {
    let mut remaining = people.to_vec();
    place_at_with(travel, &mut remaining, cells, MARKET_DAYS, &[], &site_kind)
}

/// Like [`place_at`], with a custom market radius (`days`) and site scorer.
///
/// Hands out people exactly as [`place_with_config`] does, first to `pre_seeded` and then to
/// `cells` in their order, so settlements that are kept also keep their populations. `remaining`
/// is left for the next finer tier.
pub(super) fn place_at_with(
    travel: &Travel<'_>,
    remaining: &mut [f64],
    cells: &[usize],
    market_days: f32,
    pre_seeded: &[PreSeeded],
    scorer: &(dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
) -> Vec<Site> {
    let mut search = Search::new(travel);
    for anchor in pre_seeded.iter().filter(|a| a.market_days > 0.0) {
        take_people(
            travel,
            anchor.cell,
            remaining,
            anchor.market_days,
            &mut search,
        );
    }
    let mut sites = Vec::with_capacity(cells.len());
    for &cell in cells {
        let people = people_near(travel, cell, remaining, market_days, &mut search);
        take_reached(&search, remaining, market_days);
        sites.push(Site {
            cell,
            kind: scorer(travel, cell).0,
            people,
        });
    }
    sites
}

/// Chooses all city sites. Cells in `fixed` come first and ignore every rule, and no others are
/// chosen where `is_closed` holds. `progress` receives the finished share of this work.
pub(super) fn place(
    travel: &Travel<'_>,
    remaining: &mut [f64],
    settings: &RealmSettings,
    fixed: &[usize],
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    progress: Progress<'_>,
) -> Result<Vec<Site>, EngineError> {
    let hooks = PlacementHooks {
        is_closed,
        scorer: &site_kind,
        can_block: &|_, _| true,
    };
    place_with_config(
        travel,
        remaining,
        PlacementConfig::world(settings),
        &[],
        fixed,
        &hooks,
        progress,
    )
}

/// Generalized greedy settlement placement used by both world cities and regional towns/villages.
///
/// Mutates `remaining` in place so a subsequent finer tier (e.g. villages after towns) automatically
/// draws from the unconsumed rural catchment.
pub(super) fn place_with_config(
    travel: &Travel<'_>,
    remaining: &mut [f64],
    cfg: PlacementConfig,
    pre_seeded: &[PreSeeded],
    fixed: &[usize],
    hooks: &PlacementHooks<'_>,
    progress: Progress<'_>,
) -> Result<Vec<Site>, EngineError> {
    let mut search = Search::new(travel);
    let pre_blocked = apply_pre_seeded(travel, remaining, pre_seeded, cfg, hooks, &mut search);
    if fixed.is_empty() && remaining.iter().sum::<f64>() < cfg.fewest_people {
        progress(1.0)?;
        return Ok(Vec::new());
    }
    let mut candidates = find_candidates(travel, remaining, cfg, hooks, &pre_blocked);
    let pool_len = rayon::current_num_threads().clamp(1, candidates.len().max(1));
    let mut pool = Vec::with_capacity(pool_len);
    let initial_people = assess_all(travel, remaining, cfg.market_days, &candidates, &mut pool);
    let mut spacing_search = Search::new(travel);
    progress(ASSESSED)?;
    let mut told = ASSESSED;
    let mut best_score = cfg.fewest_people;
    let mut queue = FloodQueue::default();
    for (i, &near) in initial_people.iter().enumerate() {
        // Rural `remaining` only ever decreases, so a candidate below `fewest_people` during the
        // initial assessment can never become viable later.
        if near >= cfg.fewest_people {
            let score = near * candidates[i].bonus;
            best_score = best_score.max(score);
            queue.push(to_f32(-score), cell_u32(i));
        }
    }
    let mut sites = Vec::new();
    for &cell in fixed {
        let site = Site {
            cell,
            kind: (hooks.scorer)(travel, cell).0,
            people: people_near(travel, cell, remaining, cfg.market_days, &mut search),
        };
        take_reached(&search, remaining, cfg.market_days);
        block_neighbors(travel, site.cell, cfg, &mut candidates, &mut search);
        sites.push(site);
    }
    let batch_limit = pool.len();
    let mut kept_fresh = Vec::with_capacity(batch_limit);
    while let Some((negative_score, i)) = queue.pop() {
        if candidates[i as usize].blocked {
            continue;
        }
        if candidates[i as usize].stale && batch_limit >= 2 {
            let batch = pop_stale_batch(
                &mut queue,
                &candidates,
                (negative_score, i),
                batch_limit,
                &mut kept_fresh,
            );
            for (score, idx) in kept_fresh.drain(..) {
                queue.push(score, idx);
            }
            if batch.len() >= 2 {
                reassess_batch(
                    travel,
                    remaining,
                    cfg,
                    &mut candidates,
                    &mut queue,
                    &batch,
                    &mut pool,
                );
                continue;
            }
        }
        let settled_site = if candidates[i as usize].stale {
            reassess_stale_candidate(
                travel,
                remaining,
                cfg,
                &mut candidates,
                &mut queue,
                (negative_score, i),
                &mut search,
            )
        } else {
            settle_fresh_candidate(
                travel,
                remaining,
                cfg,
                &mut candidates,
                &mut queue,
                (negative_score, i),
                [&mut search, &mut spacing_search],
            )
        };
        let Some(site) = settled_site else {
            continue;
        };
        sites.push(site);
        let score = f64::from(-negative_score);
        let done = ASSESSED + (1.0 - ASSESSED) * placed_share(best_score, score, cfg.fewest_people);
        if done >= told + PROGRESS_STEP {
            told = done;
            progress(done)?;
        }
    }
    Ok(sites)
}

/// Re-evaluates a single stale top candidate, re-queuing it if its score dropped or settling it
/// immediately if it remained viable and undefeated.
fn reassess_stale_candidate(
    travel: &Travel<'_>,
    remaining: &mut [f64],
    cfg: PlacementConfig,
    candidates: &mut [Candidate],
    queue: &mut FloodQueue,
    (negative_score, i): (f32, u32),
    search: &mut Search,
) -> Option<Site> {
    let candidate = &mut candidates[i as usize];
    let cell = candidate.cell;
    let near = people_near(travel, cell, remaining, cfg.market_days, search);
    candidate.stale = false;
    if !keeps_rank(candidate, near, cfg, queue, (negative_score, i)) {
        return None;
    }
    let kind = candidate.kind;
    take_reached(search, remaining, cfg.market_days);
    block_neighbors(travel, cell, cfg, candidates, search);
    Some(Site {
        cell,
        kind,
        people: near,
    })
}

/// Whether a top candidate with `near` people around it is still worth what it was ranked by.
/// Otherwise queues it again with its new score, or drops it if too few people are left.
///
/// People are only ever taken away, so queued scores never understate a site. Checking each site
/// right before it settles thus always picks the best one, no matter which others were refreshed
/// before, and so regardless of the number of threads.
fn keeps_rank(
    candidate: &Candidate,
    near: f64,
    cfg: PlacementConfig,
    queue: &mut FloodQueue,
    (negative_score, i): (f32, u32),
) -> bool {
    if near < cfg.fewest_people {
        return false;
    }
    let score = to_f32(-near * candidate.bonus);
    if score > negative_score {
        queue.push(score, i);
        return false;
    }
    true
}

/// Evaluates a non-stale top candidate by overlapping its exact `people_near` check with
/// `Spacing::around`, then settles and blocks neighbors if it keeps its rank. It may not, since
/// settlements beyond `influence_km` can share its people along a fast river.
fn settle_fresh_candidate(
    travel: &Travel<'_>,
    remaining: &mut [f64],
    cfg: PlacementConfig,
    candidates: &mut [Candidate],
    queue: &mut FloodQueue,
    (negative_score, i): (f32, u32),
    [search, spacing_search]: [&mut Search; 2],
) -> Option<Site> {
    let candidate = &candidates[i as usize];
    let cell = candidate.cell;
    let (near, spacing) = rayon::join(
        || people_near(travel, cell, remaining, cfg.market_days, search),
        || {
            Spacing::around(
                travel,
                cell,
                cfg.spacing_days,
                cfg.closest_share,
                spacing_search,
            )
        },
    );
    if !keeps_rank(candidate, near, cfg, queue, (negative_score, i)) {
        return None;
    }
    let kind = candidate.kind;
    take_reached(search, remaining, cfg.market_days);
    apply_blocking(travel, cell, cfg, &spacing, candidates, spacing_search);
    Some(Site {
        cell,
        kind,
        people: near,
    })
}

/// Drains up to `limit` unblocked `stale` candidates near the top of `queue`, starting with
/// `first`. Non-stale entries skipped along the way (at most `limit`) are stored in `kept_fresh`
/// for immediate restoration after parallel reassessment.
fn pop_stale_batch(
    queue: &mut FloodQueue,
    candidates: &[Candidate],
    first: (f32, u32),
    limit: usize,
    kept_fresh: &mut Vec<(f32, u32)>,
) -> Vec<(f32, u32)> {
    let mut batch = Vec::with_capacity(limit);
    batch.push(first);
    while batch.len() < limit && kept_fresh.len() < limit {
        let Some(entry) = queue.pop() else {
            break;
        };
        let cand = &candidates[entry.1 as usize];
        if cand.blocked {
            continue;
        }
        if !cand.stale {
            kept_fresh.push(entry);
            continue;
        }
        batch.push(entry);
    }
    batch
}

/// Recomputes `people_near` for a batch of top-of-heap stale candidates in parallel against the
/// current read-only `remaining` slice, reusing `pool` searches, and re-inserts viable candidates.
fn reassess_batch(
    travel: &Travel<'_>,
    remaining: &[f64],
    cfg: PlacementConfig,
    candidates: &mut [Candidate],
    queue: &mut FloodQueue,
    batch: &[(f32, u32)],
    pool: &mut [Search],
) {
    let results: Vec<f64> = batch
        .par_iter()
        .zip(pool.par_iter_mut())
        .map(|(&(_, idx), search)| {
            people_near(
                travel,
                candidates[idx as usize].cell,
                remaining,
                cfg.market_days,
                search,
            )
        })
        .collect();
    for (&(_, idx), near) in batch.iter().zip(results) {
        let cand = &mut candidates[idx as usize];
        cand.stale = false;
        if near >= cfg.fewest_people {
            queue.push(to_f32(-near * cand.bonus), idx);
        }
    }
}

fn apply_pre_seeded(
    travel: &Travel<'_>,
    remaining: &mut [f64],
    pre_seeded: &[PreSeeded],
    cfg: PlacementConfig,
    hooks: &PlacementHooks<'_>,
    search: &mut Search,
) -> Vec<bool> {
    let mut pre_blocked = vec![false; travel.ground.grid.len()];
    for anchor in pre_seeded {
        if anchor.market_days > 0.0 {
            take_people(travel, anchor.cell, remaining, anchor.market_days, search);
        }
        if anchor.block_days > 0.0 {
            mark_blocked(
                travel,
                anchor.cell,
                anchor.block_days,
                cfg.closest_share,
                hooks.can_block,
                &mut pre_blocked,
                search,
            );
        }
    }
    pre_blocked
}

/// Finished share of placing cities when the best site left has a score of `score`. Scores fall
/// by about the same factor with each city until too few people are left.
fn placed_share(best_score: f64, score: f64, fewest_people: f64) -> f64 {
    let whole = (best_score / fewest_people.max(1.0)).ln();
    if whole > 0.0 {
        ((best_score / score.max(1.0)).ln() / whole).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Share of the food that people `days` away bring to a settlement.
fn market_share(days: f32, market_days: f32) -> f64 {
    f64::from(1.0 - days / market_days.max(f32::MIN_POSITIVE)).max(0.0)
}

/// People who would bring food to `cell`. [`take_reached`] hands them out afterwards.
pub(super) fn people_near(
    travel: &Travel<'_>,
    cell: usize,
    remaining: &[f64],
    market_days: f32,
    search: &mut Search,
) -> f64 {
    search.run_distances(travel, [cell], Direction::Inbound, market_days, |_| true);
    let nodes = search.reached().iter().map(|&n| n as usize);
    nodes
        .filter(|&n| n < remaining.len())
        .map(|n| remaining[n] * market_share(search.days(n), market_days))
        .sum()
}

fn take_people(
    travel: &Travel<'_>,
    cell: usize,
    remaining: &mut [f64],
    market_days: f32,
    search: &mut Search,
) {
    search.run_distances(travel, [cell], Direction::Inbound, market_days, |_| true);
    take_reached(search, remaining, market_days);
}

/// Hands out the people whom the last [`people_near`] counted with `search`.
pub(super) fn take_reached(search: &Search, remaining: &mut [f64], market_days: f32) {
    for &n in search.reached() {
        let n = n as usize;
        if n < remaining.len() {
            remaining[n] *= 1.0 - market_share(search.days(n), market_days);
        }
    }
}

/// Marks cells blocked by a pre-seeded anchor before candidate discovery so a patch never wastes
/// its sole candidate slot on a cell the anchor immediately excludes (e.g. across a border river).
fn mark_blocked(
    travel: &Travel<'_>,
    cell: usize,
    spacing_days: f32,
    closest_share: f64,
    can_block: &(dyn Fn(usize, usize) -> bool + Sync),
    blocked: &mut [bool],
    search: &mut Search,
) {
    let spacing = Spacing::around(travel, cell, spacing_days, closest_share, search);
    for &node in search.reached() {
        let n = travel.cell_of(node as usize);
        if n >= blocked.len() || blocked[n] {
            continue;
        }
        let km = travel.ground.grid.distance_km(cell, n);
        blocked[n] = spacing.rules_out(km, search.days(n)) && can_block(cell, n);
    }
    if spacing.min_km <= 0.0 {
        return;
    }
    let grid = &travel.ground.grid;
    if let Some(cell_m) = grid.cell_m() {
        mark_blocked_planar(grid, cell, cell_m, spacing.min_km, can_block, blocked);
        return;
    }
    let here = (cell, grid.unit(cell));
    for (n, is_blocked) in blocked.iter_mut().enumerate() {
        if *is_blocked {
            continue;
        }
        let there = (n, grid.unit(n));
        if let Some(km) = grid.distance_within_km(here, there, spacing.min_km)
            && km < spacing.min_km
            && can_block(cell, n)
        {
            *is_blocked = true;
        }
    }
}

/// Marks planar cells strictly within `min_km` of `cell` by scanning only its bounding box.
fn mark_blocked_planar(
    grid: &TravelGrid,
    cell: usize,
    cell_m: f64,
    min_km: f64,
    can_block: &(dyn Fn(usize, usize) -> bool + Sync),
    blocked: &mut [bool],
) {
    let (w, h) = (grid.geom.w, grid.geom.h);
    let (cx, cy) = (cell % w, cell / w);
    let max_cells = min_km * 1.0e3 / cell_m;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive cell radius bounded by grid dimensions"
    )]
    let radius = max_cells.ceil().min(w.max(h) as f64) as usize;
    let y0 = cy.saturating_sub(radius);
    let y1 = (cy + radius).min(h - 1);
    let x0 = cx.saturating_sub(radius);
    let x1 = (cx + radius).min(w - 1);
    let scale_km = cell_m * 1.0e-3;
    for y in y0..=y1 {
        let dy = y as f64 - cy as f64;
        let dy_sq = dy * dy;
        for x in x0..=x1 {
            let n = y * w + x;
            if blocked[n] {
                continue;
            }
            let dx = x as f64 - cx as f64;
            let dist_sq = dx * dx + dy_sq;
            if dist_sq <= max_cells * max_cells
                && dist_sq.sqrt() * scale_km < min_km
                && can_block(cell, n)
            {
                blocked[n] = true;
            }
        }
    }
}

/// How much room a settlement needs.
struct Spacing {
    days: f32,
    /// Smallest distance to others (`km`), and the one from which they never are in the way.
    min_km: f64,
    max_km: f64,
}

impl Spacing {
    /// Runs `search` over the land around `cell` that is close enough to matter.
    fn around(
        travel: &Travel<'_>,
        cell: usize,
        spacing_days: f32,
        closest_share: f64,
        search: &mut Search,
    ) -> Self {
        let ground = travel.ground;
        let days = spacing_days.max(0.0);
        let max_km = f64::from(days * travel.land_km_per_day());
        if let Some(cell_m) = ground.grid.cell_m() {
            let w = ground.grid.geom.w;
            let (cx, cy) = ((cell % w) as f64, (cell / w) as f64);
            let max_cells_sq = (max_km * 1.0e3 / cell_m).powi(2);
            search.run_terrain(travel, [cell], Direction::RoundTrip, days, |n| {
                let at = travel.cell_of(n);
                if ground.water[at] {
                    return false;
                }
                let dx = (at % w) as f64 - cx;
                let dy = (at / w) as f64 - cy;
                dx * dx + dy * dy <= max_cells_sq
            });
        } else {
            search.run_terrain(travel, [cell], Direction::RoundTrip, days, |n| {
                let at = travel.cell_of(n);
                !ground.water[at] && ground.grid.distance_km(cell, at) <= max_km
            });
        }
        Self {
            days,
            min_km: closest_share * max_km,
            max_km,
        }
    }

    /// Whether a place at a distance of `km`, `days` away, is too close.
    fn rules_out(&self, km: f64, days: f32) -> bool {
        km < self.min_km || (km < self.max_km && days < self.days)
    }
}

/// Rules out candidates too close to the new settlement at `cell`, and marks those it affects.
///
/// Spacing is measured in travel duration on land and rivers, capped at the flat-plain distance
/// so fast riverboats do not over-block while rugged terrain and mountain passes naturally allow
/// closer valley settlements. Sea and lake cells are not traversed, so islands across a strait can
/// each host a settlement down to the physical floor.
fn block_neighbors(
    travel: &Travel<'_>,
    cell: usize,
    cfg: PlacementConfig,
    candidates: &mut [Candidate],
    search: &mut Search,
) {
    let spacing = Spacing::around(travel, cell, cfg.spacing_days, cfg.closest_share, search);
    apply_blocking(travel, cell, cfg, &spacing, candidates, search);
}

fn apply_blocking(
    travel: &Travel<'_>,
    cell: usize,
    cfg: PlacementConfig,
    spacing: &Spacing,
    candidates: &mut [Candidate],
    search: &Search,
) {
    let grid = &travel.ground.grid;
    let reach_km = cfg.influence_km.max(spacing.max_km);
    if let Some(cell_m) = grid.cell_m() {
        let w = grid.geom.w;
        let (cx, cy) = ((cell % w) as f64, (cell / w) as f64);
        let scale_km = cell_m * 1.0e-3;
        let reach_cells_sq = (reach_km / scale_km).powi(2);
        for candidate in candidates.iter_mut().filter(|c| !c.blocked) {
            let dx = (candidate.cell % w) as f64 - cx;
            let dy = (candidate.cell / w) as f64 - cy;
            let dist_sq = dx * dx + dy * dy;
            if dist_sq > reach_cells_sq {
                continue;
            }
            let km = dist_sq.sqrt() * scale_km;
            candidate.stale |= km < cfg.influence_km;
            candidate.blocked = spacing.rules_out(km, search.days(candidate.cell));
        }
        return;
    }
    let here = (cell, grid.unit(cell));
    for candidate in candidates.iter_mut().filter(|c| !c.blocked) {
        let there = (candidate.cell, candidate.unit);
        let Some(km) = grid.distance_within_km(here, there, reach_km) else {
            continue;
        };
        candidate.stale |= km < cfg.influence_km;
        candidate.blocked = spacing.rules_out(km, search.days(candidate.cell));
    }
}

/// Worth of all candidates before any settlement is placed, populating `pool` with reusable
/// per-worker [`Search`] buffers for subsequent parallel batch reassessments.
fn assess_all(
    travel: &Travel<'_>,
    people: &[f64],
    market_days: f32,
    candidates: &[Candidate],
    pool: &mut Vec<Search>,
) -> Vec<f64> {
    let pool_len = rayon::current_num_threads().clamp(1, candidates.len().max(1));
    pool.resize_with(pool_len, || Search::new(travel));
    if candidates.is_empty() {
        return Vec::new();
    }
    // Work-steal dynamic chunks across the pre-allocated per-worker `Search` pool so uneven
    // coastal/mountain regions stay load-balanced without allocating extra `Search` buffers.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let chunk = candidates
        .len()
        .div_ceil(CHUNKS_PER_THREAD * pool_len)
        .max(1);
    let mut results = vec![0.0_f64; candidates.len()];
    let parts: Vec<Vec<(usize, f64)>> = pool
        .par_iter_mut()
        .map(|search| {
            let mut local = Vec::new();
            loop {
                let start = next.fetch_add(chunk, std::sync::atomic::Ordering::Relaxed);
                if start >= candidates.len() {
                    break;
                }
                let end = (start + chunk).min(candidates.len());
                for (offset, c) in candidates[start..end].iter().enumerate() {
                    let near = people_near(travel, c.cell, people, market_days, search);
                    local.push((start + offset, near));
                }
            }
            local
        })
        .collect();
    for (idx, near) in parts.into_iter().flatten() {
        results[idx] = near;
    }
    results
}

/// The best open site in every patch of inhabited land.
fn find_candidates(
    travel: &Travel<'_>,
    people: &[f64],
    cfg: PlacementConfig,
    hooks: &PlacementHooks<'_>,
    pre_blocked: &[bool],
) -> Vec<Candidate> {
    let grid = &travel.ground.grid;
    let patches = Patches::for_grid(grid, cfg.patch_km);
    let chance = SphericalNoise::new(cfg.seed ^ cfg.chance_salt);
    let sites: Vec<Option<(usize, f64, Candidate)>> = (0..grid.len())
        .into_par_iter()
        .map(|cell| {
            if pre_blocked[cell]
                || people[cell] <= 0.0
                || !travel.ground.buildable[cell]
                || (hooks.is_closed)(cell)
            {
                return None;
            }
            let (kind, bonus) = (hooks.scorer)(travel, cell);
            let unit = grid.unit(cell);
            let luck = chance.fbm_sphere(unit, EARTH_RADIUS_KM / cfg.chance_km, 2, 2.0, 0.5);
            let bonus = bonus * (1.0 + cfg.chance * luck);
            let density = people[cell] / grid.area_km2(cell);
            let candidate = Candidate {
                cell,
                unit,
                kind,
                bonus,
                stale: false,
                blocked: false,
            };
            // Fields at the gates matter less than the location.
            Some((
                patches.of(cell, unit),
                bonus * (density + 1.0).powf(0.25),
                candidate,
            ))
        })
        .collect();
    let mut best: Vec<Option<(f64, Candidate)>> = Vec::new();
    best.resize_with(patches.count(), || None);
    for (patch, worth, candidate) in sites.into_iter().flatten() {
        let slot = &mut best[patch];
        if slot.as_ref().is_none_or(|(best, _)| worth > *best) {
            *slot = Some((worth, candidate));
        }
    }
    best.into_iter().flatten().map(|(_, c)| c).collect()
}

/// Why a city would stand at `cell`, and how much the location adds to its worth.
pub(super) fn site_kind(travel: &Travel<'_>, cell: usize) -> (SiteKind, f64) {
    let ground = travel.ground;
    let mut best = (SiteKind::Plain, 1.0);
    let mut offer = |kind, bonus| {
        if bonus > best.1 {
            best = (kind, bonus);
        }
    };
    if ground.setting[cell].pass_m >= PASS_M {
        offer(SiteKind::Pass, 1.55);
    }
    let (mut on_sea, mut on_lake, mut tributaries) = (false, false, 0);
    ground.grid.for_each_step(cell, |step| {
        let to = step.to as usize;
        if step.kind == StepKind::Side && ground.water[to] {
            // Lakes have their bed above the sea or lie far below their banks.
            on_lake |= ground.elevation_m[to] >= 0.0;
            on_sea |= ground.elevation_m[to] < 0.0;
        }
        let joins = step.kind != StepKind::Long && ground.receiver[to] as usize == cell;
        tributaries += u32::from(joins && travel.is_navigable(to));
    });
    if on_sea {
        offer(SiteKind::Coast, 1.15);
        if ground.setting[cell].land_share >= SHELTERED_LAND {
            offer(SiteKind::ShelteredCoast, 1.35);
        }
    }
    if on_lake {
        offer(SiteKind::LakeShore, 1.25);
    }
    if travel.is_navigable(cell) {
        offer(SiteKind::River, 1.25);
        if tributaries == 0 {
            offer(SiteKind::HeadOfNavigation, 1.3);
        }
        if tributaries > 1 {
            offer(SiteKind::Confluence, 1.45);
        }
        if ground.water[ground.receiver[cell] as usize] {
            let size = (ground.discharge_m3ps[cell] / GREAT_RIVER_M3PS)
                .min(1.0)
                .sqrt();
            offer(SiteKind::RiverMouth, 1.4 + 0.4 * f64::from(size));
        }
    }
    best
}

/// Patches of land of roughly equal size, either spherical bands or planar tiles.
enum Patches {
    Globe {
        /// First patch and number of patches in each band.
        bands: Vec<(usize, usize)>,
        count: usize,
    },
    Planar {
        grid_w: usize,
        cols: usize,
        rows: usize,
        patch_cells: f64,
    },
}

impl Patches {
    fn for_grid(grid: &TravelGrid, patch_km: f64) -> Self {
        if let Some(cell_m) = grid.cell_m() {
            let patch_cells = (patch_km * 1.0e3 / cell_m).max(1.0);
            let cols = whole(grid.geom.w as f64 / patch_cells);
            let rows = whole(grid.geom.h as f64 / patch_cells);
            return Self::Planar {
                grid_w: grid.geom.w,
                cols,
                rows,
                patch_cells,
            };
        }
        let band_count = whole(std::f64::consts::PI * EARTH_RADIUS_KM / patch_km);
        let mut count = 0;
        let bands = (0..band_count)
            .map(|b| {
                let colatitude = (b as f64 + 0.5) / band_count as f64 * std::f64::consts::PI;
                let around_km = std::f64::consts::TAU * EARTH_RADIUS_KM * colatitude.sin();
                let band = (count, whole(around_km / patch_km));
                count += band.1;
                band
            })
            .collect();
        Self::Globe { bands, count }
    }

    const fn count(&self) -> usize {
        match *self {
            Self::Globe { count, .. } => count,
            Self::Planar { cols, rows, .. } => cols * rows,
        }
    }

    fn of(&self, cell: usize, [x, y, z]: [f64; 3]) -> usize {
        match self {
            Self::Globe { bands, .. } => {
                let south = z.clamp(-1.0, 1.0).acos() / std::f64::consts::PI;
                let (first, count) = bands[floor_index(south * bands.len() as f64, bands.len())];
                let east = y.atan2(x) / std::f64::consts::TAU + 0.5;
                first + floor_index(east * count as f64, count)
            }
            &Self::Planar {
                grid_w,
                cols,
                rows,
                patch_cells,
            } => {
                let px = floor_index((cell % grid_w) as f64 / patch_cells, cols);
                let py = floor_index((cell / grid_w) as f64 / patch_cells, rows);
                py * cols + px
            }
        }
    }
}

/// Rounds to a count of at least one.
const fn whole(x: f64) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "counts are small and positive"
    )]
    let count = x.round().max(1.0) as usize;
    count
}

/// Cell of the grid that contains a place.
pub(super) fn cell_at(grid: &TravelGrid, lat_deg: f64, lon_deg: f64) -> usize {
    grid.cell_containing(unit_at((lat_deg, lon_deg)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Plain, even};
    use super::super::travel::TravelConfig;
    use super::*;

    #[test]
    fn pre_seeded_anchor_blocks_within_min_km_across_water() {
        // Two land masses separated by a one-column strait just west of the prime meridian.
        let ground = Plain::new(|_, lon| {
            if (-0.3..0.0).contains(&lon) {
                -10.0
            } else {
                10.0
            }
        })
        .ground();
        let travel = Travel::new(&ground, TravelConfig::default());
        let west = cell_at(&ground.grid, 0.0, -0.53);
        let east = cell_at(&ground.grid, 0.0, 0.18);
        assert!(!ground.water[west] && !ground.water[east]);
        // At 1024x512 near the equator, 1 deg ~ 111 km; 9 days * 30 km/day * 0.4 = 108 km.
        let min_km = CLOSEST_SHARE * 9.0 * f64::from(travel.land_km_per_day());
        assert!(ground.grid.distance_km(west, east) < min_km);

        let mut search = Search::new(&travel);
        let mut blocked = vec![false; ground.grid.len()];
        mark_blocked(
            &travel,
            west,
            9.0,
            CLOSEST_SHARE,
            &|_, _| true,
            &mut blocked,
            &mut search,
        );
        assert!(
            !search.days(east).is_finite(),
            "east shore must not be reached over land"
        );
        assert!(
            blocked[east],
            "cell across narrow strait within min_km must be blocked"
        );

        let mut exempt = vec![false; ground.grid.len()];
        mark_blocked(
            &travel,
            west,
            9.0,
            CLOSEST_SHARE,
            &|_, n| n != east,
            &mut exempt,
            &mut search,
        );
        assert!(
            !exempt[east],
            "can_block must still be able to exempt cells across water"
        );
    }

    /// Names of the sites placed along a fast river by a pool of `threads`, in order.
    ///
    /// `hub` settles first and makes `second` and `lower` stale. `upper` and `lower` then compete
    /// for the people at `SHARED`, although they are farther apart than `influence_km`. Without
    /// these people, `rival` is a better site than `lower`, and there is only room for one.
    #[test]
    fn placement_does_not_depend_on_the_number_of_threads() {
        const SHARED: (f64, f64) = (0.0, 0.0);
        // Name, place, people, and worth of the location.
        let open = [
            ("hub", (-1.8, 1.08), 1.0e6, 20.0),
            ("second", (-1.8, 2.16), 1.0e6, 10.0),
            ("upper", (0.9, 0.0), 1.0e5, 3.0),
            ("lower", (-1.8, 0.0), 1.0e5, 1.0),
            ("rival", (-1.8, -0.7), 2.0e5, 1.5),
        ];
        let ground = Plain::new(|_, _| 10.0)
            .with_river(0.0, (4.0, -6.0), 400.0)
            .ground();
        let travel = Travel::new(&ground, even());
        let cell = |(lat, lon)| cell_at(&ground.grid, lat, lon);
        let sites = open.map(|(name, place, people, bonus)| (name, cell(place), people, bonus));
        let cfg = PlacementConfig {
            spacing_days: 3.0,
            influence_km: 150.0,
            chance: 0.0,
            ..PlacementConfig::world(&RealmSettings::default())
        };
        let site_of = |cell| sites.iter().find(|site| site.1 == cell);
        let (upper, lower) = (sites[2].1, sites[3].1);
        assert!(ground.grid.distance_km(upper, lower) > cfg.influence_km);
        let hooks = PlacementHooks {
            is_closed: &|cell| site_of(cell).is_none(),
            scorer: &|_, cell| (SiteKind::Plain, site_of(cell).map_or(1.0, |site| site.3)),
            can_block: &|_, _| true,
        };
        let place_with_threads = |threads: usize| -> Vec<&'static str> {
            let mut remaining = vec![0.0; ground.grid.len()];
            remaining[cell(SHARED)] = 1.0e6;
            for &(_, cell, people, _) in &sites {
                remaining[cell] = people;
            }
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let placed = pool
                .install(|| {
                    place_with_config(&travel, &mut remaining, cfg, &[], &[], &hooks, &mut |_| {
                        Ok(())
                    })
                })
                .unwrap();
            placed
                .iter()
                .map(|site| site_of(site.cell).unwrap().0)
                .collect()
        };
        let placed = [1, 2, 4, 18].map(place_with_threads);
        let best_first = ["hub", "second", "upper", "rival"];
        assert_eq!(placed, [best_first; 4]);
    }
}
