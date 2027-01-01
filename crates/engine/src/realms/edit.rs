//! Changes that the user makes to a finished political map.
//!
//! An edit changes the saved map and pins what it concerns, so that generating again keeps it.
//! Names, colors, and who rules what need nothing else. Edits that move land between cities or
//! provinces also need a recompute, which keeps everything that the edit left alone.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::palette::REALM_COLORS;

use super::colors::{self, Contact};
use super::growth::sovereigns;
use super::names::{Named, Namer};
use super::{City, Province, Realm, SavedRealms, SiteKind};

/// Longest name (characters) that the user can give.
pub const MAX_NAME_CHARS: usize = 60;

/// One change to the political map, with lands and cities by their ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RealmEdit {
    RenameCity {
        id: u32,
        name: String,
    },
    RenameProvince {
        id: u32,
        name: String,
    },
    RenameRealm {
        id: u32,
        name: String,
    },
    /// Founds a city. It joins the province of that land, or starts one where nobody rules.
    AddCity {
        lat_deg: f64,
        lon_deg: f64,
    },
    /// Moves a city. Provincial capitals take their province along, others join the one they
    /// come to.
    MoveCity {
        id: u32,
        lat_deg: f64,
        lon_deg: f64,
    },
    /// Removes a city. The largest city left takes over from a capital; a land without cities ends.
    RemoveCity {
        id: u32,
    },
    /// Gives a city a province of its own.
    SplitProvince {
        city: u32,
    },
    /// Joins the cities of `from` to `into`, which keeps its name.
    MergeProvinces {
        from: u32,
        into: u32,
    },
    /// Governs the province of a city from there.
    SetProvinceCapital {
        city: u32,
    },
    /// Governs the realm of a city from there, and its province as well.
    SetRealmCapital {
        city: u32,
    },
    /// Makes a city the capital of a new realm, which starts with its province.
    CreateRealm {
        city: u32,
    },
    /// Ends a realm. Nobody rules its provinces, and its vassals are independent.
    DissolveRealm {
        id: u32,
    },
    /// Hands a province to a realm, or to none.
    AssignProvince {
        id: u32,
        realm: Option<u32>,
    },
    /// Paints a realm with a color of [`REALM_COLORS`].
    SetColor {
        realm: u32,
        color: u8,
    },
    /// Makes a realm the vassal of another, or independent.
    SetOverlord {
        realm: u32,
        overlord: Option<u32>,
    },
    /// Keeps a realm as it is with all its cities and provinces, or lets go of it.
    SetLocked {
        realm: u32,
        locked: bool,
    },
}

/// What is left to do after an edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditEffect {
    /// The map is finished.
    Done,
    /// Land changed hands between cities or provinces, so the map has to be recomputed.
    MovesLand,
}

fn invalid(detail: impl Into<String>) -> EngineError {
    EngineError::InvalidRealmEdit {
        detail: detail.into(),
    }
}

impl SavedRealms {
    /// Applies an edit and pins what it concerns. `is_dry` tells whether a place (`deg`) lies
    /// above the sea and outside of lakes. After an error, the map may be half changed.
    pub(crate) fn apply_edit(
        &mut self,
        edit: &RealmEdit,
        is_dry: impl Fn(f64, f64) -> bool,
    ) -> Result<EditEffect, EngineError> {
        let effect = match *edit {
            RealmEdit::RenameCity { id, ref name } => {
                self.city_mut(id)?.name = checked_name(name)?;
                self.pin(|pins| pins.city(id));
                EditEffect::Done
            }
            RealmEdit::RenameProvince { id, ref name } => {
                self.province_mut(id)?.name = checked_name(name)?;
                self.pin(|pins| pins.province(id));
                EditEffect::Done
            }
            RealmEdit::RenameRealm { id, ref name } => {
                self.realm_mut(id)?.name = checked_name(name)?;
                self.pin(|pins| pins.realm(id));
                EditEffect::Done
            }
            RealmEdit::AddCity { lat_deg, lon_deg } => {
                check_place((lat_deg, lon_deg), is_dry)?;
                self.add_city((lat_deg, lon_deg))
            }
            RealmEdit::MoveCity {
                id,
                lat_deg,
                lon_deg,
            } => {
                check_place((lat_deg, lon_deg), is_dry)?;
                self.move_city(id, (lat_deg, lon_deg))?
            }
            RealmEdit::RemoveCity { id } => self.remove_city(id)?,
            RealmEdit::SplitProvince { city } => self.split_province(city)?,
            RealmEdit::MergeProvinces { from, into } => self.merge_provinces(from, into)?,
            RealmEdit::SetProvinceCapital { city } => self.set_province_capital(city)?,
            RealmEdit::SetRealmCapital { city } => self.set_realm_capital(city)?,
            RealmEdit::CreateRealm { city } => self.create_realm(city)?,
            RealmEdit::DissolveRealm { id } => {
                self.realm(id)?;
                self.dissolve_realm(id);
                EditEffect::Done
            }
            RealmEdit::AssignProvince { id, realm } => self.assign_province(id, realm)?,
            RealmEdit::SetColor { realm, color } => self.set_color(realm, color)?,
            RealmEdit::SetOverlord { realm, overlord } => self.set_overlord(realm, overlord)?,
            RealmEdit::SetLocked { realm, locked } => self.set_locked(realm, locked)?,
        };
        self.sync_edits();
        Ok(effect)
    }

    fn city(&self, id: u32) -> Result<&City, EngineError> {
        let city = self.cities.iter().find(|c| c.id == id);
        city.ok_or_else(|| invalid(format!("there is no city {id}")))
    }

    fn city_mut(&mut self, id: u32) -> Result<&mut City, EngineError> {
        let city = self.cities.iter_mut().find(|c| c.id == id);
        city.ok_or_else(|| invalid(format!("there is no city {id}")))
    }

    fn province(&self, id: u32) -> Result<&Province, EngineError> {
        let province = self.provinces.iter().find(|p| p.id == id);
        province.ok_or_else(|| invalid(format!("there is no province {id}")))
    }

    fn province_mut(&mut self, id: u32) -> Result<&mut Province, EngineError> {
        let province = self.provinces.iter_mut().find(|p| p.id == id);
        province.ok_or_else(|| invalid(format!("there is no province {id}")))
    }

    fn realm(&self, id: u32) -> Result<&Realm, EngineError> {
        let realm = self.realms.iter().find(|r| r.id == id);
        realm.ok_or_else(|| invalid(format!("there is no realm {id}")))
    }

    fn realm_mut(&mut self, id: u32) -> Result<&mut Realm, EngineError> {
        let realm = self.realms.iter_mut().find(|r| r.id == id);
        realm.ok_or_else(|| invalid(format!("there is no realm {id}")))
    }

    /// Id of the most populous city in some provinces.
    fn largest_city(&self, is_within: impl Fn(u32) -> bool) -> Option<u32> {
        let within = self.cities.iter().filter(|c| is_within(c.province));
        within
            .max_by(|a, b| {
                let larger = a.population.total_cmp(&b.population);
                larger.then(b.id.cmp(&a.id))
            })
            .map(|c| c.id)
    }

    /// Id of the realm that a city is the capital of.
    fn realm_governed_from(&self, city: u32) -> Option<u32> {
        let realm = self.realms.iter().find(|r| r.capital == city);
        realm.map(|r| r.id)
    }

    /// A name that nothing on the map has.
    fn new_name(&self, kind: Named, place: (f64, f64)) -> String {
        let cities = self.cities.iter().map(|c| c.name.as_str());
        let provinces = self.provinces.iter().map(|p| p.name.as_str());
        let realms = self.realms.iter().map(|r| r.name.as_str());
        let taken = cities.chain(provinces).chain(realms);
        Namer::new(self.settings.seed, taken).name(kind, place)
    }

    /// Starts a province around a city and returns its id.
    fn found_province(&mut self, city: u32, place: (f64, f64), realm: Option<u32>) -> u32 {
        let id = self.next_ids.province;
        self.next_ids.province += 1;
        let name = self.new_name(Named::Province, place);
        self.provinces.push(Province {
            id,
            capital: city,
            name,
            realm,
            area_km2: 0.0,
            population: 0.0,
        });
        id
    }

    fn add_city(&mut self, place: (f64, f64)) -> EditEffect {
        let id = self.next_ids.city;
        self.next_ids.city += 1;
        let name = self.new_name(Named::City, place);
        let here = self.finder().at(place.0, place.1);
        let province = here.unwrap_or_else(|| self.found_province(id, place, None));
        self.cities.push(City {
            id,
            lat_deg: place.0,
            lon_deg: place.1,
            name,
            population: 0.0,
            trade_population: 0.0,
            province,
            site: SiteKind::Plain,
            people_nearby: 0.0,
            is_port: false,
            is_fixed: true,
            is_flooded: false,
        });
        self.pin(|pins| pins.city(id));
        EditEffect::MovesLand
    }

    fn move_city(&mut self, id: u32, place: (f64, f64)) -> Result<EditEffect, EngineError> {
        let home = self.city(id)?.province;
        let is_seat = self.province(home)?.capital == id;
        let here = self.finder().at(place.0, place.1);
        let city = self.city_mut(id)?;
        (city.lat_deg, city.lon_deg) = place;
        if let Some(here) = here.filter(|_| !is_seat) {
            city.province = here;
        }
        self.pin(|pins| pins.city(id));
        Ok(EditEffect::MovesLand)
    }

    fn remove_city(&mut self, id: u32) -> Result<EditEffect, EngineError> {
        let home = self.city(id)?.province;
        if self.cities.len() == 1 {
            return Err(invalid("the last city cannot be removed"));
        }
        self.cities.retain(|c| c.id != id);
        if self.province(home)?.capital == id {
            match self.largest_city(|p| p == home) {
                Some(heir) => self.province_mut(home)?.capital = heir,
                None => self.provinces.retain(|p| p.id != home),
            }
        }
        if let Some(realm) = self.realm_governed_from(id) {
            self.replace_capital(realm)?;
        }
        Ok(EditEffect::MovesLand)
    }

    fn split_province(&mut self, city: u32) -> Result<EditEffect, EngineError> {
        let &City {
            lat_deg,
            lon_deg,
            province: home,
            ..
        } = self.city(city)?;
        let old = self.province(home)?;
        if old.capital == city {
            return Err(invalid("this city has a province of its own already"));
        }
        let realm = old.realm;
        let id = self.found_province(city, (lat_deg, lon_deg), realm);
        self.city_mut(city)?.province = id;
        let keeps_realm = self.edits.province_realms.contains_key(&home);
        self.pin(|pins| {
            pins.province(id);
            if keeps_realm {
                pins.realm_of_province(id);
            }
        });
        Ok(EditEffect::MovesLand)
    }

    fn merge_provinces(&mut self, from: u32, into: u32) -> Result<EditEffect, EngineError> {
        if from == into {
            return Err(invalid("a province cannot join itself"));
        }
        self.province(from)?;
        let realm = self.province(into)?.realm;
        let mut joining = Vec::new();
        for city in self.cities.iter_mut().filter(|c| c.province == from) {
            city.province = into;
            joining.push(city.id);
        }
        self.provinces.retain(|p| p.id != from);
        let governed = joining
            .iter()
            .find_map(|&c| Some((c, self.realm_governed_from(c)?)));
        match governed {
            // A realm keeps its capital, which governs the province that it is in.
            Some((capital, id)) if realm == Some(id) => {
                self.province_mut(into)?.capital = capital;
            }
            Some((_, id)) => self.replace_capital(id)?,
            None => {}
        }
        self.pin(|pins| {
            pins.province(into);
            for city in joining {
                pins.province_of_city(city);
            }
        });
        Ok(EditEffect::MovesLand)
    }

    fn set_province_capital(&mut self, city: u32) -> Result<EditEffect, EngineError> {
        let home = self.city(city)?.province;
        let province = self.province_mut(home)?;
        let before = std::mem::replace(&mut province.capital, city);
        if let Some(realm) = self.realm_governed_from(before) {
            self.realm_mut(realm)?.capital = city;
        }
        self.pin(|pins| {
            pins.province(home);
            pins.province_of_city(before);
        });
        Ok(EditEffect::Done)
    }

    fn set_realm_capital(&mut self, city: u32) -> Result<EditEffect, EngineError> {
        let home = self.province(self.city(city)?.province)?;
        let realm = home
            .realm
            .ok_or_else(|| invalid("no realm rules this city"))?;
        self.govern_from(realm, city)?;
        self.pin(|pins| pins.realm(realm));
        Ok(EditEffect::Done)
    }

    /// Makes a city the capital of a realm and of the province that it is in.
    fn govern_from(&mut self, realm: u32, city: u32) -> Result<(), EngineError> {
        let home = self.city(city)?.province;
        self.province_mut(home)?.capital = city;
        self.realm_mut(realm)?.capital = city;
        Ok(())
    }

    /// Finds another capital for a realm that lost its own, or ends the realm.
    fn replace_capital(&mut self, realm: u32) -> Result<(), EngineError> {
        let provinces: Vec<u32> = self
            .provinces
            .iter()
            .filter(|p| p.realm == Some(realm))
            .map(|p| p.id)
            .collect();
        match self.largest_city(|p| provinces.contains(&p)) {
            Some(heir) => self.govern_from(realm, heir)?,
            None => self.dissolve_realm(realm),
        }
        Ok(())
    }

    fn create_realm(&mut self, city: u32) -> Result<EditEffect, EngineError> {
        if self.realm_governed_from(city).is_some() {
            return Err(invalid("this city is the capital of a realm already"));
        }
        let home = self.city(city)?.province;
        let effect = if self.province(home)?.capital == city {
            EditEffect::Done
        } else {
            self.split_province(city)?
        };
        let &City {
            lat_deg,
            lon_deg,
            province,
            ..
        } = self.city(city)?;
        let id = self.next_ids.realm;
        self.next_ids.realm += 1;
        let name = self.new_name(Named::Realm, (lat_deg, lon_deg));
        self.realms.push(Realm {
            id,
            capital: city,
            name,
            overlord: None,
            color: 0,
        });
        self.province_mut(province)?.realm = Some(id);
        let split = (province != home).then_some((province, home));
        self.settle_colors_for(&[id], split);
        self.pin(|pins| pins.realm_of_province(province));
        Ok(effect)
    }

    fn dissolve_realm(&mut self, id: u32) {
        for province in self.provinces.iter_mut().filter(|p| p.realm == Some(id)) {
            province.realm = None;
        }
        // The next run is free to give these provinces to anyone.
        self.edits
            .province_realms
            .retain(|_, realm| *realm != Some(id));
        self.realms.retain(|r| r.id != id);
        let mut freed = Vec::new();
        for vassal in self.realms.iter_mut().filter(|r| r.overlord == Some(id)) {
            vassal.overlord = None;
            freed.push(vassal.id);
        }
        self.settle_colors(&freed);
    }

    fn assign_province(&mut self, id: u32, realm: Option<u32>) -> Result<EditEffect, EngineError> {
        if let Some(realm) = realm {
            self.realm(realm)?;
        }
        let before = std::mem::replace(&mut self.province_mut(id)?.realm, realm);
        if let Some(before) = before.filter(|_| before != realm) {
            let capital = self.realm(before)?.capital;
            if self.city(capital)?.province == id {
                self.replace_capital(before)?;
            }
        }
        self.pin(|pins| pins.realm_of_province(id));
        Ok(EditEffect::Done)
    }

    fn set_color(&mut self, id: u32, color: u8) -> Result<EditEffect, EngineError> {
        if usize::from(color) >= REALM_COLORS.len() {
            return Err(invalid(format!("there is no color {color}")));
        }
        self.realm_mut(id)?.color = color;
        self.pin(|pins| {
            pins.realm(id);
            if let Some(fixed) = pins.edits.realms.iter_mut().find(|r| r.id == id) {
                fixed.color = Some(color);
            }
        });
        self.settle_colors(&[]);
        Ok(EditEffect::Done)
    }

    fn set_overlord(&mut self, id: u32, overlord: Option<u32>) -> Result<EditEffect, EngineError> {
        self.realm(id)?;
        let mut above = overlord;
        // Overlords never form a cycle, but a damaged project must not hang the app.
        for _ in 0..=self.realms.len() {
            let Some(next) = above else { break };
            if next == id {
                return Err(invalid("a realm cannot be a vassal of itself"));
            }
            above = self.realm(next)?.overlord;
        }
        let before = std::mem::replace(&mut self.realm_mut(id)?.overlord, overlord);
        let is_freed = before.is_some() && overlord.is_none();
        let freed = [id];
        self.settle_colors(if is_freed { &freed[..] } else { &[] });
        self.pin(|pins| pins.overlord(id));
        Ok(EditEffect::Done)
    }

    fn set_locked(&mut self, id: u32, locked: bool) -> Result<EditEffect, EngineError> {
        self.realm(id)?;
        if locked {
            self.edits.locked.insert(id);
        } else {
            self.edits.locked.remove(&id);
        }
        Ok(EditEffect::Done)
    }

    /// Gives the color of their overlord to all vassals without one that the user chose, and
    /// colors unlike those of their neighbours to the realms in `fresh`.
    fn settle_colors(&mut self, fresh: &[u32]) {
        self.settle_colors_for(fresh, None);
    }

    /// Like [`Self::settle_colors`], treating a newly split `(child, parent)` province pair as
    /// adjacent to the parent province and its border neighbours before borders are recomputed.
    fn settle_colors_for(&mut self, fresh: &[u32], split: Option<(u32, u32)>) {
        let index_of: HashMap<u32, usize> =
            self.realms.iter().map(|r| r.id).zip(0_usize..).collect();
        let overlord = |r: usize| index_of.get(&self.realms[r].overlord?).copied();
        let sovereigns = sovereigns(self.realms.len(), overlord);
        let chosen: HashMap<u32, u8> = self
            .edits
            .realms
            .iter()
            .filter_map(|r| Some((r.id, r.color?)))
            .collect();
        let kept: Vec<Option<u8>> = self
            .realms
            .iter()
            .map(|r| {
                let current = (!fresh.contains(&r.id)).then_some(r.color);
                chosen.get(&r.id).copied().or(current)
            })
            .collect();
        let contacts = self.domain_contacts(&index_of, &sovereigns, split);
        let colors = colors::choose(&contacts, &kept);
        for (realm, sovereign) in self.realms.iter_mut().zip(sovereigns) {
            realm.color = chosen.get(&realm.id).copied().unwrap_or(colors[sovereign]);
        }
    }

    /// Sovereign realms whose lands or coastal waters touch those of each realm, by index.
    fn domain_contacts(
        &self,
        index_of: &HashMap<u32, usize>,
        sovereigns: &[usize],
        split: Option<(u32, u32)>,
    ) -> Vec<BTreeMap<u32, Contact>> {
        let domain_of: HashMap<u32, usize> = self
            .provinces
            .iter()
            .filter_map(|p| Some((p.id, sovereigns[*index_of.get(&p.realm?)?])))
            .collect();
        let mut contacts = vec![BTreeMap::new(); sovereigns.len()];
        let mut connect = |a: usize, b: usize| {
            if a == b {
                return;
            }
            for (from, to) in [(a, b), (b, a)] {
                // The lines do not tell land from coastal waters, so all of them count alike.
                contacts[from].insert(crate::math::cell_u32(to), Contact { on_land: true });
            }
        };
        let split_domain = split.and_then(|(child, _)| domain_of.get(&child).copied());
        let parent_prov = split.map(|(_, parent)| parent);
        if let (Some(child), Some(parent)) = (
            split_domain,
            parent_prov.and_then(|p| domain_of.get(&p).copied()),
        ) {
            connect(child, parent);
        }
        for border in &self.borders {
            let beside = border
                .provinces
                .map(|p| p.and_then(|id| domain_of.get(&id).copied()));
            if let [Some(a), Some(b)] = beside {
                connect(a, b);
            }
            if let (Some(child), Some(parent)) = (split_domain, parent_prov) {
                for (here, there) in [(0, 1), (1, 0)] {
                    if border.provinces[here] == Some(parent)
                        && let Some(other) = beside[there]
                    {
                        connect(child, other);
                    }
                }
            }
        }
        contacts
    }
}

fn checked_name(name: &str) -> Result<String, EngineError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("a name cannot be empty"));
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(invalid(format!(
            "a name is one line of at most {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(name.to_owned())
}

fn check_place(
    (lat_deg, lon_deg): (f64, f64),
    is_dry: impl Fn(f64, f64) -> bool,
) -> Result<(), EngineError> {
    if !(-90.0..=90.0).contains(&lat_deg) || !(-180.0..=180.0).contains(&lon_deg) {
        return Err(invalid("this place is not on the globe"));
    }
    if !is_dry(lat_deg, lon_deg) {
        return Err(invalid("cities stand on dry land"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realms::{Border, RealmEdits, RealmIdCounters, RealmSettings};

    #[test]
    fn create_realm_from_non_capital_avoids_parent_and_neighbor_colors() {
        let count = REALM_COLORS.len();
        let realms: Vec<Realm> = (0..count)
            .map(|i| Realm {
                id: u32::try_from(i).unwrap(),
                capital: u32::try_from(i).unwrap(),
                name: format!("Realm {i}"),
                overlord: None,
                color: u8::try_from(i).unwrap(),
            })
            .collect();
        let mut cities: Vec<City> = (0..count)
            .map(|i| City {
                id: u32::try_from(i).unwrap(),
                lat_deg: 0.0,
                lon_deg: f64::from(u32::try_from(i).unwrap()),
                name: format!("City {i}"),
                population: 10_000.0,
                trade_population: 0.0,
                province: u32::try_from(i).unwrap(),
                site: SiteKind::Plain,
                people_nearby: 50_000.0,
                is_port: false,
                is_fixed: false,
                is_flooded: false,
            })
            .collect();
        let count_id = u32::try_from(count).unwrap();
        let non_capital_id = count_id;
        cities.push(City {
            id: non_capital_id,
            lat_deg: 0.5,
            lon_deg: 0.0,
            name: "Splitburg".to_string(),
            population: 5_000.0,
            trade_population: 0.0,
            province: 0,
            site: SiteKind::Plain,
            people_nearby: 25_000.0,
            is_port: false,
            is_fixed: false,
            is_flooded: false,
        });
        let provinces: Vec<Province> = (0..count)
            .map(|i| Province {
                id: u32::try_from(i).unwrap(),
                capital: u32::try_from(i).unwrap(),
                name: format!("Prov {i}"),
                realm: Some(u32::try_from(i).unwrap()),
                area_km2: 100_000.0,
                population: 50_000.0,
            })
            .collect();
        // Province 0 borders province 1 (color 1). With all 12 colors used once, the new domain
        // (index 12) would otherwise pick `(12 * 5) % 12 = 0`, matching parent realm 0.
        let borders = vec![Border {
            provinces: [Some(0), Some(1)],
            line: vec![[0.0, 0.5], [1.0, 0.5]],
        }];
        let mut saved = SavedRealms {
            settings: RealmSettings::default(),
            edits: RealmEdits::default(),
            input_hash: String::new(),
            outdated: false,
            revision: 0,
            next_ids: RealmIdCounters {
                city: non_capital_id + 1,
                province: count_id,
                realm: count_id,
            },
            cities,
            provinces,
            realms,
            borders,
            routes: Vec::new(),
        };
        let effect = saved
            .apply_edit(
                &RealmEdit::CreateRealm {
                    city: non_capital_id,
                },
                |_, _| true,
            )
            .unwrap();
        assert_eq!(effect, EditEffect::MovesLand);
        let new_realm = saved.realms.iter().find(|r| r.id == count_id).unwrap();
        assert_ne!(new_realm.color, 0, "must not match parent realm color");
        assert_ne!(new_realm.color, 1, "must not match parent neighbor color");
    }
}
