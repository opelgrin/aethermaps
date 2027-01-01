//! What the user fixed on a political map, which every run respects.
//!
//! The map itself is the source of truth: an edit changes the map and then pins what it concerns
//! ([`Pinner`]), and [`Pinner::sync`] copies the values of all pins from the map. Of a locked realm,
//! only its ID is kept. What it holds is pinned when a run needs it ([`SavedRealms::pinned`]), so
//! that unlocking it gives back everything that the user did not fix in other ways.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::grid::TravelGrid;
use super::{City, Province, ProvinceFinder, Realm, RealmIdCounters, SavedRealms};

/// What the user fixed. Every run respects it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RealmEdits {
    pub cities: Vec<FixedCity>,
    /// Fixed provinces, each anchored at a fixed city.
    pub provinces: Vec<FixedProvince>,
    pub realms: Vec<FixedRealm>,
    /// Realm of a fixed province, or none, by the ids of both.
    pub province_realms: BTreeMap<u32, Option<u32>>,
    /// Fixed province of a fixed city, by the ids of both.
    #[serde(default)]
    pub city_provinces: BTreeMap<u32, u32>,
    /// Realms that stay as they are, with all their cities and provinces.
    #[serde(default)]
    pub locked: BTreeSet<u32>,
}

impl RealmEdits {
    /// The first IDs from `floor` on that come after those of everything fixed.
    pub(super) fn first_free_ids(&self, floor: RealmIdCounters) -> RealmIdCounters {
        floor.past(
            self.cities.iter().map(|c| c.id),
            self.provinces.iter().map(|p| p.id),
            self.realms.iter().map(|r| r.id),
        )
    }
}

/// A city that stays where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixedCity {
    pub id: u32,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub name: Option<String>,
}

/// A province that keeps its provincial capital (a fixed city).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixedProvince {
    pub id: u32,
    /// Id of the provincial capital city.
    pub capital: u32,
    pub name: Option<String>,
}

/// User preference for a fixed realm's overlord relationship.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlordChoice {
    /// Let the generator decide whether this realm is independent or a vassal.
    #[default]
    Auto,
    /// Keep this realm independent.
    Independent,
    /// Make this realm a vassal of the given fixed realm id.
    VassalOf(u32),
}

impl OverlordChoice {
    fn of(realm: &Realm) -> Self {
        realm.overlord.map_or(Self::Independent, Self::VassalOf)
    }
}

/// A realm that keeps its capital, which is one of the fixed cities.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FixedRealm {
    pub id: u32,
    /// Id of the capital city.
    pub capital: u32,
    pub name: Option<String>,
    #[serde(default)]
    pub overlord: OverlordChoice,
    /// Index into [`crate::palette::REALM_COLORS`] that the user chose.
    #[serde(default)]
    pub color: Option<u8>,
}

/// Land of locked realms, where no new cities appear.
#[derive(Debug, Clone)]
pub(crate) struct ClosedLand {
    finder: ProvinceFinder,
    provinces: HashSet<u32>,
}

impl ClosedLand {
    /// Whether each cell of a grid of the globe lies in this land.
    pub(super) fn cells(&self, grid: &TravelGrid) -> Vec<bool> {
        (0..grid.geom.h)
            .into_par_iter()
            .flat_map_iter(|y| {
                let (start, count) = grid.geom.row_span(y);
                let along = self.finder.row(grid.lat_lon_deg(start).0);
                (start..start + count).map(move |cell| {
                    let province = along.at(grid.lat_lon_deg(cell).1);
                    province.is_some_and(|id| self.provinces.contains(&id))
                })
            })
            .collect()
    }
}

/// Adds pins to `edits`, with the values that the map has now. Whatever a pin refers to is pinned
/// along with it.
pub(super) struct Pinner<'a> {
    pub(super) cities: &'a [City],
    pub(super) provinces: &'a [Province],
    pub(super) realms: &'a [Realm],
    pub(super) edits: &'a mut RealmEdits,
}

impl Pinner<'_> {
    pub(super) fn city(&mut self, id: u32) {
        if self.edits.cities.iter().any(|c| c.id == id) {
            return;
        }
        if let Some(city) = self.cities.iter().find(|c| c.id == id) {
            self.edits.cities.push(FixedCity {
                id,
                lat_deg: city.lat_deg,
                lon_deg: city.lon_deg,
                name: Some(city.name.clone()),
            });
        }
    }

    pub(super) fn province(&mut self, id: u32) {
        let Some(province) = self.provinces.iter().find(|p| p.id == id) else {
            return;
        };
        if self.edits.provinces.iter().all(|p| p.id != id) {
            self.edits.provinces.push(FixedProvince {
                id,
                capital: province.capital,
                name: Some(province.name.clone()),
            });
        }
        self.city(province.capital);
    }

    pub(super) fn realm(&mut self, id: u32) {
        let Some(realm) = self.realms.iter().find(|r| r.id == id) else {
            return;
        };
        if self.edits.realms.iter().all(|r| r.id != id) {
            self.edits.realms.push(FixedRealm {
                id,
                capital: realm.capital,
                name: Some(realm.name.clone()),
                ..FixedRealm::default()
            });
        }
        if let Some(capital) = self.cities.iter().find(|c| c.id == realm.capital) {
            self.province(capital.province);
        }
    }

    /// Pins the realm of a province, or that it has none.
    pub(super) fn realm_of_province(&mut self, id: u32) {
        let Some(province) = self.provinces.iter().find(|p| p.id == id) else {
            return;
        };
        self.province(id);
        if let Some(realm) = province.realm {
            self.realm(realm);
        }
        self.edits.province_realms.insert(id, province.realm);
    }

    /// Pins the province that a city belongs to.
    pub(super) fn province_of_city(&mut self, id: u32) {
        let Some(city) = self.cities.iter().find(|c| c.id == id) else {
            return;
        };
        self.city(id);
        self.province(city.province);
        self.edits.city_provinces.insert(id, city.province);
    }

    /// Pins that a realm keeps its overlord, or stays independent.
    pub(super) fn overlord(&mut self, id: u32) {
        let Some(realm) = self.realms.iter().find(|r| r.id == id) else {
            return;
        };
        self.realm(id);
        if let Some(overlord) = realm.overlord {
            self.realm(overlord);
        }
        if let Some(fixed) = self.edits.realms.iter_mut().find(|r| r.id == id) {
            fixed.overlord = OverlordChoice::of(realm);
        }
    }

    /// Pins everything about a realm: its color, overlord, provinces, and cities.
    fn whole_realm(&mut self, id: u32) {
        let Some(realm) = self.realms.iter().find(|r| r.id == id) else {
            return;
        };
        self.overlord(id);
        if let Some(fixed) = self.edits.realms.iter_mut().find(|r| r.id == id) {
            fixed.color = Some(realm.color);
        }
        for province in self.provinces.iter().filter(|p| p.realm == Some(id)) {
            self.realm_of_province(province.id);
            for city in self.cities.iter().filter(|c| c.province == province.id) {
                self.province_of_city(city.id);
            }
        }
    }

    /// Drops the pins of what is gone and copies the values of all others from the map.
    fn sync(&mut self) {
        let (cities, provinces, realms) = (self.cities, self.provinces, self.realms);
        self.edits.cities.retain_mut(|fixed| {
            let city = cities.iter().find(|c| c.id == fixed.id);
            if let Some(city) = city {
                (fixed.lat_deg, fixed.lon_deg) = (city.lat_deg, city.lon_deg);
                fixed.name = Some(city.name.clone());
            }
            city.is_some()
        });
        self.edits.provinces.retain_mut(|fixed| {
            let province = provinces.iter().find(|p| p.id == fixed.id);
            if let Some(province) = province {
                fixed.capital = province.capital;
                fixed.name = Some(province.name.clone());
            }
            province.is_some()
        });
        self.edits.realms.retain_mut(|fixed| {
            let realm = realms.iter().find(|r| r.id == fixed.id);
            if let Some(realm) = realm {
                fixed.capital = realm.capital;
                fixed.name = Some(realm.name.clone());
                if fixed.overlord != OverlordChoice::Auto {
                    fixed.overlord = OverlordChoice::of(realm);
                }
            }
            realm.is_some()
        });
        self.edits
            .locked
            .retain(|id| realms.iter().any(|r| r.id == *id));
        self.edits
            .province_realms
            .retain(|id, _| provinces.iter().any(|p| p.id == *id));
        self.edits
            .city_provinces
            .retain(|id, _| cities.iter().any(|c| c.id == *id));
        self.pin_references();
    }

    /// Pins whatever the pins refer to.
    fn pin_references(&mut self) {
        let edits = &*self.edits;
        let realms: Vec<_> = edits.realms.iter().map(|r| (r.id, r.overlord)).collect();
        let provinces: Vec<u32> = edits.provinces.iter().map(|p| p.id).collect();
        let ruled: Vec<u32> = edits.province_realms.keys().copied().collect();
        let members: Vec<u32> = edits.city_provinces.keys().copied().collect();
        for (id, overlord) in realms {
            if overlord == OverlordChoice::Auto {
                self.realm(id);
            } else {
                self.overlord(id);
            }
        }
        for id in ruled {
            self.realm_of_province(id);
        }
        for id in members {
            self.province_of_city(id);
        }
        for id in provinces {
            self.province(id);
        }
    }
}

impl SavedRealms {
    /// Adds pins to a copy of `edits` with the lands of this map.
    fn pin_in(&self, mut edits: RealmEdits, pin: impl FnOnce(&mut Pinner<'_>)) -> RealmEdits {
        pin(&mut Pinner {
            cities: &self.cities,
            provinces: &self.provinces,
            realms: &self.realms,
            edits: &mut edits,
        });
        edits
    }

    /// Changes what the user fixed.
    pub(super) fn pin(&mut self, pin: impl FnOnce(&mut Pinner<'_>)) {
        let edits = std::mem::take(&mut self.edits);
        self.edits = self.pin_in(edits, pin);
    }

    /// Brings what the user fixed in line with the map after a change.
    pub(super) fn sync_edits(&mut self) {
        let mut edits = std::mem::take(&mut self.edits);
        Pinner {
            cities: &self.cities,
            provinces: &self.provinces,
            realms: &self.realms,
            edits: &mut edits,
        }
        .sync();
        self.edits = edits;
        self.mark_fixed_cities();
    }

    /// Everything that the next [`super::generate_realms`] keeps: what the user fixed, and all that
    /// locked realms hold.
    #[must_use]
    pub fn pinned(&self) -> RealmEdits {
        self.pin_in(self.edits.clone(), |pins| {
            for &id in &self.edits.locked {
                pins.whole_realm(id);
            }
        })
    }

    /// Edits that pin the whole map, so that a recompute keeps every city, province, and realm.
    pub(super) fn everything_pinned(&self) -> RealmEdits {
        // In the order of the map, which makes a recompute of an unchanged world change nothing.
        let mut edits = RealmEdits {
            cities: Vec::with_capacity(self.cities.len()),
            ..RealmEdits::default()
        };
        for city in &self.cities {
            edits.cities.push(FixedCity {
                id: city.id,
                lat_deg: city.lat_deg,
                lon_deg: city.lon_deg,
                name: Some(city.name.clone()),
            });
            edits.city_provinces.insert(city.id, city.province);
        }
        for province in &self.provinces {
            edits.provinces.push(FixedProvince {
                id: province.id,
                capital: province.capital,
                name: Some(province.name.clone()),
            });
            edits.province_realms.insert(province.id, province.realm);
        }
        for realm in &self.realms {
            edits.realms.push(FixedRealm {
                id: realm.id,
                capital: realm.capital,
                name: Some(realm.name.clone()),
                overlord: OverlordChoice::of(realm),
                color: Some(realm.color),
            });
        }
        edits
    }

    /// Land that the next [`super::generate_realms`] keeps free of new cities, if any.
    pub(crate) fn closed_land(&self) -> Option<ClosedLand> {
        let locked = &self.edits.locked;
        let is_locked = |p: &&Province| p.realm.is_some_and(|r| locked.contains(&r));
        let provinces: HashSet<u32> = self
            .provinces
            .iter()
            .filter(is_locked)
            .map(|p| p.id)
            .collect();
        (!provinces.is_empty()).then(|| ClosedLand {
            finder: self.finder(),
            provinces,
        })
    }

    /// Marks the cities that the next [`super::generate_realms`] keeps.
    pub(super) fn mark_fixed_cities(&mut self) {
        let fixed: HashSet<u32> = self.pinned().cities.iter().map(|c| c.id).collect();
        for city in &mut self.cities {
            city.is_fixed = fixed.contains(&city.id);
        }
    }
}
