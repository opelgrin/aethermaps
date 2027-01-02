//! Connects cities, gates, towns, and villages by roads and boats.

use std::collections::HashMap;

use crate::realms::regional::clip::PointM;
use crate::realms::regional::project::ProjectedContext;
use crate::realms::regional::surface::RegionalSurface;
use crate::realms::regional::{RegionalEndpoint, RegionalSettlement, SettlementTier};
use crate::realms::routes::{
    self, LevelAnchor, Link, LockedLeg, PlaceNode, RouteConfig, TradeConfig, VirtualEdge,
};
use crate::realms::travel::Travel;
use crate::realms::{RouteLevel, RouteWay, SavedRealms, SiteKind};

/// Population of an external city that the world no longer has.
const UNKNOWN_CITY_POP: f64 = 10_000.0;

/// Shared graph state holding world cities, frame-edge gates, towns, villages, locked higher-tier
/// legs, and virtual external world city nodes.
pub(in crate::realms::regional) struct RegionalGraph {
    pub(super) places: Vec<PlaceNode>,
    /// What each place is.
    pub(super) endpoints: Vec<RegionalEndpoint>,
    /// Exact positions of the world cities and gates, which are the first places.
    pub(super) world_positions: Vec<PointM>,
    locked_legs: Vec<LockedLeg>,
    pub(in crate::realms::regional) external_pops: Vec<f64>,
    pub(in crate::realms::regional) virtual_edges: Vec<VirtualEdge>,
}

impl RegionalGraph {
    /// Places world cities and gates, and locks the world routes between them.
    pub(in crate::realms::regional) fn of_world(
        surface: &RegionalSurface,
        projected: &ProjectedContext<'_>,
        world: &SavedRealms,
    ) -> Self {
        let mut graph = Self {
            places: Vec::new(),
            endpoints: Vec::new(),
            world_positions: Vec::new(),
            locked_legs: Vec::new(),
            external_pops: Vec::new(),
            virtual_edges: Vec::new(),
        };
        let mut node_of_city: HashMap<u32, usize> = HashMap::new();
        for (anchor, at) in projected.cities.iter().zip(&projected.political.cities) {
            let city = anchor.city;
            node_of_city.insert(city.id, graph.places.len());
            graph.world_positions.push((at.east_m, at.north_m));
            graph.push_place(
                RegionalEndpoint::WorldCity(city.id),
                PlaceNode {
                    cell: anchor.cell,
                    population: city.population,
                    is_port: city.is_port || surface.is_port(anchor.cell),
                    gate_way: None,
                },
            );
        }
        let node_of_gate = graph.add_gates(surface, projected, world);
        graph.lock_world_legs(projected, &node_of_city, &node_of_gate);
        graph
    }

    fn push_place(&mut self, endpoint: RegionalEndpoint, node: PlaceNode) {
        self.endpoints.push(endpoint);
        self.places.push(node);
    }

    pub(super) fn push_settlement(&mut self, id: u32, cell: usize, population: f64, is_port: bool) {
        self.push_place(
            RegionalEndpoint::Regional(id),
            PlaceNode {
                cell,
                population,
                is_port,
                gate_way: None,
            },
        );
    }

    /// Adds a place for each gate, and returns it by external city and travel cell.
    fn add_gates(
        &mut self,
        surface: &RegionalSurface,
        projected: &ProjectedContext<'_>,
        world: &SavedRealms,
    ) -> HashMap<(u32, usize), usize> {
        let pop_by_id: HashMap<u32, f64> =
            world.cities.iter().map(|c| (c.id, c.population)).collect();
        let mut external_node: HashMap<u32, usize> = HashMap::new();
        let mut node_of_gate: HashMap<(u32, usize), usize> = HashMap::new();
        let mut edge_of_gate: HashMap<(u32, RouteWay, usize), usize> = HashMap::new();
        for gate in &projected.gates {
            let city = gate.external_city_id;
            let external_node = *external_node.entry(city).or_insert_with(|| {
                let pop = pop_by_id.get(&city).copied();
                self.external_pops.push(pop.unwrap_or(UNKNOWN_CITY_POP));
                self.external_pops.len() - 1
            });
            let key = (city, gate.way, gate.coarse_cell);
            if let Some(&edge) = edge_of_gate.get(&key) {
                let days = &mut self.virtual_edges[edge].days;
                *days = days.min(gate.remaining_days);
                continue;
            }
            let gate_node = self.places.len();
            node_of_gate.insert((city, gate.coarse_cell), gate_node);
            // Open-water sea gates remain locked anchors for world shipping lanes and carry
            // external city traffic into in-frame ports, without attracting direct spokes from
            // coastal villages.
            let is_port = gate.way == RouteWay::Boat && !surface.ground.water[gate.coarse_cell];
            self.world_positions.push(gate.map_m);
            self.push_place(
                RegionalEndpoint::WorldCity(city),
                PlaceNode {
                    cell: gate.coarse_cell,
                    population: 0.0,
                    is_port,
                    gate_way: Some(gate.way),
                },
            );
            edge_of_gate.insert(key, self.virtual_edges.len());
            self.virtual_edges.push(VirtualEdge {
                gate_node,
                external_node,
                days: gate.remaining_days,
            });
        }
        node_of_gate
    }

    fn lock_world_legs(
        &mut self,
        projected: &ProjectedContext<'_>,
        node_of_city: &HashMap<u32, usize>,
        node_of_gate: &HashMap<(u32, usize), usize>,
    ) {
        let node_at = |endpoint: RegionalEndpoint, cell: usize| match endpoint {
            RegionalEndpoint::WorldCity(id) => node_of_city
                .get(&id)
                .or_else(|| node_of_gate.get(&(id, cell)))
                .copied(),
            RegionalEndpoint::Regional(_) => None,
        };
        for leg in &projected.world_legs {
            let (Some(&first), Some(&last)) = (leg.cells.first(), leg.cells.last()) else {
                continue;
            };
            if let (Some(a), Some(b)) = (
                node_at(leg.endpoints[0], first),
                node_at(leg.endpoints[1], last),
            ) && a != b
            {
                self.locked_legs.push(LockedLeg {
                    nodes: [a, b],
                    days: leg.days,
                });
            }
        }
    }

    fn connect(
        &self,
        travel: &mut Travel<'_>,
        locked: &[LockedLeg],
        cfg: RouteConfig,
    ) -> Vec<Link> {
        for node in &self.places {
            if node.is_port && node.gate_way != Some(RouteWay::Road) {
                travel.harbour[node.cell] = true;
            }
        }
        routes::connect_network(
            travel,
            &self.places,
            locked,
            &self.external_pops,
            &self.virtual_edges,
            cfg,
        )
    }

    /// Links towns with each other and the world, and returns the land cells of their roads too.
    pub(super) fn connect_towns(&self, travel: &mut Travel<'_>) -> (Vec<Link>, Vec<bool>) {
        let links = self.connect(travel, &self.locked_legs, RouteConfig::regional_towns());
        let ground = travel.ground;
        let mut road_cells = vec![false; ground.grid.len()];
        let mut steps = Vec::new();
        for link in links.iter().filter(|l| l.way == RouteWay::Road) {
            for pair in link.cells.windows(2) {
                steps.push((pair[0], pair[1]));
                for &c in pair {
                    road_cells[c] |= !ground.water[c];
                }
            }
        }
        travel.mark_regional_road_steps(steps);
        (links, road_cells)
    }

    /// Links villages to everything before them, and ranks all links by their traffic.
    pub(super) fn connect_villages(
        &self,
        travel: &mut Travel<'_>,
        world: &SavedRealms,
        mut links: Vec<Link>,
    ) -> Vec<Link> {
        let mut locked = self.locked_legs.clone();
        locked.extend(links.iter().map(|link| LockedLeg {
            nodes: link.cities,
            days: link.days,
        }));
        let cfg = RouteConfig::regional_villages();
        links.extend(self.connect(travel, &locked, cfg));
        routes::assign_regional_levels(
            &mut links,
            self.places.len(),
            cfg,
            world_level_anchor(world),
        );
        links
    }

    /// People of each of `settlements`, the last places, who live off the trade on `links`, by
    /// the same rule as for world cities. `trade_of` is how trade feeds places of a tier.
    pub(super) fn trade_populations(
        &self,
        links: &[Link],
        settlements: &[RegionalSettlement],
        trade_of: impl Fn(SettlementTier) -> TradeConfig,
    ) -> Vec<f64> {
        let first = self.world_positions.len();
        let mut sites = vec![SiteKind::Plain; first];
        sites.extend(settlements.iter().map(|s| s.site));
        let is_port: Vec<bool> = self.places.iter().map(|p| p.is_port).collect();
        let cfg = |place: usize| {
            let tier = place.checked_sub(first).map(|i| settlements[i].tier);
            tier.map_or_else(TradeConfig::default, &trade_of)
        };
        routes::trade_populations(links, &sites, &is_port, cfg).split_off(first)
    }
}

/// World-anchored traffic thresholds (`0.15 × world Common median`) on the unified scale.
fn world_level_anchor(world: &SavedRealms) -> LevelAnchor {
    let median_common = |way: RouteWay| {
        let vals: Vec<f64> = world
            .routes
            .iter()
            .filter(|r| r.way == way && r.level == RouteLevel::Common)
            .map(|r| r.traffic)
            .collect();
        routes::median(&vals)
    };
    LevelAnchor {
        road_floor: 0.15 * median_common(RouteWay::Road),
        boat_floor: 0.15 * median_common(RouteWay::Boat),
    }
}
