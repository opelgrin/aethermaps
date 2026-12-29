//! Crust thickness and geological provinces at a point.

use serde::{Deserialize, Serialize};

use crate::math::{smoothstep, softplus_pos};
use crate::noise::SphericalNoise;

use super::boundaries::Influence;
use super::crust::{ALL_OCTAVES, quiet_margin_rad};
use super::layout::{PlateLayout, Warping};
use super::params::TectonicParams;
use super::random::{Fractal, NO_BAND_LIMIT_RAD, salts};
use super::sphere::{Vec3, angle, km_to_rad};

/// Oceanic crust thickness (`km`).
pub(super) const OCEANIC_CRUST_KM: f64 = 7.0;
/// Crust of a flat, sediment-covered continental interior (`km`).
const PLATFORM_CRUST_KM: f64 = 34.0;
/// Crust where the steep continental slope gives way to the gently inclined shelf (`km`).
const SHELF_BREAK_CRUST_KM: f64 = 28.5;
/// Extra thickness of bare ancient shields (`km`).
const SHIELD_KM: f64 = 2.2;
/// Unevenness of inland crust that nothing disturbed since the shields formed, relative to worked
/// crust. Such crust has cooled and lies under level sediment.
const UNDISTURBED_UNEVENNESS: f64 = 0.35;
/// Broad upwarp or sag from which crust counts as fully worked (`km`).
const FULL_WARP_KM: f64 = 4.0;
/// Thickness added by a mature arc (`km`).
const ARC_KM: f64 = 19.0;
/// Thickness added by a single large volcano (`km`).
const VOLCANO_KM: f64 = 27.0;
/// Thickness (`km`) beyond which the root of volcanic crust turns denser than the mantle and starts to
/// sink away, so island arcs stay thinner than continents (Jull & Kelemen 2001).
const DENSE_ROOT_KM: f64 = 30.0;
/// Share of any further thickening that is lost with the root.
const ROOT_LOSS: f64 = 0.75;
/// Thickness range over which the loss sets in (`km`).
const ROOT_SOFTNESS_KM: f64 = 1.5;
/// Thickness added where continents press together (`km`).
const COLLISION_KM: f64 = 20.0;
/// Thickness added behind a collision (`km`).
const PLATEAU_KM: f64 = 13.0;
/// Crust-equivalent of the downward bend in front of a range (`km`).
const FORELAND_KM: f64 = 2.6;
/// Thickness added by a hotspot swell (`km`).
const SWELL_KM: f64 = 1.6;
/// Thinning along the axis of an active continental rift (`km`).
const RIFT_KM: f64 = 2.0;
/// Uplift of rift shoulders (`km`).
const RIFT_SHOULDER_KM: f64 = 4.5;
/// Distance over which crust thins towards the edge of an active margin (`km`).
const ACTIVE_TAPER_KM: f64 = 150.0;
/// Half-width of an old mountain belt (`rad`).
const SUTURE_REACH_RAD: f64 = km_to_rad(420.0);
/// Half-width of a rift valley (`rad`).
const RIFT_REACH_RAD: f64 = km_to_rad(115.0);
/// Depth of a fully developed trench below the surrounding floor (`m`).
const TRENCH_M: f64 = 4_200.0;
/// Depth of a sheared trough along a sliding boundary at sea (`m`).
const FRACTURE_ZONE_M: f64 = 900.0;
/// Thinning along a sliding boundary on land (`km`).
const FAULT_VALLEY_KM: f64 = 3.0;
/// Share of present mountain crust that is still being added while the relief forms.
const GROWING_SHARE: f64 = 0.6;

/// How easily a range slides forward over flat platform crust (`0.0..=1.0`).
const PLATFORM_SOFTNESS: f64 = 0.45;
/// Softness added by a deep basin: thick sediment lets the crust above it slide far.
const BASIN_SOFTNESS: f64 = 0.55;
/// Sag at which a basin is full of soft sediment (`km`).
const SOFT_BASIN_KM: f64 = 3.0;
/// Softness added by the sediment piled up along a continental edge.
const MARGIN_SOFTNESS: f64 = 0.4;
/// Softness lost where cold, rigid shield lies bare.
const SHIELD_STIFFNESS: f64 = 0.75;

/// Widest quiet continental edge, relative to the mean one.
const WIDEST_SHELF: f64 = 2.0;

/// Upper bound on the blocks of one fragment.
pub(super) const MAX_BLOCKS: usize = 96;
const _: () = assert!(MAX_BLOCKS >= TectonicParams::MAX_CRATONS as usize);

/// Geological province: the broad character of the crust at a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Province {
    /// Deep ocean floor.
    OceanFloor,
    /// Thinned continental edge: coastal plain, shelf, and slope.
    ContinentalMargin,
    /// Bare, low, ancient crust.
    Shield,
    /// Flat interior plain on sediment-covered old crust.
    Platform,
    /// Broad sag filled with sediment.
    Basin,
    /// Worn mountain belt along an old suture.
    AncientRange,
    /// Broad interior upland.
    Highland,
    /// Active continental rift.
    RiftValley,
    /// Mountain belt forming today.
    YoungRange,
    /// High interior behind a collision.
    Plateau,
    /// Lowland in front of a young range.
    ForelandBasin,
    /// Island arc or hotspot volcano.
    Volcanic,
}

impl Province {
    /// All provinces in discriminant order.
    pub const ALL: [Self; 12] = [
        Self::OceanFloor,
        Self::ContinentalMargin,
        Self::Shield,
        Self::Platform,
        Self::Basin,
        Self::AncientRange,
        Self::Highland,
        Self::RiftValley,
        Self::YoungRange,
        Self::Plateau,
        Self::ForelandBasin,
        Self::Volcanic,
    ];

    /// Human-readable name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::OceanFloor => "Ocean floor",
            Self::ContinentalMargin => "Continental margin",
            Self::Shield => "Ancient shield",
            Self::Platform => "Interior plain",
            Self::Basin => "Sedimentary basin",
            Self::AncientRange => "Ancient range",
            Self::Highland => "Highland",
            Self::RiftValley => "Rift valley",
            Self::YoungRange => "Young range",
            Self::Plateau => "Plateau",
            Self::ForelandBasin => "Foreland lowland",
            Self::Volcanic => "Volcanic islands",
        }
    }
}

/// Crust properties at one point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrustSample {
    /// Crust thickness (`km`).
    pub thickness_km: f64,
    /// Part of the thickness that plates are still building today (`km`).
    pub growing_km: f64,
    /// Height of the sea floor relative to old, undisturbed floor (`m`); fades out on continents.
    pub seabed_offset_m: f64,
    /// Province.
    pub province: Province,
    /// Resistance to erosion (`0.0` = loose sediment, `1.0` = hard shield rock).
    pub rock_strength: f64,
}

/// Continental interior as left by its history, before present plate boundaries act on it.
#[derive(Debug, Clone, Copy, Default)]
struct Interior {
    thickness_km: f64,
    shield: f64,
    ancient: f64,
    rift: f64,
    sag: f64,
    upland: f64,
}

impl Interior {
    /// Natural unevenness of the crust, `1.0` where belts, rifts, or warping worked all of it.
    fn unevenness(&self) -> f64 {
        let warped = (self.upland + self.sag) / FULL_WARP_KM;
        let worked = (self.ancient + self.rift + warped).min(1.0);
        UNDISTURBED_UNEVENNESS + (1.0 - UNDISTURBED_UNEVENNESS) * worked
    }
}

/// `1.0` at zero distance, smoothly reaching `0.0` at `reach`.
fn bump(distance: f64, reach: f64) -> f64 {
    let s = 1.0 - (distance / reach).powi(2);
    if s > 0.0 { s * s } else { 0.0 }
}

impl Warping {
    /// Change of the crust (`km`) at `q`, a warped point in the assembled frame.
    pub(super) fn change_km(&self, q: Vec3) -> f64 {
        self.thickness_km * bump(angle(q, self.center), self.reach_rad)
    }
}

/// Composes crust thickness from history, plate boundaries, and natural irregularity.
#[derive(Debug, Clone)]
pub(super) struct CrustColumn {
    /// Blocks of each fragment, by index into the layout.
    members: Vec<Vec<usize>>,
    /// Sutures of each fragment as `(position in members, position in members, suture index)`.
    joins: Vec<Vec<(usize, usize, usize)>>,
    /// Interior warpings of each fragment, by index into `layout.warpings`.
    warpings: Vec<Vec<usize>>,
    irregularity: Fractal,
    irregularity_km: f64,
    shelf_variation: Fractal,
    quiet_taper_rad: f64,
}

impl CrustColumn {
    pub(super) fn new(layout: &PlateLayout) -> Self {
        let members: Vec<Vec<usize>> = (0..layout.fragments.len())
            .map(|f| {
                (0..layout.cratons.len())
                    .filter(|&c| layout.cratons[c].fragment == f)
                    .collect()
            })
            .collect();
        let joins = members
            .iter()
            .map(|own| {
                let position = |c: usize| own.iter().position(|&m| m == c);
                layout
                    .sutures
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        Some((position(s.cratons[0])?, position(s.cratons[1])?, i))
                    })
                    .collect()
            })
            .collect();
        let mut warpings = vec![Vec::new(); layout.fragments.len()];
        for (i, w) in layout.warpings.iter().enumerate() {
            if let Some(list) = warpings.get_mut(w.fragment) {
                list.push(i);
            }
        }
        let params = &layout.params;
        let detail = f64::from(params.coastline_detail);
        Self {
            members,
            joins,
            warpings,
            irregularity: Fractal {
                noise: SphericalNoise::new(
                    params.detail_seed.wrapping_add(salts::CRUST_IRREGULARITY),
                ),
                wavelength_rad: 0.42,
                gain: 0.52 + 0.16 * detail,
            },
            irregularity_km: 5.0 + 3.0 * detail,
            shelf_variation: Fractal {
                noise: SphericalNoise::new(params.layout_seed.wrapping_add(salts::SHELF_VARIATION)),
                wavelength_rad: 0.38,
                gain: 0.5,
            },
            quiet_taper_rad: quiet_margin_rad(f64::from(params.shelf_width)),
        }
    }

    /// Distance (`rad`) from a coast beyond which crust has its full thickness everywhere.
    pub(super) fn widest_margin_rad(&self) -> f64 {
        WIDEST_SHELF * self.quiet_taper_rad
    }

    /// Thickness irregularity (`km`) in whichever frame `p` is given.
    fn irregularity_km(&self, p: Vec3, min_wavelength_rad: f64) -> f64 {
        self.irregularity_km
            * self
                .irregularity
                .sample(p, 0, ALL_OCTAVES, min_wavelength_rad)
    }

    /// Continental crust `margin_rad` inside the edge of `fragment` at pre-drift position `q`,
    /// given the precomputed rim distances (`own_rims`) of `fragment`'s cratons.
    #[expect(
        clippy::too_many_arguments,
        reason = "hot per-pixel continental column kernel"
    )]
    pub(super) fn continental(
        &self,
        layout: &PlateLayout,
        fragment: usize,
        q: Vec3,
        own_rims: &[f64],
        margin_rad: f64,
        active_margin: f64,
        min_wavelength_rad: f64,
    ) -> Column {
        let interior = self.interior(layout, fragment, q, own_rims);
        let irregularity_km = self.irregularity_km(q, min_wavelength_rad);
        let active = active_margin / (active_margin + 0.35);
        // Shelves widen and pinch out along the same coast.
        let width = (0.95 + 2.2 * self.shelf_variation.sample(q, 0, 2, NO_BAND_LIMIT_RAD))
            .clamp(0.3, WIDEST_SHELF);
        let quiet = self.quiet_taper_rad * width;
        let taper = quiet + (km_to_rad(ACTIVE_TAPER_KM).min(quiet) - quiet) * active;
        let s = margin_rad / taper;
        let slope = smoothstep(0.0, 0.28, s);
        let shelf = smoothstep(0.12, 1.0, s);
        // Margins were stretched and broken when the ocean opened, so only inland crust is calm.
        let unevenness = 1.0 - shelf * (1.0 - interior.unevenness());
        let thickness_km = OCEANIC_CRUST_KM
            + (SHELF_BREAK_CRUST_KM - OCEANIC_CRUST_KM) * slope
            + (interior.thickness_km - SHELF_BREAK_CRUST_KM) * shelf
            + irregularity_km * unevenness * slope * (1.0 - 0.35 * shelf);
        Column {
            thickness_km,
            continental: slope,
            inland: shelf,
            interior,
        }
    }

    fn interior(&self, layout: &PlateLayout, fragment: usize, q: Vec3, rims: &[f64]) -> Interior {
        let own = &self.members[fragment];
        if own.is_empty() {
            return Interior {
                thickness_km: PLATFORM_CRUST_KM,
                ..Interior::default()
            };
        }
        let mut nearest = (f64::INFINITY, own[0]);
        let mut second = f64::INFINITY;
        for (&rim, &c) in rims.iter().zip(own) {
            if rim < nearest.0 {
                second = nearest.0;
                nearest = (rim, c);
            } else {
                second = second.min(rim);
            }
        }
        let host = &layout.cratons[nearest.1];
        let mut out = Interior {
            // Shields crop out in the heart of a block and dip under sediment towards its rim and
            // towards the line where the neighbouring block takes over.
            shield: host.shield
                * smoothstep(0.05, 0.5, -nearest.0 / host.radius_rad)
                * smoothstep(0.0, 0.06, second - nearest.0),
            thickness_km: PLATFORM_CRUST_KM,
            ..Interior::default()
        };
        let mut painted_root_km = 0.0_f64;
        for &(a, b, index) in &self.joins[fragment] {
            let (Some(&rim_a), Some(&rim_b)) = (rims.get(a), rims.get(b)) else {
                continue;
            };
            let suture = &layout.sutures[index];
            // Belts fade out where a third block comes between the two that built them.
            let between = 1.0 - smoothstep(0.0, 0.07, rim_a.min(rim_b) - nearest.0);
            let across = 0.5 * (rim_a - rim_b);
            let belt = between * bump(across, SUTURE_REACH_RAD);
            if belt <= 0.0 {
                continue;
            }
            if host.standalone {
                // Blocks of a painted continent meet in rows, where belts would pile up.
                painted_root_km = painted_root_km.max(suture.root_km * belt);
                continue;
            }
            let worn = belt * (1.0 - suture.opening);
            let axis = between * bump(across, RIFT_REACH_RAD) * suture.opening;
            out.thickness_km += suture.root_km * worn + RIFT_SHOULDER_KM * belt * suture.opening
                - (RIFT_KM + RIFT_SHOULDER_KM) * axis;
            out.ancient += worn * suture.root_km / 6.0;
            out.rift += axis;
        }
        out.thickness_km += painted_root_km;
        out.ancient += painted_root_km / 6.0;
        for &index in &self.warpings[fragment] {
            let change = layout.warpings[index].change_km(q);
            out.thickness_km += change;
            out.sag += (-change).max(0.0);
            out.upland += change.max(0.0);
        }
        out.thickness_km += SHIELD_KM * out.shield;
        out
    }

    /// Adds the work of present plate boundaries and hotspots to the thickest column at `p`.
    pub(super) fn finish(
        &self,
        column: &Column,
        effect: &Influence,
        floor_lift_m: f64,
        p: Vec3,
        min_wavelength_rad: f64,
    ) -> CrustSample {
        let c = column.continental;
        let volcano = 1.0 - (-effect.volcano).exp();
        let arc = 1.0 - (-effect.arc).exp();
        let volcanic_km = ARC_KM * arc + VOLCANO_KM * volcano * (1.0 - 0.8 * c);
        // Volcanic crust gets the same natural irregularity as continents, in proportion.
        let ragged = if c < 1.0 && volcanic_km > 0.0 {
            self.irregularity_km(p, min_wavelength_rad)
                * 1.6
                * (1.0 - c)
                * (volcanic_km / 14.0).min(1.0)
        } else {
            0.0
        };
        let collision = 1.0 - (-1.3 * effect.collision).exp();
        let plateau = 1.0 - (-effect.plateau).exp();
        let trench = 1.0 - (-effect.trench).exp();
        let fault = 1.0 - (-effect.fault).exp();
        let foreland = (1.0 - (-effect.foreland).exp()) * column.inland;
        let thickness_km = column.thickness_km
            + volcanic_km
            + ragged
            + SWELL_KM * effect.swell
            + (COLLISION_KM * collision + PLATEAU_KM * plateau) * c
            - FORELAND_KM * foreland
            - FAULT_VALLEY_KM * fault * c;
        let lost_root_km = ROOT_LOSS * softplus_pos(thickness_km - DENSE_ROOT_KM, ROOT_SOFTNESS_KM);
        let thickness_km = thickness_km - lost_root_km * (1.0 - c);
        let growing_km =
            GROWING_SHARE * c * (ARC_KM * arc + COLLISION_KM * collision + PLATEAU_KM * plateau);
        let seabed_offset_m =
            (floor_lift_m - TRENCH_M * trench - FRACTURE_ZONE_M * fault) * (1.0 - c);
        let interior = &column.interior;
        let province = classify(column, effect, [arc, volcano, collision, plateau, foreland]);
        CrustSample {
            thickness_km: thickness_km.max(0.5 * OCEANIC_CRUST_KM),
            growing_km,
            seabed_offset_m,
            province,
            rock_strength: (0.55 + 0.4 * interior.shield + 0.25 * interior.ancient.min(1.0)
                - 0.12 * interior.sag
                - 0.25 * foreland)
                .clamp(0.1, 1.0),
        }
    }
}

/// Continental crust at a point before present boundaries act.
#[derive(Debug, Clone, Copy)]
pub(super) struct Column {
    pub(super) thickness_km: f64,
    /// `0.0` at the crust edge, `1.0` above the continental slope.
    continental: f64,
    /// `0.0` at the shelf break, `1.0` in the interior.
    inland: f64,
    interior: Interior,
}

impl Column {
    /// Plain ocean floor.
    pub(super) fn ocean() -> Self {
        Self {
            thickness_km: OCEANIC_CRUST_KM,
            continental: 0.0,
            inland: 0.0,
            interior: Interior::default(),
        }
    }

    pub(super) const fn continental(&self) -> f64 {
        self.continental
    }

    /// How easily a range slides forward over this crust: `0.0` = bare shield that grips it,
    /// `1.0` = thick, weak sediment.
    pub(super) fn softness(&self) -> f64 {
        let basin = (self.interior.sag / SOFT_BASIN_KM).min(1.0);
        (PLATFORM_SOFTNESS + BASIN_SOFTNESS * basin + MARGIN_SOFTNESS * (1.0 - self.inland)
            - SHIELD_STIFFNESS * self.interior.shield)
            .clamp(0.0, 1.0)
    }

    /// Combines overlapping crust. The thicker column decides the history, while every quantity
    /// that shapes the thickness is the larger of the two and so has no step where they swap.
    pub(super) const fn stacked_with(self, other: Self) -> Self {
        let interior = if other.thickness_km > self.thickness_km {
            other.interior
        } else {
            self.interior
        };
        Self {
            thickness_km: self.thickness_km.max(other.thickness_km),
            continental: self.continental.max(other.continental),
            inland: self.inland.max(other.inland),
            interior,
        }
    }
}

/// Names the strongest influence at a point. Labels and rock strength may step where one piece of
/// crust meets another; thickness never does.
fn classify(
    column: &Column,
    effect: &Influence,
    [arc, volcano, collision, plateau, foreland]: [f64; 5],
) -> Province {
    const CONTINENTAL_CUTOFF: f64 = 0.5;
    const OCEANIC_VOLCANIC_CUTOFF: f64 = 0.3;
    const OCEANIC_MARGIN_CUTOFF: f64 = 0.02;
    const INLAND_PROVINCE_CUTOFF: f64 = 0.45;
    const INLAND_PLATFORM_CUTOFF: f64 = 0.6;
    const YOUNG_RANGE_THRESHOLD: f64 = 0.33;
    const PLATEAU_THRESHOLD: f64 = 0.38;
    const RIFT_THRESHOLD: f64 = 0.25;
    const FORELAND_THRESHOLD: f64 = 0.38;
    const ANCIENT_RANGE_THRESHOLD: f64 = 0.32;
    const UPLAND_THRESHOLD_KM: f64 = 1.6;
    const BASIN_THRESHOLD_KM: f64 = 1.3;
    const SWELL_HIGHLAND_WEIGHT: f64 = 0.6;
    const SWELL_THRESHOLD: f64 = 0.4;
    const SHIELD_THRESHOLD: f64 = 0.45;

    let interior = &column.interior;
    if column.continental < CONTINENTAL_CUTOFF {
        return if arc.max(volcano) > OCEANIC_VOLCANIC_CUTOFF {
            Province::Volcanic
        } else if column.continental > OCEANIC_MARGIN_CUTOFF {
            Province::ContinentalMargin
        } else {
            Province::OceanFloor
        };
    }
    let ranked = [
        (
            arc.max(collision) / YOUNG_RANGE_THRESHOLD,
            Province::YoungRange,
        ),
        (plateau / PLATEAU_THRESHOLD, Province::Plateau),
        (interior.rift / RIFT_THRESHOLD, Province::RiftValley),
        (foreland / FORELAND_THRESHOLD, Province::ForelandBasin),
        (
            interior.ancient / ANCIENT_RANGE_THRESHOLD,
            Province::AncientRange,
        ),
        (interior.upland / UPLAND_THRESHOLD_KM, Province::Highland),
        (interior.sag / BASIN_THRESHOLD_KM, Province::Basin),
        (
            SWELL_HIGHLAND_WEIGHT * effect.swell / SWELL_THRESHOLD,
            Province::Highland,
        ),
        (interior.shield / SHIELD_THRESHOLD, Province::Shield),
    ];
    let strongest = ranked.iter().find(|&&(score, _)| score >= 1.0);
    if let Some(&(_, province)) = strongest
        && (column.inland > INLAND_PROVINCE_CUTOFF || province == Province::YoungRange)
    {
        return province;
    }
    if column.inland < INLAND_PLATFORM_CUTOFF {
        Province::ContinentalMargin
    } else {
        Province::Platform
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sediment_softens_crust_and_shields_stiffen_it() {
        let softness = |shield: f64, sag: f64, inland: f64| {
            let interior = Interior {
                shield,
                sag,
                ..Interior::default()
            };
            Column {
                continental: 1.0,
                inland,
                interior,
                ..Column::ocean()
            }
            .softness()
        };
        let platform = softness(0.0, 0.0, 1.0);
        assert!(softness(1.0, 0.0, 1.0) < platform);
        assert!(softness(0.0, 3.0, 1.0) > platform);
        assert!(softness(0.0, 0.0, 0.0) > platform);
    }
}
