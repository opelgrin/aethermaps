//! Persistence format for regional settlements and routes (`regions/<id>/realms.json` +
//! `regions/<id>/realms_lines.bin.zst`).

use serde::{Deserialize, Serialize};

use crate::error::EngineError;

use super::super::archive::{LINE_HEAD_BYTES, decode_lines, encode_lines};
use super::super::{RouteLevel, RouteWay, WaterSpan};
use super::{
    RegionalEdits, RegionalEndpoint, RegionalRealmSettings, RegionalRoute, RegionalSettlement,
    SavedRegionRealms,
};

/// Schema version for `regions/<id>/realms.json`.
pub const REGIONAL_REALMS_SCHEMA_VERSION: u32 = 1;
/// Safety cap on decompressed `regions/<id>/realms_lines.bin.zst` payload (`64 MiB`).
pub const MAX_REGIONAL_LINE_BYTES: usize = 64 * 1024 * 1024;
/// Names the polyline stream of a region in errors.
const LINES_FILE: &str = "regional realms_lines.bin.zst";

/// Metadata for a [`RegionalRoute`] stored in `realms.json` without its polyline points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalRouteRecord {
    pub endpoints: [RegionalEndpoint; 2],
    pub way: RouteWay,
    pub level: RouteLevel,
    pub days: f64,
    pub traffic: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_spans: Vec<WaterSpan>,
}

/// JSON manifest written to `regions/<id>/realms.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalRealmsIndex {
    pub schema_version: u32,
    pub world_realms_hash: String,
    pub settings: RegionalRealmSettings,
    pub edits: RegionalEdits,
    pub next_id: u32,
    pub settlements: Vec<RegionalSettlement>,
    pub routes: Vec<RegionalRouteRecord>,
    /// Exact uncompressed length (`bytes`) of `regions/<id>/realms_lines.bin.zst`.
    pub line_bytes: usize,
}

impl RegionalRealmsIndex {
    pub(crate) fn validate_header(&self) -> Result<(), EngineError> {
        if self.schema_version != REGIONAL_REALMS_SCHEMA_VERSION {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "unsupported regional realms schema_version {} (expected {REGIONAL_REALMS_SCHEMA_VERSION})",
                    self.schema_version
                ),
            });
        }
        self.settings.validate()?;
        if self.line_bytes > MAX_REGIONAL_LINE_BYTES {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "regional realms_lines.bin.zst ({} bytes) exceeds safety limit ({MAX_REGIONAL_LINE_BYTES})",
                    self.line_bytes
                ),
            });
        }
        let min_bytes = self
            .routes
            .len()
            .checked_mul(LINE_HEAD_BYTES)
            .ok_or_else(|| EngineError::InvalidProject {
                detail: "regional realms line header size overflow".to_owned(),
            })?;
        if self.line_bytes < min_bytes {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "regional realms line_bytes ({}) is smaller than minimum header size ({min_bytes})",
                    self.line_bytes
                ),
            });
        }
        Ok(())
    }
}

impl SavedRegionRealms {
    /// Splits this state into its JSON index and binary polyline stream for `.aether` storage.
    #[must_use]
    pub fn to_archive(&self) -> (RegionalRealmsIndex, Vec<u8>) {
        let lines = encode_lines(self.routes.iter().map(|r| &r.line));
        let routes = self
            .routes
            .iter()
            .map(|route| RegionalRouteRecord {
                endpoints: route.endpoints,
                way: route.way,
                level: route.level,
                days: route.days,
                traffic: route.traffic,
                water_spans: route.water_spans.clone(),
            })
            .collect();
        let index = RegionalRealmsIndex {
            schema_version: REGIONAL_REALMS_SCHEMA_VERSION,
            world_realms_hash: self.world_realms_hash.clone(),
            settings: self.settings,
            edits: self.edits.clone(),
            next_id: self.next_id,
            settlements: self.settlements.clone(),
            routes,
            line_bytes: lines.len(),
        };
        (index, lines)
    }

    /// Reconstructs and validates [`SavedRegionRealms`] from its archived index and polyline bytes.
    pub fn from_archive(
        index: RegionalRealmsIndex,
        lines: &[u8],
        current_world_realms_hash: Option<&str>,
    ) -> Result<Self, EngineError> {
        index.validate_header()?;
        if lines.len() != index.line_bytes {
            return Err(EngineError::BufferLengthMismatch {
                expected: index.line_bytes,
                actual: lines.len(),
            });
        }
        let decoded = decode_lines(lines, index.routes.len(), LINES_FILE)?;
        let routes = index
            .routes
            .into_iter()
            .zip(decoded)
            .map(|(rec, line)| RegionalRoute {
                endpoints: rec.endpoints,
                way: rec.way,
                level: rec.level,
                days: rec.days,
                traffic: rec.traffic,
                water_spans: rec.water_spans,
                line,
            })
            .collect();
        let outdated =
            current_world_realms_hash.is_some_and(|current| current != index.world_realms_hash);
        let max_seen = index
            .settlements
            .iter()
            .map(|s| s.id.saturating_add(1))
            .chain(
                index
                    .edits
                    .settlements
                    .iter()
                    .map(|f| f.id.saturating_add(1)),
            )
            .fold(index.next_id, u32::max);
        Ok(Self {
            settings: index.settings,
            edits: index.edits,
            world_realms_hash: index.world_realms_hash,
            outdated,
            next_id: max_seen,
            settlements: index.settlements,
            routes,
            revision: 1,
        })
    }
}
