//! Puts the results of all stages together into the finished map, with IDs, names, and colors.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::error::EngineError;
use crate::grid::Grid;
use crate::math::cell_u32;

use super::ground::Ground;
use super::growth::{self, Realms, sovereigns};
use super::names::{Named, Namer};
use super::pipeline::{RunMode, elapsed_ms};
use super::provinces::{Catchment, ProvincePlan};
use super::routes::Link;
use super::settlements::Site;
use super::travel::NOBODY;
use super::{
    City, FixedRealm, NO_PROVINCE, PoliticalMap, Province, Realm, RealmEdits, RealmIdCounters,
    RealmTimings, Route, borders, colors, stretches,
};

/// Results of all stages, by index of city, province, and realm.
pub(super) struct Stages<'a> {
    pub(super) ground: &'a Ground,
    pub(super) sites: &'a [Site],
    pub(super) links: &'a [Link],
    pub(super) catchments: &'a [Catchment],
    pub(super) plan: &'a ProvincePlan,
    pub(super) ports: &'a [bool],
    pub(super) realms: &'a Realms,
    pub(super) edits: &'a RealmEdits,
    pub(super) seed: u64,
    pub(super) run: &'a RunMode<'a>,
}

/// The stages with what follows from the user's choices.
struct Assembly<'a> {
    stages: &'a Stages<'a>,
    ids: Ids,
    /// The user's realms, which come first. Those without a capital are left out.
    fixed_realms: Vec<&'a FixedRealm>,
}

/// IDs by index of city, province, and realm: their own if they are fixed, or ones not taken.
struct Ids {
    cities: Vec<u32>,
    provinces: Vec<u32>,
    realms: Vec<u32>,
}

impl Ids {
    fn new(stages: &Stages<'_>, fixed_realms: &[&FixedRealm]) -> Self {
        let edits = stages.edits;
        let free = edits.first_free_ids(stages.run.id_floor);
        let new_cities = (0..).map(|i: usize| free.city + cell_u32(i));
        let cities: Vec<u32> = edits
            .cities
            .iter()
            .map(|c| c.id)
            .chain(new_cities)
            .take(stages.sites.len())
            .collect();
        let province_at: HashMap<u32, u32> = edits
            .provinces
            .iter()
            .rev()
            .map(|p| (p.capital, p.id))
            .collect();
        let provinces = stages.plan.capitals.iter().zip(free.province..);
        let provinces = provinces
            .map(|(&seat, new)| province_at.get(&cities[seat]).copied().unwrap_or(new))
            .collect();
        let realms = (0..stages.realms.capitals.len()).zip(free.realm..);
        let realms = realms
            .map(|(i, new)| fixed_realms.get(i).map_or(new, |r| r.id))
            .collect();
        Self {
            cities,
            provinces,
            realms,
        }
    }
}

/// Draws the borders and describes everything on the map. Also returns the IDs that the next new
/// city, province, and realm get.
pub(super) fn finish_political_map(
    stages: &Stages<'_>,
    density: &[f32],
    province_owners: &[u32],
    city_cells: Vec<usize>,
    mut timings: RealmTimings,
) -> Result<(PoliticalMap, RealmIdCounters), EngineError> {
    let has_capital = |r: &&FixedRealm| stages.edits.cities.iter().any(|c| c.id == r.capital);
    let fixed_realms: Vec<&FixedRealm> = stages.edits.realms.iter().filter(has_capital).collect();
    let map = Assembly {
        stages,
        ids: Ids::new(stages, &fixed_realms),
        fixed_realms,
    };
    let grid = &stages.ground.grid;
    let (w, h) = (grid.geom.w, grid.geom.h);
    let province_of = Grid::from_par_fn(w, h, |x, y| {
        u16::try_from(province_owners[grid.geom.cell_at(y * w + x).0]).unwrap_or(NO_PROVINCE)
    })?;
    let start = Instant::now();
    let city_cells: HashSet<usize> = city_cells.into_iter().collect();
    let borders = borders::draw(stages.ground, &province_of, &city_cells, |i| {
        map.ids.provinces[i]
    });
    timings.borders_ms = elapsed_ms(start);
    // Names of cities come first, so that they stay the same when provinces or realms change.
    let mut namer = map.namer();
    let cities = map.cities(&mut namer);
    let provinces = map.provinces(&mut namer);
    let realm_list = map.realms(&mut namer, &map.colors(province_owners));
    let next_ids = stages.run.id_floor.past(
        map.ids.cities.iter().copied(),
        map.ids.provinces.iter().copied(),
        map.ids.realms.iter().copied(),
    );
    Ok((
        PoliticalMap {
            cities,
            routes: map.routes(),
            provinces,
            realms: realm_list,
            people_per_km2: Grid::from_par_fn(w, h, |x, y| {
                density[grid.geom.cell_at(y * w + x).0]
            })?,
            province_of,
            borders,
            timings,
        },
        next_ids,
    ))
}

impl Assembly<'_> {
    /// Gives names to everything that has none from the user.
    fn namer(&self) -> Namer {
        let cities = self.stages.edits.cities.iter().map(|c| &c.name);
        let provinces = self.stages.edits.provinces.iter().map(|p| &p.name);
        let realms = self.stages.edits.realms.iter().map(|r| &r.name);
        let chosen = cities.chain(provinces).chain(realms);
        Namer::new(self.stages.seed, chosen.filter_map(Option::as_deref))
    }

    fn cities(&self, namer: &mut Namer) -> Vec<City> {
        let city = |(i, site): (usize, &Site)| {
            let fixed = self.stages.edits.cities.get(i);
            let id = self.ids.cities[i];
            let (lat_deg, lon_deg) = self.city_lat_lon(i);
            let is_fixed = self
                .stages
                .run
                .existing
                .map_or(fixed.is_some(), |pinned| pinned.contains(&id));
            City {
                id,
                lat_deg,
                lon_deg,
                name: fixed
                    .and_then(|c| c.name.clone())
                    .unwrap_or_else(|| namer.name(Named::City, (lat_deg, lon_deg))),
                population: self.stages.catchments[i].city_population,
                trade_population: self.stages.catchments[i].trade_population,
                province: self.ids.provinces[self.stages.plan.province_of_city[i]],
                site: site.kind,
                people_nearby: site.people,
                is_port: self.stages.ports[i],
                is_fixed,
                is_flooded: self.stages.ground.water[site.cell],
            }
        };
        self.stages.sites.iter().enumerate().map(city).collect()
    }

    fn city_lat_lon(&self, index: usize) -> (f64, f64) {
        self.stages.edits.cities.get(index).map_or_else(
            || {
                self.stages
                    .ground
                    .city_lat_lon_deg(self.stages.sites[index].cell)
            },
            |c| (c.lat_deg, c.lon_deg),
        )
    }

    fn routes(&self) -> Vec<Route> {
        let city_cells: Vec<usize> = self.stages.sites.iter().map(|s| s.cell).collect();
        stretches::assemble_routes(
            self.stages.ground,
            self.stages.links,
            &city_cells,
            |i| self.city_lat_lon(i),
            |i| self.ids.cities[i],
        )
    }

    fn provinces(&self, namer: &mut Namer) -> Vec<Province> {
        let realm = |index: u32| (index != NOBODY).then(|| self.ids.realms[index as usize]);
        let province = |(i, territory): (usize, &growth::Territory)| {
            let capital = self.ids.cities[self.stages.plan.capitals[i]];
            let fixed = self
                .stages
                .edits
                .provinces
                .iter()
                .find(|p| p.capital == capital);
            Province {
                id: self.ids.provinces[i],
                capital,
                name: fixed.and_then(|p| p.name.clone()).unwrap_or_else(|| {
                    namer.name(
                        Named::Province,
                        self.city_lat_lon(self.stages.plan.capitals[i]),
                    )
                }),
                realm: realm(self.stages.realms.realm_of[i]),
                area_km2: territory.area_km2,
                population: territory.population,
            }
        };
        self.stages
            .plan
            .territories
            .iter()
            .enumerate()
            .map(province)
            .collect()
    }

    /// Color of each realm, by its index.
    fn colors(&self, province_owners: &[u32]) -> Vec<u8> {
        let overlord_of = &self.stages.realms.overlord_of;
        let sovereigns = sovereigns(overlord_of.len(), |r| overlord_of[r]);
        let mut domains = sovereigns.clone();
        domains.sort_unstable();
        domains.dedup();
        let domain_of = |realm: usize| domains.partition_point(|&d| d < sovereigns[realm]);
        let domain_of_province: Vec<u32> = self
            .stages
            .realms
            .realm_of
            .iter()
            .map(|&r| {
                if r == NOBODY {
                    r
                } else {
                    cell_u32(domain_of(r as usize))
                }
            })
            .collect();
        let domain_at: Vec<u32> = province_owners
            .iter()
            .map(|&p| {
                if p == NOBODY {
                    p
                } else {
                    domain_of_province[p as usize]
                }
            })
            .collect();
        let chosen = |realm: usize| self.fixed_realms.get(realm).and_then(|r| r.color);
        let kept: Vec<Option<u8>> = domains.iter().map(|&d| chosen(d)).collect();
        let colors = colors::assign(self.stages.ground, &domain_at, &kept);
        (0..sovereigns.len())
            .map(|r| chosen(r).unwrap_or(colors[domain_of(r)]))
            .collect()
    }

    fn realms(&self, namer: &mut Namer, colors: &[u8]) -> Vec<Realm> {
        let realm = |(i, &capital_prov): (usize, &usize)| {
            let capital = self.stages.plan.capitals[capital_prov];
            Realm {
                id: self.ids.realms[i],
                capital: self.ids.cities[capital],
                name: self
                    .fixed_realms
                    .get(i)
                    .and_then(|r| r.name.clone())
                    .unwrap_or_else(|| namer.name(Named::Realm, self.city_lat_lon(capital))),
                overlord: self.stages.realms.overlord_of[i].map(|o| self.ids.realms[o]),
                color: colors[i],
            }
        };
        self.stages
            .realms
            .capitals
            .iter()
            .enumerate()
            .map(realm)
            .collect()
    }
}
