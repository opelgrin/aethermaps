//! Ports where cargo changes between land and water.

use super::super::SiteKind;
use super::super::routes::{ExploratoryLink, find_group};
use super::super::settlements::Site;
use super::{BottleneckOrigin, Founding, Hit, cluster_hits, sort_hits};

/// How much less a port is worth at the edge of its cluster than at the anchor.
const DISTANCE_PENALTY: f64 = 0.15;

struct PortCluster {
    anchor: usize,
    /// Total deduplicated traffic across exploratory links transferring at this shore cluster.
    traffic: f64,
    links: Vec<usize>,
    /// Best buildable open port cell within `cluster_days`, if any.
    site_cell: Option<usize>,
    site_kind: SiteKind,
    site_bonus: f64,
    accepted: bool,
}

impl Founding<'_, '_> {
    /// Founds ports that trade sustains, then those that keep the exploratory network in one piece.
    pub(super) fn found_ports(
        &mut self,
        exploratory: &[ExploratoryLink],
        existing_ports: &[usize],
        city_count: usize,
    ) {
        let hits = self.port_hits(exploratory, existing_ports);
        let mut clusters = self.cluster_ports(&hits, existing_ports);
        let mut ports = existing_ports.to_vec();
        self.accept_trade_ports(&mut clusters, &mut ports);
        // An existing port near the anchor serves the cluster too.
        for cluster in clusters.iter_mut().filter(|c| !c.accepted) {
            cluster.accepted = self.is_near_port(cluster.anchor, existing_ports);
        }
        self.accept_connectivity_ports(&mut clusters, &mut ports, exploratory, city_count);
    }

    fn port_hits(&self, exploratory: &[ExploratoryLink], existing_ports: &[usize]) -> Vec<Hit> {
        let travel = &*self.travel;
        let mut is_existing_port = vec![false; travel.ground.grid.len()];
        for &c in existing_ports {
            is_existing_port[c] = true;
        }
        let mut hits = Vec::new();
        for (link_idx, link) in exploratory.iter().enumerate().filter(|(_, l)| l.has_water) {
            for pair in link.nodes.windows(2) {
                let land_node = match [pair[0], pair[1]].map(|n| travel.is_afloat(n)) {
                    [true, false] => pair[1],
                    [false, true] => pair[0],
                    _ => continue,
                };
                let cell = travel.cell_of(land_node);
                if !is_existing_port[cell] {
                    hits.push(Hit {
                        cell,
                        traffic: link.traffic,
                        link_idx,
                    });
                }
            }
        }
        sort_hits(&mut hits);
        hits
    }

    fn cluster_ports(&mut self, hits: &[Hit], existing_ports: &[usize]) -> Vec<PortCluster> {
        let cluster_days = self.cfg.cluster_days();
        let is_port_cell = self.hooks.is_port_cell;
        let mut out: Vec<PortCluster> = cluster_hits(hits, |anchors, cell| {
            let mut anchors = anchors.iter();
            anchors.position(|&anchor| self.are_near(anchor, cell, cluster_days))
        })
        .into_iter()
        .map(|cluster| {
            let chosen = self.best_site_near(
                cluster.anchor,
                cluster_days,
                |travel, cell| !existing_ports.contains(&cell) && is_port_cell(travel, cell),
                |bonus, days| bonus * (1.0 - DISTANCE_PENALTY * f64::from(days / cluster_days)),
            );
            PortCluster {
                anchor: cluster.anchor,
                traffic: cluster.traffic,
                links: cluster.links,
                site_cell: chosen.map(|(cell, ..)| cell),
                site_kind: chosen.map_or(SiteKind::Coast, |(_, kind, _)| kind),
                site_bonus: chosen.map_or(0.0, |(.., worth)| worth),
                accepted: false,
            }
        })
        .collect();
        out.sort_unstable_by(|a, b| {
            b.traffic
                .total_cmp(&a.traffic)
                .then(b.site_bonus.total_cmp(&a.site_bonus))
                .then(a.anchor.cmp(&b.anchor))
        });
        out
    }

    /// Trade-sustained population of a port where all of `traffic` changes between land and water.
    fn port_population(&self, traffic: f64) -> f64 {
        self.cfg.trade_cfg.city_population(traffic, traffic, true)
    }

    fn accept_trade_ports(&mut self, clusters: &mut [PortCluster], ports: &mut Vec<usize>) {
        let least = self.cfg.min_population;
        for cluster in clusters {
            let Some(cell) = cluster.site_cell else {
                continue;
            };
            if self.is_near_port(cell, ports) {
                cluster.accepted = true;
                continue;
            }
            let people = self.people_near(cell);
            let p_local = self.cfg.tier_share * people;
            let p_trade = self.port_population(cluster.traffic);
            // Step B only bypasses Step A spacing when trade itself contributes substantially, not
            // purely on unconsumed rural leftovers from a neighbouring city's market catchment.
            if p_trade >= least && p_local + p_trade >= least {
                self.found_port(cluster, cell, people, ports);
            }
        }
    }

    fn found_port(
        &mut self,
        cluster: &mut PortCluster,
        cell: usize,
        people: f64,
        ports: &mut Vec<usize>,
    ) {
        let site = Site {
            cell,
            kind: cluster.site_kind,
            people,
        };
        let p_trade = self.port_population(cluster.traffic);
        self.found(site, BottleneckOrigin::Port, p_trade);
        ports.push(cell);
        cluster.accepted = true;
    }

    /// Kruskal-style pass over the exploratory links, busiest first: founds the missing ports of
    /// every link that joins two groups of cities.
    fn accept_connectivity_ports(
        &mut self,
        clusters: &mut [PortCluster],
        ports: &mut Vec<usize>,
        exploratory: &[ExploratoryLink],
        city_count: usize,
    ) {
        let mut clusters_of_link: Vec<Vec<usize>> = vec![Vec::new(); exploratory.len()];
        for (ci, cluster) in clusters.iter().enumerate() {
            for &li in &cluster.links {
                clusters_of_link[li].push(ci);
            }
        }
        let mut busiest_first: Vec<usize> = (0..exploratory.len()).collect();
        busiest_first.sort_unstable_by(|&a, &b| {
            exploratory[b]
                .traffic
                .total_cmp(&exploratory[a].traffic)
                .then(a.cmp(&b))
        });
        let mut group: Vec<usize> = (0..city_count).collect();
        for &li in &busiest_first {
            let link = &exploratory[li];
            if !link.has_water || clusters_of_link[li].iter().all(|&ci| clusters[ci].accepted) {
                let [ga, gb] = link.cities.map(|c| find_group(&mut group, c));
                group[ga] = gb;
            }
        }
        for &li in &busiest_first {
            let [ga, gb] = exploratory[li].cities.map(|c| find_group(&mut group, c));
            let missing = || {
                let all = clusters_of_link[li].iter().copied();
                all.filter(|&ci| !clusters[ci].accepted)
            };
            if ga == gb || missing().any(|ci| clusters[ci].site_cell.is_none()) {
                continue;
            }
            for ci in missing().collect::<Vec<_>>() {
                let cluster = &mut clusters[ci];
                let Some(cell) = cluster.site_cell else {
                    continue;
                };
                if self.is_near_port(cell, ports) {
                    cluster.accepted = true;
                } else {
                    let people = self.people_near(cell);
                    self.found_port(cluster, cell, people, ports);
                }
            }
            group[ga] = gb;
        }
    }
}
