//! User-facing controls and the archetypes that preset them.

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::params::BoundedParam;

use super::sphere::Rotation;

/// Everything that determines a tectonic layout.
///
/// An archetype is only a set of these values ([`Archetype::params`]); the generator never
/// branches on which archetype was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TectonicParams {
    /// Seed for plates, crust pieces, and their history.
    pub layout_seed: u64,
    /// Seed for coastline and crust-thickness detail; changing it keeps the layout.
    pub detail_seed: u64,
    /// Target share of the surface below sea level.
    pub ocean_fraction: f32,
    /// Number of continents the assembled crust breaks into.
    pub continent_count: u32,
    /// Number of ancient crust blocks the assembled crust is built from.
    pub craton_count: u32,
    /// Number of small slivers torn off during breakup.
    pub microcontinent_count: u32,
    /// How far continents drift apart after breakup (`deg` of arc).
    pub drift_deg: f32,
    /// Number of continents driven back into a neighbour after drifting.
    pub collision_count: u32,
    /// Number of old sutures inside continents that are pulling apart today.
    pub interior_rift_count: u32,
    /// Number of plates that carry no continent.
    pub ocean_plate_count: u32,
    /// Number of mantle hotspots leaving volcanic chains.
    pub hotspot_count: u32,
    /// Plate speed (`0.0` = sluggish, `1.0` = vigorous).
    pub tectonic_activity: f32,
    /// Coastline intricacy (`0.0` = smooth, `1.0` = ragged with many islands).
    pub coastline_detail: f32,
    /// Width of quiet continental margins (`0.0` = narrow, `1.0` = broad shallow seas).
    pub shelf_width: f32,
    /// Tilts the finished globe away from its generated pole (`deg`).
    pub globe_tilt_deg: f32,
    /// Longitude towards which the globe is tilted (`deg`).
    pub globe_tilt_lon_deg: f32,
}

impl Default for TectonicParams {
    fn default() -> Self {
        Archetype::EarthLike.params()
    }
}

impl TectonicParams {
    /// Largest supported [`Self::craton_count`].
    pub(super) const MAX_CRATONS: u32 = 28;
    const MIN_OCEAN_FRACTION: f32 = 0.40;
    const MAX_OCEAN_FRACTION: f32 = 0.92;

    /// Nearest supported [`Self::ocean_fraction`].
    pub(super) const fn clamp_ocean_fraction(share: f32) -> f32 {
        share.clamp(Self::MIN_OCEAN_FRACTION, Self::MAX_OCEAN_FRACTION)
    }

    /// Rotation from the frame plates are generated in to the finished globe.
    pub(super) fn globe_rotation(&self) -> Rotation {
        let axis = f64::from(self.globe_tilt_lon_deg + 90.0).to_radians();
        Rotation::about(
            [axis.cos(), axis.sin(), 0.0],
            f64::from(self.globe_tilt_deg).to_radians(),
        )
    }

    /// Every bounded control with its supported range, in declaration order.
    #[must_use]
    pub fn bounded_fields(&self) -> [BoundedParam; 14] {
        // Destructured so that adding a field without bounds fails to compile.
        let Self {
            layout_seed: _,
            detail_seed: _,
            ocean_fraction,
            continent_count,
            craton_count,
            microcontinent_count,
            drift_deg,
            collision_count,
            interior_rift_count,
            ocean_plate_count,
            hotspot_count,
            tectonic_activity,
            coastline_detail,
            shelf_width,
            globe_tilt_deg,
            globe_tilt_lon_deg,
        } = *self;
        let param = |name, value, min, max| BoundedParam {
            name,
            value,
            min,
            max,
        };
        let count = |name, value: u32, min, max| param(name, value as f32, min, max);
        [
            param(
                "ocean_fraction",
                ocean_fraction,
                Self::MIN_OCEAN_FRACTION,
                Self::MAX_OCEAN_FRACTION,
            ),
            count("continent_count", continent_count, 1.0, 8.0),
            count("craton_count", craton_count, 8.0, Self::MAX_CRATONS as f32),
            count("microcontinent_count", microcontinent_count, 0.0, 12.0),
            param("drift_deg", drift_deg, 0.0, 90.0),
            count("collision_count", collision_count, 0.0, 6.0),
            count("interior_rift_count", interior_rift_count, 0.0, 6.0),
            count("ocean_plate_count", ocean_plate_count, 1.0, 10.0),
            count("hotspot_count", hotspot_count, 0.0, 24.0),
            param("tectonic_activity", tectonic_activity, 0.0, 1.0),
            param("coastline_detail", coastline_detail, 0.0, 1.0),
            param("shelf_width", shelf_width, 0.0, 1.0),
            param("globe_tilt_deg", globe_tilt_deg, 0.0, 180.0),
            param("globe_tilt_lon_deg", globe_tilt_lon_deg, -180.0, 180.0),
        ]
    }

    /// Validates that every control is finite and within its supported range.
    pub fn validate(&self) -> Result<(), EngineError> {
        self.bounded_fields()
            .into_iter()
            .try_for_each(BoundedParam::check)
    }
}

/// Stages of the supercontinent cycle offered as starting points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Archetype {
    /// Separate continents with a few collisions under way, as on Earth today.
    EarthLike,
    /// One landmass with worn interior ranges and active outer coasts.
    Assembled,
    /// Young narrow seas between pieces whose coasts still match.
    BreakingUp,
    /// Several separate continents with quiet and active margins and no collisions.
    Dispersed,
    /// Continents meeting again around shrinking seas.
    Colliding,
    /// Little continental crust; island arcs and hotspot chains.
    Oceanic,
}

impl Archetype {
    /// All archetypes: the default, then the stages of the supercontinent cycle.
    pub const ALL: [Self; 6] = [
        Self::EarthLike,
        Self::Assembled,
        Self::BreakingUp,
        Self::Dispersed,
        Self::Colliding,
        Self::Oceanic,
    ];

    /// Stable `snake_case` identifier.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::EarthLike => "earth_like",
            Self::Assembled => "assembled",
            Self::BreakingUp => "breaking_up",
            Self::Dispersed => "dispersed",
            Self::Colliding => "colliding",
            Self::Oceanic => "oceanic",
        }
    }

    /// The controls this archetype stands for.
    #[must_use]
    pub const fn params(self) -> TectonicParams {
        let dispersed = TectonicParams {
            layout_seed: 1,
            detail_seed: 1,
            ocean_fraction: 0.70,
            continent_count: 6,
            craton_count: 22,
            microcontinent_count: 4,
            drift_deg: 55.0,
            collision_count: 0,
            interior_rift_count: 2,
            ocean_plate_count: 4,
            hotspot_count: 7,
            tectonic_activity: 0.5,
            coastline_detail: 0.5,
            shelf_width: 0.4,
            globe_tilt_deg: 0.0,
            globe_tilt_lon_deg: 0.0,
        };
        match self {
            Self::Assembled => TectonicParams {
                continent_count: 1,
                microcontinent_count: 3,
                drift_deg: 12.0,
                ocean_plate_count: 5,
                ..dispersed
            },
            Self::BreakingUp => TectonicParams {
                continent_count: 5,
                microcontinent_count: 3,
                drift_deg: 14.0,
                interior_rift_count: 3,
                ..dispersed
            },
            Self::Dispersed => dispersed,
            Self::EarthLike => TectonicParams {
                ocean_fraction: 0.71,
                drift_deg: 40.0,
                collision_count: 3,
                ..dispersed
            },
            Self::Colliding => TectonicParams {
                ocean_fraction: 0.64,
                drift_deg: 40.0,
                collision_count: 4,
                interior_rift_count: 0,
                ..dispersed
            },
            Self::Oceanic => TectonicParams {
                ocean_fraction: 0.88,
                continent_count: 5,
                craton_count: 14,
                microcontinent_count: 9,
                drift_deg: 70.0,
                interior_rift_count: 0,
                ocean_plate_count: 7,
                hotspot_count: 14,
                ..dispersed
            },
        }
    }
}
