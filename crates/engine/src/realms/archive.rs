//! Persistence format for a world's political map (`realms/index.json` + `realms/lines.bin.zst`).
//!
//! Geometry for borders and routes lives exclusively in the binary stream so `index.json` stays
//! compact. The population grid (`people/km²`) is never saved and is recomputed on demand.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::grid::extend_f32_slice_le_bytes;
use crate::math::cell_u32;

use super::{
    Border, City, PoliticalMap, Province, ProvinceFinder, Realm, RealmEdits, RealmIdCounters,
    RealmSettings, Route, RouteLevel, RouteWay, WaterSpan,
};

/// Schema version for `realms/index.json` inside `.aether` archives.
pub const REALMS_SCHEMA_VERSION: u32 = 1;
/// Safety cap on decompressed `realms/lines.bin.zst` payload (`128 MiB`).
pub const MAX_REALM_LINE_BYTES: usize = 128 * 1024 * 1024;
/// Bytes per polyline header (`u32` point count).
pub(super) const LINE_HEAD_BYTES: usize = 4;
/// Bytes per polyline vertex (`[lat_deg: f32 LE, lon_deg: f32 LE]`).
const LINE_POINT_BYTES: usize = 8;

/// Metadata for a [`Route`] stored in `realms/index.json` without its polyline points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteRecord {
    pub cities: [u32; 2],
    pub way: RouteWay,
    pub level: RouteLevel,
    pub days: f64,
    pub traffic: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_spans: Vec<WaterSpan>,
}

/// Metadata for a [`Border`] stored in `realms/index.json` without its polyline points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BorderRecord {
    pub provinces: [Option<u32>; 2],
}

/// JSON manifest written to `realms/index.json` inside `.aether` archives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RealmsIndex {
    pub schema_version: u32,
    pub input_hash: String,
    pub settings: RealmSettings,
    pub edits: RealmEdits,
    pub next_ids: RealmIdCounters,
    pub cities: Vec<City>,
    pub provinces: Vec<Province>,
    pub realms: Vec<Realm>,
    pub routes: Vec<RouteRecord>,
    pub borders: Vec<BorderRecord>,
    /// Exact uncompressed length (`bytes`) of `realms/lines.bin.zst`.
    pub line_bytes: usize,
}

impl RealmsIndex {
    /// Checks schema version and safety bounds before decompressing `realms/lines.bin.zst`.
    pub(crate) fn validate_header(&self) -> Result<(), EngineError> {
        if self.schema_version != REALMS_SCHEMA_VERSION {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "unsupported realms schema_version {} (expected {REALMS_SCHEMA_VERSION})",
                    self.schema_version
                ),
            });
        }
        self.settings.validate()?;
        if self.line_bytes > MAX_REALM_LINE_BYTES {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "realms/lines.bin.zst ({} bytes) exceeds safety limit ({MAX_REALM_LINE_BYTES})",
                    self.line_bytes
                ),
            });
        }
        let line_count = self
            .borders
            .len()
            .checked_add(self.routes.len())
            .ok_or_else(|| EngineError::InvalidProject {
                detail: "realms line count overflow".to_string(),
            })?;
        let min_bytes =
            line_count
                .checked_mul(LINE_HEAD_BYTES)
                .ok_or_else(|| EngineError::InvalidProject {
                    detail: "realms line header size overflow".to_string(),
                })?;
        if self.line_bytes < min_bytes {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "realms line_bytes ({}) is smaller than minimum header size ({min_bytes})",
                    self.line_bytes
                ),
            });
        }
        Ok(())
    }
}

/// Persisted political map stored on a world and inside `.aether` project archives.
///
/// Does not store `people_per_km2` or `province_of`; fills and lookups use [`Self::finder`] built
/// directly from [`Self::borders`].
#[derive(Debug, Clone, PartialEq)]
pub struct SavedRealms {
    pub settings: RealmSettings,
    pub edits: RealmEdits,
    pub input_hash: String,
    pub outdated: bool,
    pub next_ids: RealmIdCounters,
    pub cities: Vec<City>,
    pub provinces: Vec<Province>,
    pub realms: Vec<Realm>,
    pub routes: Vec<Route>,
    pub borders: Vec<Border>,
    pub revision: u64,
}

impl SavedRealms {
    /// Builds a [`SavedRealms`] from a freshly generated [`PoliticalMap`].
    #[must_use]
    pub fn from_generated(
        settings: RealmSettings,
        edits: RealmEdits,
        input_hash: String,
        next_ids: RealmIdCounters,
        map: PoliticalMap,
        revision: u64,
    ) -> Self {
        Self {
            settings,
            edits,
            input_hash,
            outdated: false,
            next_ids,
            cities: map.cities,
            provinces: map.provinces,
            realms: map.realms,
            routes: map.routes,
            borders: map.borders,
            revision,
        }
    }

    /// Builds a [`ProvinceFinder`] from the saved vector border lines.
    #[must_use]
    pub fn finder(&self) -> ProvinceFinder {
        ProvinceFinder::new(&self.borders)
    }

    /// Count of cities currently flagged as submerged in sea or a lake.
    #[must_use]
    pub fn flooded_city_count(&self) -> usize {
        self.cities.iter().filter(|c| c.is_flooded).count()
    }

    /// Encodes metadata into [`RealmsIndex`] and all border + route geometry into exact LE bytes.
    #[must_use]
    pub fn encode_archive(&self) -> (RealmsIndex, Vec<u8>) {
        let lines = encode_lines(
            (self.borders.iter().map(|b| &b.line)).chain(self.routes.iter().map(|r| &r.line)),
        );
        let routes = self
            .routes
            .iter()
            .map(|r| RouteRecord {
                cities: r.cities,
                way: r.way,
                level: r.level,
                days: r.days,
                traffic: r.traffic,
                water_spans: r.water_spans.clone(),
            })
            .collect();
        let borders = self
            .borders
            .iter()
            .map(|b| BorderRecord {
                provinces: b.provinces,
            })
            .collect();
        let index = RealmsIndex {
            schema_version: REALMS_SCHEMA_VERSION,
            input_hash: self.input_hash.clone(),
            settings: self.settings,
            edits: self.edits.clone(),
            next_ids: self.next_ids,
            cities: self.cities.clone(),
            provinces: self.provinces.clone(),
            realms: self.realms.clone(),
            routes,
            borders,
            line_bytes: lines.len(),
        };
        (index, lines)
    }

    /// Reconstructs and validates a [`SavedRealms`] from `realms/index.json` and `realms/lines.bin.zst`.
    pub fn from_archive(index: RealmsIndex, lines_bytes: &[u8]) -> Result<Self, EngineError> {
        index.validate_header()?;
        if lines_bytes.len() != index.line_bytes {
            return Err(EngineError::BufferLengthMismatch {
                expected: index.line_bytes,
                actual: lines_bytes.len(),
            });
        }
        let expected_lines = index.borders.len() + index.routes.len();
        let mut decoded = decode_lines(lines_bytes, expected_lines, "realms/lines.bin.zst")?;
        let route_lines = decoded.split_off(index.borders.len());
        let border_lines = decoded;

        let borders: Vec<Border> = index
            .borders
            .into_iter()
            .zip(border_lines)
            .map(|(meta, line)| Border {
                provinces: meta.provinces,
                line,
            })
            .collect();
        let routes: Vec<Route> = index
            .routes
            .into_iter()
            .zip(route_lines)
            .map(|(meta, line)| Route {
                cities: meta.cities,
                way: meta.way,
                level: meta.level,
                days: meta.days,
                traffic: meta.traffic,
                water_spans: meta.water_spans,
                line,
            })
            .collect();

        let next_ids = validate_saved_entities(
            &index.cities,
            &index.provinces,
            &index.realms,
            &index.edits,
            index.next_ids,
        )?;
        Ok(Self {
            settings: index.settings,
            edits: index.edits,
            input_hash: index.input_hash,
            outdated: false,
            next_ids,
            cities: index.cities,
            provinces: index.provinces,
            realms: index.realms,
            routes,
            borders,
            revision: 1,
        })
    }
}

/// Writes each line as its number of points, followed by the two coordinates of each.
pub(super) fn encode_lines<'a>(lines: impl Iterator<Item = &'a Vec<[f32; 2]>> + Clone) -> Vec<u8> {
    let total_bytes = lines
        .clone()
        .map(|line| LINE_HEAD_BYTES + line.len() * LINE_POINT_BYTES)
        .sum();
    let mut out = Vec::with_capacity(total_bytes);
    for line in lines {
        out.extend_from_slice(&cell_u32(line.len()).to_le_bytes());
        for point in line {
            extend_f32_slice_le_bytes(&mut out, point);
        }
    }
    out
}

/// Reads back exactly `expected_count` lines of [`encode_lines`]; `file` names them in errors.
pub(super) fn decode_lines(
    mut bytes: &[u8],
    expected_count: usize,
    file: &'static str,
) -> Result<Vec<Vec<[f32; 2]>>, EngineError> {
    let mut lines = Vec::with_capacity(expected_count);
    for idx in 0..expected_count {
        let Some((head, rest)) = bytes.split_first_chunk::<LINE_HEAD_BYTES>() else {
            return Err(EngineError::InvalidProject {
                detail: format!("truncated line header at index {idx} of {file}"),
            });
        };
        let point_count = usize::try_from(u32::from_le_bytes(*head)).map_err(|_| {
            EngineError::InvalidProject {
                detail: format!("point count of line {idx} of {file} overflows usize"),
            }
        })?;
        let byte_len = point_count.checked_mul(LINE_POINT_BYTES).ok_or_else(|| {
            EngineError::InvalidProject {
                detail: format!("byte length of line {idx} of {file} overflows"),
            }
        })?;
        let Some((point_bytes, tail)) = rest.split_at_checked(byte_len) else {
            return Err(EngineError::InvalidProject {
                detail: format!("truncated line points at index {idx} of {file}"),
            });
        };
        let (chunks, _) = point_bytes.as_chunks::<LINE_POINT_BYTES>();
        let mut line = Vec::with_capacity(point_count);
        for c in chunks {
            let lat = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let lon = f32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            if !lat.is_finite() || !lon.is_finite() {
                return Err(EngineError::NonFiniteValue { context: file });
            }
            line.push([lat, lon]);
        }
        lines.push(line);
        bytes = tail;
    }
    if !bytes.is_empty() {
        return Err(EngineError::InvalidProject {
            detail: format!("unexpected trailing bytes ({}) in {file}", bytes.len()),
        });
    }
    Ok(lines)
}

fn validate_saved_entities(
    cities: &[City],
    provinces: &[Province],
    realms: &[Realm],
    edits: &RealmEdits,
    next_ids: RealmIdCounters,
) -> Result<RealmIdCounters, EngineError> {
    let mut city_ids = HashSet::with_capacity(cities.len());
    for city in cities {
        if !city.lat_deg.is_finite() || !city.lon_deg.is_finite() || !city.population.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "realms/index.json city",
            });
        }
        if !city_ids.insert(city.id) {
            return Err(EngineError::InvalidProject {
                detail: format!("duplicate city id {} in realms/index.json", city.id),
            });
        }
    }
    let mut prov_ids = HashSet::with_capacity(provinces.len());
    for prov in provinces {
        if !prov.area_km2.is_finite() || !prov.population.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "realms/index.json province",
            });
        }
        if !prov_ids.insert(prov.id) {
            return Err(EngineError::InvalidProject {
                detail: format!("duplicate province id {} in realms/index.json", prov.id),
            });
        }
    }
    let mut realm_ids = HashSet::with_capacity(realms.len());
    for realm in realms {
        if !realm_ids.insert(realm.id) {
            return Err(EngineError::InvalidProject {
                detail: format!("duplicate realm id {} in realms/index.json", realm.id),
            });
        }
    }
    let next_ids = next_ids.past(
        cities.iter().map(|c| c.id),
        provinces.iter().map(|p| p.id),
        realms.iter().map(|r| r.id),
    );
    Ok(edits.first_free_ids(next_ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realms::{FixedCity, FixedProvince, FixedRealm, OverlordChoice, SiteKind};

    fn sample_saved() -> SavedRealms {
        SavedRealms {
            settings: RealmSettings {
                population: 1.2,
                city_spacing_days: 8.5,
                realms: Some(3),
                wilderness: 0.15,
                seed: 42,
            },
            edits: RealmEdits {
                cities: vec![FixedCity {
                    id: 10,
                    lat_deg: 12.0,
                    lon_deg: -4.0,
                    name: Some("Aldhaven".to_string()),
                }],
                provinces: vec![FixedProvince {
                    id: 20,
                    capital: 10,
                    name: Some("Westmarch".to_string()),
                }],
                realms: vec![FixedRealm {
                    id: 30,
                    capital: 10,
                    name: Some("Crown".to_string()),
                    overlord: OverlordChoice::Independent,
                    color: Some(4),
                }],
                province_realms: [(20, Some(30))].into_iter().collect(),
                city_provinces: [(10, 20)].into_iter().collect(),
                locked: [30].into_iter().collect(),
            },
            input_hash: "0123456789abcdef0123456789abcdef".to_string(),
            outdated: false,
            next_ids: RealmIdCounters {
                city: 11,
                province: 21,
                realm: 31,
            },
            cities: vec![City {
                id: 10,
                lat_deg: 12.0,
                lon_deg: -4.0,
                name: "Aldhaven".to_string(),
                population: 50_000.0,
                trade_population: 12_000.0,
                province: 20,
                site: SiteKind::RiverMouth,
                people_nearby: 500_000.0,
                is_port: true,
                is_fixed: true,
                is_flooded: false,
            }],
            provinces: vec![Province {
                id: 20,
                capital: 10,
                name: "Westmarch".to_string(),
                realm: Some(30),
                area_km2: 120_000.0,
                population: 500_000.0,
            }],
            realms: vec![Realm {
                id: 30,
                capital: 10,
                name: "Crown".to_string(),
                overlord: None,
                color: 4,
            }],
            routes: vec![Route {
                cities: [10, 10],
                way: RouteWay::Road,
                level: RouteLevel::Main,
                days: 2.5,
                traffic: 12.0,
                water_spans: Vec::new(),
                line: vec![[12.0, -4.0], [13.0, -3.5]],
            }],
            borders: vec![Border {
                provinces: [Some(20), None],
                line: vec![[10.0, -6.0], [14.0, -6.0], [14.0, -2.0], [10.0, -6.0]],
            }],
            revision: 3,
        }
    }

    #[test]
    fn archive_round_trips_and_advances_id_counters() {
        let mut saved = sample_saved();
        // Even if a stored counter lags behind an edit id, decode advances past it.
        saved.next_ids = RealmIdCounters::default();
        saved.outdated = true;
        saved.revision = 9;
        let (index, lines) = saved.encode_archive();
        assert_eq!(index.schema_version, REALMS_SCHEMA_VERSION);
        let decoded = SavedRealms::from_archive(index, &lines).expect("decode");
        assert_eq!(decoded.cities, saved.cities);
        assert_eq!(decoded.provinces, saved.provinces);
        assert_eq!(decoded.realms, saved.realms);
        assert_eq!(decoded.routes, saved.routes);
        assert_eq!(decoded.borders, saved.borders);
        assert_eq!(decoded.settings, saved.settings);
        assert_eq!(decoded.edits, saved.edits);
        assert_eq!(decoded.input_hash, saved.input_hash);
        assert!(!decoded.outdated);
        assert_eq!(decoded.revision, 1);
        assert_eq!(
            decoded.next_ids,
            RealmIdCounters {
                city: 11,
                province: 21,
                realm: 31,
            }
        );
    }

    #[test]
    fn archive_rejects_corrupt_and_oversized_inputs() {
        let saved = sample_saved();
        let (index, lines) = saved.encode_archive();

        let mut bad_schema = index.clone();
        bad_schema.schema_version = 99;
        assert!(matches!(
            SavedRealms::from_archive(bad_schema, &lines),
            Err(EngineError::InvalidProject { .. })
        ));

        let mut huge = index.clone();
        huge.line_bytes = MAX_REALM_LINE_BYTES + 1;
        assert!(matches!(
            SavedRealms::from_archive(huge, &lines),
            Err(EngineError::InvalidProject { .. })
        ));

        let mut truncated = lines.clone();
        truncated.pop();
        assert!(matches!(
            SavedRealms::from_archive(index.clone(), &truncated),
            Err(EngineError::BufferLengthMismatch { .. })
        ));
        let mut short_index = index.clone();
        short_index.line_bytes = truncated.len();
        assert!(matches!(
            SavedRealms::from_archive(short_index, &truncated),
            Err(EngineError::InvalidProject { .. })
        ));

        let mut trailing = lines.clone();
        trailing.push(0);
        assert!(matches!(
            SavedRealms::from_archive(index.clone(), &trailing),
            Err(EngineError::BufferLengthMismatch { .. })
        ));
        let mut long_index = index.clone();
        long_index.line_bytes = trailing.len();
        assert!(matches!(
            SavedRealms::from_archive(long_index, &trailing),
            Err(EngineError::InvalidProject { .. })
        ));

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut bad_lines = lines.clone();
            // Overwrite first point's latitude bytes (after 4-byte point count header).
            bad_lines[4..8].copy_from_slice(&bad.to_le_bytes());
            assert!(matches!(
                SavedRealms::from_archive(index.clone(), &bad_lines),
                Err(EngineError::NonFiniteValue { .. })
            ));
        }

        let mut dup_city = index.clone();
        let clone = dup_city.cities[0].clone();
        dup_city.cities.push(clone);
        assert!(matches!(
            SavedRealms::from_archive(dup_city, &lines),
            Err(EngineError::InvalidProject { .. })
        ));

        let mut dup_prov = index.clone();
        let clone = dup_prov.provinces[0].clone();
        dup_prov.provinces.push(clone);
        assert!(matches!(
            SavedRealms::from_archive(dup_prov, &lines),
            Err(EngineError::InvalidProject { .. })
        ));

        let mut dup_realm = index;
        let clone = dup_realm.realms[0].clone();
        dup_realm.realms.push(clone);
        assert!(matches!(
            SavedRealms::from_archive(dup_realm, &lines),
            Err(EngineError::InvalidProject { .. })
        ));
    }
}
