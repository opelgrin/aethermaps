//! Regional travel working grid, climate habitability, and world-budget reconciliation.

use rayon::prelude::*;

use crate::climate::MONTHS_PER_YEAR;
use crate::d8::D8_OFFSETS;
use crate::edit_products::LandMonth;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::cell_u32;
use crate::params::PlanetParams;
use crate::regional::{Cover, Region};
use crate::solar::solar_declination_rad;
use crate::water_balance::{
    SoilBucketParams, extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm,
    step_soil_bucket_with_evap,
};

use super::super::grid::TravelGrid;
use super::super::ground::{Ground, NO_RECEIVER, PlanarGroundInput};
use super::super::habitability::{self, LandClimate};
use super::super::travel::TravelConfig;
use super::banks::WettedChannelMask;

/// Maximum cell count of the downsampled regional political travel grid (`500k` cells).
const MAX_TRAVEL_CELLS: usize = 500_000;
/// Physical reach (`m`) for local regional relief, passes, and coastal shelter.
const REGIONAL_RELIEF_REACH_M: f64 = 5_000.0;
/// Maximum terrain slope (`m/m`) considered buildable for towns, villages, and footprints.
pub(super) const CLIFF_SLOPE: f32 = 0.30;
/// Extra land travel drag across `Cover::Marsh`.
const MARSH_DRAG: f32 = 3.5;
/// Habitability multiplier on marshes (people fish and cut reeds at margins, not plough inside).
const MARSH_HABITABILITY_SCALE: f32 = 0.15;
/// Years of soil-bucket spinup to reach a steady seasonal moisture cycle.
const BUCKET_SPINUP_YEARS: usize = 2;
/// Rain-fed density (`people/km²`) below which land counts as sparse herding/pasture.
const PASTURE_MAX_DENSITY: f32 = 0.75;

/// Downsampled regional terrain, cover, and climate prepared for political routing and placement.
pub(super) struct RegionalSurface {
    pub(super) stride: usize,
    pub(super) relief_reach_m: f64,
    pub(super) ground: Ground,
    pub(super) raw_density: Vec<f32>,
    pub(super) mean_slope: Vec<f32>,
    pub(super) cover: Vec<Cover>,
    pub(super) herding: Vec<bool>,
    pub(super) oasis: Vec<bool>,
    pub(super) lake_water: Vec<bool>,
    pub(super) sea_water: Vec<bool>,
    /// Fine-grid wide-river wetted channel mask (`4 √Q m`).
    pub(super) banks: WettedChannelMask,
    /// Coarse cells that contain or border a wetted navigable river channel (bank-aware ports).
    pub(super) coarse_borders_nav: Vec<bool>,
    /// Adjacent river discharge (`m³/s`) on dry coarse bank cells (`0.0` inside river channels).
    pub(super) coarse_bank_discharge: Vec<f32>,
    /// Coarse cells that are completely submerged inside a wide river channel (`dry_land == 0`).
    /// Kept separate from `ground.buildable` so flat rivers do not pay `cliff_drag = 6.0`.
    pub(super) coarse_submerged: Vec<bool>,
}

impl RegionalSurface {
    /// Builds a bounded planar travel grid and runs the shared habitability model on `region`.
    pub(super) fn build(
        region: &Region,
        params: &PlanetParams,
        sea_ice_share: Option<&Grid<f32>>,
    ) -> Result<Self, EngineError> {
        Self::build_inner(region, params, sea_ice_share, true)
    }

    /// Faster surface build for standalone `Population` layer queries, skipping `nearest_shore`.
    pub(super) fn build_for_population(
        region: &Region,
        params: &PlanetParams,
        sea_ice_share: Option<&Grid<f32>>,
    ) -> Result<Self, EngineError> {
        Self::build_inner(region, params, sea_ice_share, false)
    }

    fn build_inner(
        region: &Region,
        params: &PlanetParams,
        sea_ice_share: Option<&Grid<f32>>,
        compute_shore: bool,
    ) -> Result<Self, EngineError> {
        let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
        let stride = choose_stride(fw, fh);
        let (tw, th) = (fw / stride, fh / stride);
        let cell_m = region.cell_m * stride as f64;
        let projection = region.projection();
        let grid = TravelGrid::planar(tw, th, cell_m, projection);

        let banks = WettedChannelMask::build(region, TravelConfig::default().navigable_m3ps);
        let down = downsample_rasters(region, &banks, tw, th, stride);
        let coarse_borders_nav = banks.coarse_borders_navigable(tw, th, stride);
        let coarse_bank_discharge =
            WettedChannelMask::coarse_bank_discharge(&down.discharge_m3ps, &down.water, tw, th);
        let receiver = receivers_from_river_lines(region, &grid, &down);
        let climate = regional_land_climate(region, &grid, &down, params)?;

        let mut drag = climate.drag.as_slice().to_vec();
        for (c, &cov) in down.cover.iter().enumerate() {
            if cov == Cover::Marsh {
                drag[c] = drag[c].max(MARSH_DRAG);
            }
        }
        let ice_share: Vec<f32> = (0..grid.len())
            .into_par_iter()
            .map(|c| {
                let Some(ice) = sea_ice_share else {
                    return 0.0;
                };
                if !down.water[c] {
                    return 0.0;
                }
                let (lat, lon) = grid.lat_lon_deg(c);
                ice.sample_bilinear(lat, lon)
            })
            .collect();

        let relief_reach_m = REGIONAL_RELIEF_REACH_M.max(2.5 * cell_m);
        let input = PlanarGroundInput {
            grid,
            elevation_m: down.elevation_m,
            water: down.water,
            buildable: down.buildable,
            discharge_m3ps: down.discharge_m3ps,
            receiver,
            drag,
            ice_share,
            relief_reach_m,
        };
        let ground = if compute_shore {
            Ground::from_planar(input)
        } else {
            Ground::from_planar_for_population(input)
        };

        let mut raw_density = habitability::people_per_km2(&ground, &climate);
        let rainfed = climate.rainfed_per_km2.as_slice();
        let mut herding = vec![false; raw_density.len()];
        let mut oasis = vec![false; raw_density.len()];
        for c in 0..raw_density.len() {
            match down.cover[c] {
                Cover::Pan => raw_density[c] = 0.0,
                Cover::Marsh => raw_density[c] *= MARSH_HABITABILITY_SCALE,
                _ => {}
            }
            if !ground.water[c] {
                herding[c] =
                    rainfed[c] > 0.0 && rainfed[c] <= PASTURE_MAX_DENSITY && raw_density[c] < 1.5;
                oasis[c] = rainfed[c] < 1.5 && raw_density[c] >= 4.0;
            }
        }

        Ok(Self {
            stride,
            relief_reach_m,
            ground,
            raw_density,
            mean_slope: down.mean_slope,
            cover: down.cover,
            herding,
            oasis,
            lake_water: down.lake_water,
            sea_water: down.sea_water,
            banks,
            coarse_borders_nav,
            coarse_bank_discharge,
            coarse_submerged: down.submerged,
        })
    }

    /// Maps a fine regional cell `(fx, fy)` to its downsampled travel cell index.
    #[inline]
    pub(super) fn coarse_cell(&self, fx: usize, fy: usize) -> usize {
        let tw = self.ground.grid.geom.w;
        let th = self.ground.grid.geom.h;
        let cx = (fx / self.stride).min(tw - 1);
        let cy = (fy / self.stride).min(th - 1);
        cy * tw + cx
    }
}

/// Picks the smallest power-of-two stride keeping the travel grid within [`MAX_TRAVEL_CELLS`].
const fn choose_stride(w: usize, h: usize) -> usize {
    let mut stride = 1_usize;
    while (w / stride) * (h / stride) > MAX_TRAVEL_CELLS
        && w / (stride * 2) >= 16
        && h / (stride * 2) >= 16
    {
        stride *= 2;
    }
    stride
}

struct Downsampled {
    elevation_m: Vec<f32>,
    discharge_m3ps: Vec<f32>,
    mean_slope: Vec<f32>,
    water: Vec<bool>,
    lake_water: Vec<bool>,
    sea_water: Vec<bool>,
    buildable: Vec<bool>,
    submerged: Vec<bool>,
    cover: Vec<Cover>,
}

struct DownsampledCell {
    elev_m: f32,
    discharge_m3ps: f32,
    mean_slope: f32,
    buildable: bool,
    submerged: bool,
    cover: Cover,
}

fn downsample_cell(
    region: &Region,
    banks: &WettedChannelMask,
    cell: usize,
    tw: usize,
    stride: usize,
    cell_m: f32,
) -> DownsampledCell {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let elev = region.elevation_m.as_slice();
    let cover_raw = region.cover.as_slice();
    let discharge = region.discharge_m3ps.as_slice();
    let (cx, cy) = (cell % tw, cell / tw);
    let (x0, y0) = (cx * stride, cy * stride);
    let (x1, y1) = ((x0 + stride).min(fw), (y0 + stride).min(fh));
    let (mut sum_elev, mut sum_slope) = (0.0_f64, 0.0_f64);
    let mut max_q = 0.0_f32;
    let (mut count, mut land_count, mut water_count, mut dry_land_count, mut dry_buildable) =
        (0_usize, 0_usize, 0_usize, 0_usize, 0_usize);
    let (mut sea_count, mut lake_count, mut marsh_count, mut pan_count, mut buildable_count) =
        (0_usize, 0_usize, 0_usize, 0_usize, 0_usize);
    for fy in y0..y1 {
        let row = fy * fw;
        for fx in x0..x1 {
            let i = row + fx;
            let cov = Cover::from_id(cover_raw[i]).unwrap_or(Cover::Land);
            sum_elev += f64::from(elev[i]);
            max_q = max_q.max(discharge[i]);
            count += 1;
            match cov {
                Cover::Sea => {
                    water_count += 1;
                    sea_count += 1;
                }
                Cover::Lake | Cover::ClosedLake => {
                    water_count += 1;
                    lake_count += 1;
                }
                Cover::Marsh => marsh_count += 1,
                Cover::Pan => pan_count += 1,
                Cover::Land => {
                    land_count += 1;
                    let s = local_slope(elev, fw, fh, fx, fy, cell_m);
                    sum_slope += f64::from(s);
                    if s < CLIFF_SLOPE {
                        buildable_count += 1;
                    }
                    if !banks.is_wetted_idx(i) {
                        dry_land_count += 1;
                        if s < CLIFF_SLOPE {
                            dry_buildable += 1;
                        }
                    }
                }
            }
        }
    }
    let water = 2 * water_count > count;
    let sea = water && sea_count >= lake_count;
    let lake = water && lake_count > sea_count;
    let cover = if sea {
        Cover::Sea
    } else if lake {
        Cover::Lake
    } else if 2 * pan_count >= count {
        Cover::Pan
    } else if 2 * marsh_count >= count {
        Cover::Marsh
    } else {
        Cover::Land
    };
    // Keep `ground.buildable` strictly for terrain (cliffs/water/marsh/pan) so flat wide-river
    // cells do not pay `cliff_drag = 6.0`; track `submerged` separately for placement exclusion.
    let buildable =
        !water && cover == Cover::Land && buildable_count > 0 && 2 * buildable_count >= land_count;
    let submerged =
        land_count > 0 && (dry_land_count == 0 || (dry_buildable == 0 && buildable_count > 0));
    DownsampledCell {
        elev_m: to_f32(sum_elev / count.max(1) as f64),
        discharge_m3ps: if water { 0.0 } else { max_q },
        mean_slope: if land_count > 0 {
            to_f32(sum_slope / land_count as f64)
        } else {
            0.0
        },
        buildable,
        submerged,
        cover,
    }
}

fn downsample_rasters(
    region: &Region,
    banks: &WettedChannelMask,
    tw: usize,
    th: usize,
    stride: usize,
) -> Downsampled {
    let cell_m = to_f32(region.cell_m);
    let cells: Vec<DownsampledCell> = (0..tw * th)
        .into_par_iter()
        .map(|cell| downsample_cell(region, banks, cell, tw, stride, cell_m))
        .collect();
    let n = cells.len();
    let mut out = Downsampled {
        elevation_m: Vec::with_capacity(n),
        discharge_m3ps: Vec::with_capacity(n),
        mean_slope: Vec::with_capacity(n),
        water: Vec::with_capacity(n),
        lake_water: Vec::with_capacity(n),
        sea_water: Vec::with_capacity(n),
        buildable: Vec::with_capacity(n),
        submerged: Vec::with_capacity(n),
        cover: Vec::with_capacity(n),
    };
    for c in cells {
        let is_sea = c.cover == Cover::Sea;
        let is_lake = c.cover == Cover::Lake;
        out.elevation_m.push(c.elev_m);
        out.discharge_m3ps.push(c.discharge_m3ps);
        out.mean_slope.push(c.mean_slope);
        out.water.push(is_sea || is_lake);
        out.lake_water.push(is_lake);
        out.sea_water.push(is_sea);
        out.buildable.push(c.buildable);
        out.submerged.push(c.submerged);
        out.cover.push(c.cover);
    }
    out
}

/// Local terrain slope (`m/m`) at fine regional cell `(fx, fy)`.
pub(super) fn local_slope(
    elev: &[f32],
    w: usize,
    h: usize,
    fx: usize,
    fy: usize,
    cell_m: f32,
) -> f32 {
    let xm = fx.saturating_sub(1);
    let xp = (fx + 1).min(w - 1);
    let ym = fy.saturating_sub(1);
    let yp = (fy + 1).min(h - 1);
    let dx = (elev[fy * w + xp] - elev[fy * w + xm]) / ((xp - xm).max(1) as f32 * cell_m);
    let dy = (elev[yp * w + fx] - elev[ym * w + fx]) / ((yp - ym).max(1) as f32 * cell_m);
    dx.hypot(dy)
}

/// Builds continuous downstream receivers from `region.rivers` polylines on the downsampled
/// planar grid, falling back to [`planar_receivers`] only for land cells not touched by any
/// extracted river line.
///
/// Preserving the true river-line topology prevents meanders, equal-discharge stretches, and
/// downsampled elevation noise from breaking `Ground::linked`, which travel-time valley bonuses,
/// diagonal crossing penalties, riverboats, and confluence/head-of-navigation sites depend on.
fn receivers_from_river_lines(region: &Region, grid: &TravelGrid, down: &Downsampled) -> Vec<u32> {
    let (tw, th) = (grid.geom.w, grid.geom.h);
    let mut receiver =
        planar_receivers(&down.elevation_m, &down.discharge_m3ps, &down.water, tw, th);
    if region.rivers.is_empty() {
        return receiver;
    }
    let cell_m = grid.cell_m().unwrap_or(1_000.0).max(1.0);
    let mut best_q = vec![-1.0_f32; tw * th];
    let mut line_receiver = vec![NO_RECEIVER; tw * th];

    for river in &region.rivers {
        for pair in river.points.windows(2) {
            let (p0, p1) = (pair[0], pair[1]);
            let (e0, n0) = (f64::from(p0[0]), f64::from(p0[1]));
            let (e1, n1) = (f64::from(p1[0]), f64::from(p1[1]));
            let dist_m = (e1 - e0).hypot(n1 - n0);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "step count along a single river segment is non-negative and bounded"
            )]
            let steps = ((dist_m / (0.5 * cell_m)).ceil() as usize).clamp(1, 512);
            let q = p0[2];
            let mut prev = grid.cell_at_map(e0, n0);
            for s in 1..=steps {
                let t = s as f64 / steps as f64;
                let curr = grid.cell_at_map(e0 + (e1 - e0) * t, n0 + (n1 - n0) * t);
                if let (Some(c0), Some(c1)) = (prev, curr)
                    && c0 != c1
                    && !down.water[c0]
                    && down.discharge_m3ps[c0] > 0.0
                {
                    let dx = (c1 % tw).abs_diff(c0 % tw);
                    let dy = (c1 / tw).abs_diff(c0 / tw);
                    if dx <= 1 && dy <= 1 && q > best_q[c0] && line_receiver[c1] != cell_u32(c0) {
                        best_q[c0] = q;
                        line_receiver[c0] = cell_u32(c1);
                    }
                }
                prev = curr;
            }
        }
    }
    for (dst, src) in receiver.iter_mut().zip(line_receiver) {
        if src != NO_RECEIVER {
            *dst = src;
        }
    }
    receiver
}

/// Downstream D8 receiver for each land cell on the downsampled planar grid.
///
/// Prefers neighbouring cells carrying higher river discharge downslope so downsampled river
/// trunks remain continuously linked even across flat floodplains.
fn planar_receivers(
    elevation_m: &[f32],
    discharge_m3ps: &[f32],
    water: &[bool],
    w: usize,
    h: usize,
) -> Vec<u32> {
    (0..w * h)
        .into_par_iter()
        .map(|cell| {
            if water[cell] {
                return NO_RECEIVER;
            }
            let (x, y) = ((cell % w).cast_signed(), (cell / w).cast_signed());
            let here_e = elevation_m[cell];
            let here_q = discharge_m3ps[cell];
            let mut best_water: Option<(f32, usize)> = None;
            let mut best_river: Option<(f32, usize)> = None;
            let mut best_drop: Option<(f32, usize)> = None;
            for &(dx, dy) in &D8_OFFSETS {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w.cast_signed() || ny >= h.cast_signed() {
                    continue;
                }
                let to = ny.cast_unsigned() * w + nx.cast_unsigned();
                if water[to] {
                    let drop = here_e - elevation_m[to];
                    if best_water.is_none_or(|(b, _)| drop > b) {
                        best_water = Some((drop, to));
                    }
                    continue;
                }
                let q = discharge_m3ps[to];
                let e = elevation_m[to];
                if here_q >= 5.0
                    && q > here_q
                    && e <= here_e + 15.0
                    && best_river.is_none_or(|(bq, _)| q > bq)
                {
                    best_river = Some((q, to));
                }
                let dist = if dx != 0 && dy != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                };
                let slope = (here_e - e) / dist;
                if slope > 0.0 && best_drop.is_none_or(|(bs, _)| slope > bs) {
                    best_drop = Some((slope, to));
                }
            }
            best_water
                .or(best_river)
                .or(best_drop)
                .map_or(NO_RECEIVER, |(_, to)| cell_u32(to))
        })
        .collect()
}

/// Evaluates the shared 12-month [`habitability::summarize`] pass over the regional travel grid.
fn regional_land_climate(
    region: &Region,
    grid: &TravelGrid,
    down: &Downsampled,
    params: &PlanetParams,
) -> Result<LandClimate, EngineError> {
    let (tw, th) = (grid.geom.w, grid.geom.h);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let stride = (fw / tw).max(1);
    let dec_by_month: [f64; MONTHS_PER_YEAR] =
        std::array::from_fn(|m| solar_declination_rad(m, params.axial_tilt_deg, 0.0));
    let soil_params = SoilBucketParams::default();

    let summarized: Vec<[f32; 5]> = (0..tw * th)
        .into_par_iter()
        .map(|cell| {
            if down.water[cell] {
                return [0.0, 0.0, 0.0, 1.0, 0.0];
            }
            let (cx, cy) = (cell % tw, cell / tw);
            let fx = (cx * stride + stride / 2).min(fw - 1);
            let fy = (cy * stride + stride / 2).min(fh - 1);
            let (temps, precips) = region.months_at(fx, fy);
            let (lat_deg, _) = grid.lat_lon_deg(cell);
            let lat_rad = lat_deg.to_radians();
            let pet: [f64; MONTHS_PER_YEAR] = std::array::from_fn(|m| {
                let re = extraterrestrial_radiation_mj_m2_day(lat_rad, dec_by_month[m]);
                oudin_pet_month_mm(f64::from(temps[m]), re)
            });
            let mut storage_mm = 0.5 * soil_params.soil_capacity_mm;
            for _ in 0..BUCKET_SPINUP_YEARS {
                for m in 0..MONTHS_PER_YEAR {
                    let _ = step_soil_bucket_with_evap(
                        &mut storage_mm,
                        f64::from(precips[m]).max(0.0),
                        pet[m],
                        soil_params,
                    );
                }
            }
            let mut months = [LandMonth::default(); MONTHS_PER_YEAR];
            for m in 0..MONTHS_PER_YEAR {
                let precip_mm = f64::from(precips[m]).max(0.0);
                let (_, evap_mm) =
                    step_soil_bucket_with_evap(&mut storage_mm, precip_mm, pet[m], soil_params);
                months[m] = LandMonth {
                    temp_c: temps[m],
                    precip_mm,
                    pet_mm: pet[m],
                    evap_mm,
                };
            }
            habitability::summarize(&months)
        })
        .collect();

    let extract = |idx: usize| -> Result<Grid<f32>, EngineError> {
        Grid::from_par_fn(tw, th, |x, y| summarized[y * tw + x][idx])
    };
    Ok(LandClimate {
        rainfed_per_km2: extract(0)?,
        floodplain_per_km2: extract(1)?,
        thirst_mm: extract(2)?,
        drag: extract(3)?,
        fishing_warmth: extract(4)?,
    })
}
