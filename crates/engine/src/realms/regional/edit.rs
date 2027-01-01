//! User edits on regional towns and villages.
//!
//! Edits mutate [`SavedRegionRealms::edits`] (so user choices survive future **Generate** runs)
//! and return whether the change takes effect immediately (`InPlace`) or needs a regional
//! recompute (`Recompute`).

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::realms::MAX_NAME_CHARS;

use super::{
    FixedRegionalSettlement, RegionalEdits, RegionalSettlement, SavedRegionRealms, SettlementTier,
};

/// One user edit to a region's towns or villages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RegionalEdit {
    Rename {
        settlement: u32,
        name: String,
    },
    Add {
        tier: SettlementTier,
        lat_deg: f64,
        lon_deg: f64,
        name: Option<String>,
    },
    Move {
        settlement: u32,
        lat_deg: f64,
        lon_deg: f64,
    },
    Remove {
        settlement: u32,
    },
    SetTier {
        settlement: u32,
        tier: SettlementTier,
    },
}

/// Whether an edit completes immediately or requires recomputing regional roads and populations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionalEditEffect {
    InPlace,
    Recompute,
}

/// Applies `edit` to `saved` and its persistent [`RegionalEdits`].
pub fn apply_regional_edit(
    saved: &mut SavedRegionRealms,
    edit: RegionalEdit,
) -> Result<RegionalEditEffect, EngineError> {
    match edit {
        RegionalEdit::Rename { settlement, name } => {
            let trimmed = clean_name(&name)?;
            let Some(item) = saved.settlements.iter_mut().find(|s| s.id == settlement) else {
                return Err(missing_settlement(settlement));
            };
            item.name.clone_from(&trimmed);
            item.is_fixed = true;
            let fixed = upsert_fixed(&mut saved.edits, item);
            fixed.name = Some(trimmed);
            saved.revision += 1;
            Ok(RegionalEditEffect::InPlace)
        }
        RegionalEdit::Add {
            tier,
            lat_deg,
            lon_deg,
            name,
        } => {
            validate_coords(lat_deg, lon_deg)?;
            let clean = match name {
                Some(raw) if !raw.trim().is_empty() => Some(clean_name(&raw)?),
                _ => None,
            };
            let id = saved.next_id;
            saved.next_id = saved.next_id.saturating_add(1);
            saved.edits.settlements.push(FixedRegionalSettlement {
                id,
                tier,
                lat_deg,
                lon_deg,
                name: clean.clone(),
            });
            saved.settlements.push(RegionalSettlement {
                id,
                tier,
                lat_deg,
                lon_deg,
                name: clean.unwrap_or_else(|| format!("Settlement {id}")),
                population: if tier == SettlementTier::Town {
                    1_000.0
                } else {
                    200.0
                },
                trade_population: 0.0,
                province: None,
                site: crate::realms::SiteKind::Plain,
                people_nearby: 0.0,
                is_port: false,
                is_fixed: true,
            });
            Ok(RegionalEditEffect::Recompute)
        }
        RegionalEdit::Move {
            settlement,
            lat_deg,
            lon_deg,
        } => {
            validate_coords(lat_deg, lon_deg)?;
            let Some(item) = saved.settlements.iter_mut().find(|s| s.id == settlement) else {
                return Err(missing_settlement(settlement));
            };
            item.lat_deg = lat_deg;
            item.lon_deg = lon_deg;
            item.is_fixed = true;
            let fixed = upsert_fixed(&mut saved.edits, item);
            fixed.lat_deg = lat_deg;
            fixed.lon_deg = lon_deg;
            Ok(RegionalEditEffect::Recompute)
        }
        RegionalEdit::Remove { settlement } => {
            let before = saved.settlements.len();
            saved.settlements.retain(|s| s.id != settlement);
            if saved.settlements.len() == before {
                return Err(missing_settlement(settlement));
            }
            saved.edits.settlements.retain(|f| f.id != settlement);
            Ok(RegionalEditEffect::Recompute)
        }
        RegionalEdit::SetTier { settlement, tier } => {
            let Some(item) = saved.settlements.iter_mut().find(|s| s.id == settlement) else {
                return Err(missing_settlement(settlement));
            };
            if item.tier == tier {
                return Ok(RegionalEditEffect::InPlace);
            }
            item.tier = tier;
            item.is_fixed = true;
            let fixed = upsert_fixed(&mut saved.edits, item);
            fixed.tier = tier;
            Ok(RegionalEditEffect::Recompute)
        }
    }
}

/// Builds a [`RegionalEdits`] snapshot containing every current settlement in `saved` so
/// [`super::recompute_regional_realms`] preserves the whole layout while recalculating populations
/// and roads.
#[must_use]
pub fn edits_keeping_all(saved: &SavedRegionRealms) -> RegionalEdits {
    RegionalEdits {
        settlements: saved
            .settlements
            .iter()
            .map(|s| FixedRegionalSettlement {
                id: s.id,
                tier: s.tier,
                lat_deg: s.lat_deg,
                lon_deg: s.lon_deg,
                name: Some(s.name.clone()),
            })
            .collect(),
    }
}

fn upsert_fixed<'a>(
    edits: &'a mut RegionalEdits,
    item: &RegionalSettlement,
) -> &'a mut FixedRegionalSettlement {
    if let Some(pos) = edits.settlements.iter().position(|f| f.id == item.id) {
        return &mut edits.settlements[pos];
    }
    edits.settlements.push(FixedRegionalSettlement {
        id: item.id,
        tier: item.tier,
        lat_deg: item.lat_deg,
        lon_deg: item.lon_deg,
        name: Some(item.name.clone()),
    });
    let last = edits.settlements.len() - 1;
    &mut edits.settlements[last]
}

fn clean_name(raw: &str) -> Result<String, EngineError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InvalidRealmEdit {
            detail: "settlement name cannot be empty".to_owned(),
        });
    }
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(EngineError::InvalidRealmEdit {
            detail: format!("settlement name exceeds {MAX_NAME_CHARS} characters"),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_coords(lat_deg: f64, lon_deg: f64) -> Result<(), EngineError> {
    if !lat_deg.is_finite()
        || !lon_deg.is_finite()
        || !(-90.0..=90.0).contains(&lat_deg)
        || !(-180.0..=180.0).contains(&lon_deg)
    {
        return Err(EngineError::InvalidRealmEdit {
            detail: "invalid settlement coordinates".to_owned(),
        });
    }
    Ok(())
}

fn missing_settlement(id: u32) -> EngineError {
    EngineError::InvalidRealmEdit {
        detail: format!("regional settlement {id} does not exist"),
    }
}
