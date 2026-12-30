//! The regional map that is open beside the world.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::classification::{Biome, KoppenClass};
use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes, wrap_lon_deg};
use crate::params::BoundedParam;
use crate::regional::{
    Cover, DEFAULT_REGION_KM, MAX_REGION_KM, MIN_REGION_KM, Region, RegionDetail, RegionFrame,
    RegionSettings, RegionSnapshot, WorldClimate,
};

use super::WorldState;
use super::types::{CellClimateReport, LayerId, WorldMeta};
use super::wire::{encode_f32_wire, encode_u8_wire};

/// Name of a region that the user left unnamed.
const DEFAULT_NAME: &str = "Regional Map";

/// A region to be created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionSpec {
    /// Name shown to the user.
    pub name: String,
    #[serde(flatten)]
    pub frame: RegionFrame,
    /// Working-cell budget that determines the cell size.
    #[serde(default)]
    pub detail: RegionDetail,
    #[serde(flatten)]
    pub settings: RegionSettings,
}

impl RegionSpec {
    /// Controls with a default and bounds of their own.
    #[must_use]
    pub fn bounded_fields() -> [BoundedParam; 3] {
        let side = |name, value| BoundedParam {
            name,
            value,
            min: MIN_REGION_KM,
            max: MAX_REGION_KM,
        };
        let [ruggedness] = RegionSettings::default().bounded_fields();
        [
            side("width_km", DEFAULT_REGION_KM.0),
            side("height_km", DEFAULT_REGION_KM.1),
            ruggedness,
        ]
    }
}

/// What the user interface needs to know about a finished region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionMeta {
    #[serde(flatten)]
    pub spec: RegionSpec,
    /// Counts finished regions, to tell them apart.
    pub revision: u64,
    /// Cell size (`m`).
    pub cell_m: f64,
    /// Columns of its rasters.
    pub width: usize,
    /// Rows of its rasters.
    pub height: usize,
}

/// Progress of a region being made.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RegionProgress {
    /// Finished share of the work (`0.0..=1.0`).
    pub fraction: f64,
}

/// A finished region with its name and settings.
#[derive(Debug)]
pub struct RegionMap {
    meta: RegionMeta,
    region: Region,
}

impl RegionMap {
    /// Layers that regions have.
    pub const LAYERS: [LayerId; 6] = [
        LayerId::Elevation,
        LayerId::Biome,
        LayerId::Koppen,
        LayerId::Temperature,
        LayerId::Precipitation,
        LayerId::Discharge,
    ];

    pub(crate) fn new(mut spec: RegionSpec, region: Region, revision: u64) -> Self {
        spec.name = match spec.name.trim() {
            "" => DEFAULT_NAME.to_string(),
            name => name.to_string(),
        };
        Self {
            meta: RegionMeta {
                spec,
                revision,
                cell_m: region.cell_m,
                width: region.elevation_m.width(),
                height: region.elevation_m.height(),
            },
            region,
        }
    }

    #[must_use]
    pub const fn meta(&self) -> &RegionMeta {
        &self.meta
    }

    /// Encodes a layer like [`WorldState::layer_wire_bytes`]. Rasters are flat maps, see
    /// [`Region`]. Layers that only make sense for the whole world are unknown here, and so is
    /// [`LayerId::LakeMask`], which [`Self::cover_wire_bytes`] stands in for.
    pub fn layer_wire_bytes(
        &self,
        layer: LayerId,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        let region = &self.region;
        Ok(match (layer, month) {
            (LayerId::Elevation, _) => encode_f32_wire(&region.elevation_m),
            (LayerId::Biome, _) => encode_u8_wire(&region.biome),
            (LayerId::Koppen, _) => encode_u8_wire(&region.koppen),
            (LayerId::Discharge, _) => encode_f32_wire(&region.discharge_m3ps),
            (LayerId::Temperature, None) => encode_f32_wire(&region.annual_temp_c),
            (LayerId::Temperature, Some(month)) => encode_f32_wire(&region.month_temp_c(month)?),
            (LayerId::Precipitation, None) => encode_f32_wire(&region.annual_precip_mm),
            (LayerId::Precipitation, Some(month)) => {
                encode_f32_wire(&region.month_precip_mm(month)?)
            }
            _ => {
                return Err(EngineError::UnknownLayer {
                    name: format!("{} of a region", layer.as_str()),
                });
            }
        })
    }

    /// Encodes the [`Cover`] of every cell.
    #[must_use]
    pub fn cover_wire_bytes(&self) -> Vec<u8> {
        encode_u8_wire(&self.region.cover)
    }

    /// Encodes the rivers as `[lines: u32, points: u32, points per line: u32...]`, followed by the
    /// map position (`m` east, `m` north) and discharge (`m³/s`) of every point as `f32`.
    #[must_use]
    pub fn rivers_wire_bytes(&self) -> Vec<u8> {
        let rivers = &self.region.rivers;
        let points: usize = rivers.iter().map(|river| river.points.len()).sum();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes();
        let mut out = Vec::with_capacity(8 + 4 * rivers.len() + 12 * points);
        out.extend_from_slice(&count(rivers.len()));
        out.extend_from_slice(&count(points));
        for river in rivers {
            out.extend_from_slice(&count(river.points.len()));
        }
        for point in rivers.iter().flat_map(|river| &river.points) {
            extend_f32_slice_le_bytes(&mut out, point);
        }
        out
    }

    /// Terrain and climate of the cell nearest to a point.
    pub fn inspect_point(
        &self,
        lat_deg: f64,
        lon_deg: f64,
    ) -> Result<CellClimateReport, EngineError> {
        if !lat_deg.is_finite() || !lon_deg.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "RegionMap::inspect_point",
            });
        }
        let lat_deg = lat_deg.clamp(-90.0, 90.0);
        let region = &self.region;
        let (x, y) = region.nearest_cell(lat_deg, lon_deg);
        let at = |grid: &Grid<f32>| *grid.get(x, y);
        let koppen = KoppenClass::from_id(*region.koppen.get(x, y)).unwrap_or(KoppenClass::Ocean);
        let biome = Biome::from_id(*region.biome.get(x, y)).unwrap_or(Biome::Ocean);
        let cover = region.cover_at(x, y);
        let (monthly_temp_c, monthly_precip_mm) = region.months_at(x, y);
        let ground_kind = match cover {
            Cover::Marsh => Some("marsh"),
            Cover::Pan => Some("dry_pan"),
            Cover::Land | Cover::Sea | Cover::Lake | Cover::ClosedLake => None,
        };
        Ok(CellClimateReport {
            lat_deg,
            lon_deg: wrap_lon_deg(lon_deg),
            elevation_m: at(&region.elevation_m),
            is_land: cover != Cover::Sea,
            has_simulation: true,
            koppen_code: Some(koppen.code().to_string()),
            zone_code: Some(koppen.zone().code().to_string()),
            biome_code: Some(biome.code().to_string()),
            lake_kind: Some(cover.lake_kind().as_str().to_string()),
            ground_kind: ground_kind.map(str::to_string),
            discharge_m3ps: Some(at(&region.discharge_m3ps)),
            annual_precip_mm: Some(at(&region.annual_precip_mm)),
            annual_runoff_mm: None,
            mean_soil_moisture: None,
            mean_temp_c: Some(at(&region.annual_temp_c)),
            monthly_temp_c: Some(monthly_temp_c),
            monthly_precip_mm: Some(monthly_precip_mm),
        })
    }
}

impl WorldState {
    /// Copies what a region needs from the world, whose simulation has to be up to date.
    pub(crate) fn region_snapshot(&self, spec: &RegionSpec) -> Result<RegionSnapshot, EngineError> {
        spec.frame.validate()?;
        spec.settings.validate()?;
        let cache = self.cache.as_ref().ok_or(EngineError::SimulationRequired)?;
        if self.simulation_stale {
            return Err(EngineError::SimulationOutdated);
        }
        RegionSnapshot::take(
            spec.frame,
            spec.detail,
            &cache.effective_edit,
            &cache.edit_products.hydrology,
            &WorldClimate {
                climate: &cache.climate,
                surface_elevation_m: cache.climate_elev_m(),
                orographic_budget: &cache.edit_products.orographic_budget,
            },
        )
    }

    /// Opens a finished region in place of the last one.
    pub(crate) fn commit_region(&mut self, map: RegionMap) -> WorldMeta {
        self.region = Some(Arc::new(map));
        self.meta()
    }

    /// The region made last from the open world.
    pub fn region(&self) -> Result<Arc<RegionMap>, EngineError> {
        self.region.clone().ok_or(EngineError::NoRegion)
    }
}
