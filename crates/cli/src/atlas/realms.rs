//! Maps of cities, routes, provinces, and realms, flat or seen from above a pole.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use aether_engine::palette::{
    CAPITAL_RGB, CITY_OUTLINE_RGB, CITY_RGB, EMPTY_LAND_RGB, LAKE_RGB, MAIN_ROAD_RGB, PEOPLE_STOPS,
    REALM_BORDER_RGB, REALM_CLASS_COLORS, REALM_COLORS, RIVER_ROUTE_RGB, ROAD_RGB, SEA_ROUTE_RGB,
    SEAT_RGB, ocean_tint, realm_class, sample_ramp,
};
use aether_engine::realms::{
    NO_PROVINCE, PoliticalMap, ProvinceFinder, ProvinceRow, Realm, RouteLevel, RouteWay, SiteKind,
    WaterSpanKind,
};
use aether_engine::{Grid, HydrologyMaps, wrap_lon_deg};
use anyhow::Result;
use image::{Rgba, RgbaImage};

use super::tectonics::light;
use super::{BG_COLOR, TEXT_MUTED, TEXT_PRIMARY, blend, central_gradient, fill_rect, opaque, save};
use crate::font::{draw_text, text_width};
use crate::palette::apply_shade;

const BORDER: Rgba<u8> = opaque(REALM_BORDER_RGB);
const COAST: Rgba<u8> = Rgba([46, 58, 74, 255]);
const RIVER: Rgba<u8> = Rgba([84, 134, 176, 255]);
const CITY: Rgba<u8> = opaque(CITY_OUTLINE_RGB);
/// Smallest river that is drawn (`m³/s`); boats can travel on it.
const RIVER_M3PS: f32 = 300.0;
const HEADER_PX: u32 = 34;

/// What a map shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RealmLayer {
    /// People that the land feeds.
    People,
    /// Cities, colored by why they are there.
    Cities,
    Routes,
    Provinces,
    Realms,
}

impl RealmLayer {
    pub(crate) const ALL: [Self; 5] = [
        Self::People,
        Self::Cities,
        Self::Routes,
        Self::Provinces,
        Self::Realms,
    ];

    pub(crate) const fn slug(self) -> &'static str {
        match self {
            Self::People => "people",
            Self::Cities => "cities",
            Self::Routes => "routes",
            Self::Provinces => "provinces",
            Self::Realms => "realms",
        }
    }
}

/// Part of the globe that a map shows.
#[derive(Debug, Clone, Copy)]
pub(crate) enum View {
    /// Equirectangular map around a center, `span_deg` of longitude wide and half as high.
    Flat {
        lat_deg: f64,
        lon_deg: f64,
        span_deg: f64,
    },
    /// Both poles side by side, out to 45 degrees.
    Poles,
}

impl View {
    pub(crate) const WORLD: Self = Self::Flat {
        lat_deg: 0.0,
        lon_deg: 0.0,
        span_deg: 360.0,
    };

    /// Latitude and longitude at a pixel of a map `width` pixels wide and half as high.
    fn place(self, x: f64, y: f64, width: f64) -> Option<(f64, f64)> {
        match self {
            Self::Flat {
                lat_deg,
                lon_deg,
                span_deg,
            } => {
                let lat = lat_deg + (0.25 - y / width) * span_deg;
                let lon = lon_deg + (x / width - 0.5) * span_deg;
                (lat.abs() < 90.0).then(|| (lat, wrap_lon_deg(lon)))
            }
            Self::Poles => {
                let half = 0.5 * width;
                let north = x < half;
                let (dx, dy) = (x % half / half - 0.5, y / half - 0.5);
                let away_deg = 90.0 * dx.hypot(dy);
                let lat = 90.0 - away_deg;
                let lon = dx.atan2(if north { dy } else { -dy }).to_degrees();
                (away_deg < 45.0).then_some((if north { lat } else { -lat }, lon))
            }
        }
    }

    /// Pixel of a place, which may lie outside a flat map.
    fn pixel(self, lat: f64, lon: f64, width: f64) -> Option<(f64, f64)> {
        match self {
            Self::Flat {
                lat_deg,
                lon_deg,
                span_deg,
            } => Some((
                (wrap_lon_deg(lon - lon_deg) / span_deg + 0.5) * width,
                (0.25 - (lat - lat_deg) / span_deg) * width,
            )),
            Self::Poles => {
                let half = 0.5 * width;
                let r = (90.0 - lat.abs()) / 90.0;
                let (sin, cos) = lon.to_radians().sin_cos();
                let (left, down) = if lat > 0.0 { (0.0, cos) } else { (half, -cos) };
                (r < 0.5).then_some((left + (0.5 + r * sin) * half, (0.5 + r * down) * half))
            }
        }
    }

    /// How much larger things are than on a map of the whole world.
    const fn magnification(self) -> f64 {
        match self {
            Self::Flat { span_deg, .. } => 360.0 / span_deg,
            Self::Poles => 2.0,
        }
    }
}

/// A world with its political map.
#[derive(Clone, Copy)]
pub(crate) struct RealmMaps<'a> {
    pub(crate) elevation_m: &'a Grid<f32>,
    pub(crate) hydrology: &'a HydrologyMaps,
    pub(crate) political: &'a PoliticalMap,
}

/// Draws one map of `width` pixels with a title and a legend.
pub(crate) fn render_realm_map(
    maps: RealmMaps<'_>,
    layer: RealmLayer,
    view: View,
    width: u32,
    title: &str,
    out: &Path,
) -> Result<()> {
    save(&draw(maps, layer, view, width, title), out)
}

/// Draws all layers of one world below each other in two columns.
pub(crate) fn render_realm_atlas(
    maps: RealmMaps<'_>,
    panel_width: u32,
    title: &str,
    out: &Path,
) -> Result<()> {
    let panel_height = HEADER_PX + panel_width / 2;
    let mut img = RgbaImage::from_pixel(2 * panel_width + 8, 3 * (panel_height + 8), BG_COLOR);
    let panels = RealmLayer::ALL
        .map(|layer| (layer, View::WORLD))
        .into_iter()
        .chain([(RealmLayer::Realms, View::Poles)]);
    for (i, (layer, view)) in (0_u32..).zip(panels) {
        let name = if matches!(view, View::Poles) {
            "poles"
        } else {
            layer.slug()
        };
        let panel = draw(maps, layer, view, panel_width, &format!("{title} / {name}"));
        let corner = (i % 2 * (panel_width + 8), i / 2 * (panel_height + 8));
        image::imageops::replace(&mut img, &panel, corner.0.into(), corner.1.into());
    }
    save(&img, out)
}

fn draw(maps: RealmMaps<'_>, layer: RealmLayer, view: View, width: u32, title: &str) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, width / 2 + HEADER_PX, BG_COLOR);
    draw_text(&mut img, 6, 5, title, 1, TEXT_PRIMARY);
    draw_legend(&mut img, layer);
    let mut canvas = Canvas { img, view, width };
    let fills = Fills::new(maps.political, layer);
    canvas.draw_ground(maps, layer, &fills);
    if matches!(layer, RealmLayer::Provinces | RealmLayer::Realms) {
        canvas.draw_borders(maps, layer, &fills);
    }
    if layer != RealmLayer::People {
        canvas.draw_routes(maps.political, layer);
        canvas.draw_cities(maps.political, layer);
    }
    canvas.img
}

/// Colors, realms, and sovereign domains by index of the province.
struct Fills {
    /// Index of each province by its id.
    index: HashMap<u32, usize>,
    finder: ProvinceFinder,
    color: Vec<Option<[u8; 3]>>,
    realm: Vec<Option<u32>>,
    sovereign: Vec<Option<u32>>,
}

impl Fills {
    fn new(map: &PoliticalMap, layer: RealmLayer) -> Self {
        let overlord_of: HashMap<u32, Option<u32>> =
            map.realms.iter().map(|r| (r.id, r.overlord)).collect();
        let realm: Vec<Option<u32>> = map.provinces.iter().map(|p| p.realm).collect();
        let sovereign: Vec<Option<u32>> = realm
            .iter()
            .map(|r| r.map(|id| overlord_of.get(&id).copied().flatten().unwrap_or(id)))
            .collect();
        let realms: HashMap<u32, &Realm> = map.realms.iter().map(|r| (r.id, r)).collect();
        let color = if layer == RealmLayer::Realms {
            let fill = |id: u32| {
                let class = realm_class(realms[&id].color, realms[&id].overlord.is_some());
                REALM_CLASS_COLORS[usize::from(class)]
            };
            realm.iter().map(|r| r.map(fill)).collect()
        } else {
            color_provinces(map).into_iter().map(Some).collect()
        };
        Self {
            index: map.provinces.iter().map(|p| p.id).zip(0..).collect(),
            finder: ProvinceFinder::new(&map.borders),
            color,
            realm,
            sovereign,
        }
    }
}

/// Gives provinces that touch different colors.
fn color_provinces(map: &PoliticalMap) -> Vec<[u8; 3]> {
    let grid = &map.province_of;
    let mut near = vec![BTreeSet::new(); map.provinces.len()];
    let province_at = |x: usize, y: usize| {
        let province = *grid.get(x % grid.width(), y.min(grid.height() - 1));
        (province != NO_PROVINCE).then_some(usize::from(province))
    };
    for y in 0..grid.height() {
        for x in 0..grid.width() {
            let Some(a) = province_at(x, y) else { continue };
            for b in [province_at(x + 1, y), province_at(x, y + 1)]
                .into_iter()
                .flatten()
                .filter(|&b| b != a)
            {
                near[a].insert(b);
                near[b].insert(a);
            }
        }
    }
    let mut chosen: Vec<usize> = Vec::with_capacity(near.len());
    for (province, others) in near.iter().enumerate() {
        let mut uses = [0_u32; REALM_COLORS.len()];
        for color in others.iter().filter_map(|&o| chosen.get(o)) {
            uses[*color] += 1;
        }
        // Start at a different color each time, so that all of them appear.
        let color = (0..REALM_COLORS.len())
            .map(|k| (province * 5 + k) % REALM_COLORS.len())
            .min_by_key(|&c| uses[c])
            .unwrap_or(0);
        chosen.push(color);
    }
    chosen.into_iter().map(|c| REALM_COLORS[c]).collect()
}

struct Canvas {
    img: RgbaImage,
    view: View,
    width: u32,
}

impl Canvas {
    fn draw_ground(&mut self, maps: RealmMaps<'_>, layer: RealmLayer, fills: &Fills) {
        let place = |x: u32, y: u32| {
            let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            self.view.place(x, y, f64::from(self.width))
        };
        let cell =
            |x: u32, y: u32| place(x, y).map(|(lat, lon)| maps.elevation_m.nearest_cell(lat, lon));
        let has_provinces = matches!(layer, RealmLayer::Provinces | RealmLayer::Realms);
        let mut pixels = Vec::new();
        for y in 0..self.width / 2 {
            // Every place in a row of a flat map has the same latitude.
            let mut row: Option<(f64, ProvinceRow)> = None;
            for x in 0..self.width {
                let (Some(at), Some((lat, lon))) = (cell(x, y), place(x, y)) else {
                    continue;
                };
                let province = has_provinces.then(|| {
                    if !matches!(&row, Some((row_lat, _)) if row_lat.to_bits() == lat.to_bits()) {
                        row = Some((lat, fills.finder.row(lat)));
                    }
                    let id = row.as_ref()?.1.at(lon)?;
                    fills.index.get(&id).copied()
                });
                let mut color = ground_color(maps, layer, province.flatten(), fills, at);
                let next = [cell(x + 1, y), cell(x, y + 1)];
                let is_water = is_water(maps, at);
                if next
                    .into_iter()
                    .flatten()
                    .any(|other| is_water != self::is_water(maps, other))
                {
                    color = blend(color, COAST, 0.75);
                }
                pixels.push((x, y, color));
            }
        }
        for (x, y, color) in pixels {
            self.img.put_pixel(x, y + HEADER_PX, color);
        }
    }

    /// Draws the border lines where they run over land.
    fn draw_borders(&mut self, maps: RealmMaps<'_>, layer: RealmLayer, fills: &Fills) {
        let width = f64::from(self.width);
        let mut pixels: BTreeMap<(u32, u32), f32> = BTreeMap::new();
        for border in &maps.political.borders {
            let [a, b] = border
                .provinces
                .map(|id| id.and_then(|id| fills.index.get(&id).copied()));
            let differs = |of: &[Option<u32>]| a.and_then(|p| of[p]) != b.and_then(|p| of[p]);
            let alpha = if layer == RealmLayer::Provinces || differs(&fills.sovereign) {
                0.85
            } else if differs(&fills.realm) {
                0.55
            } else {
                0.25
            };
            for pair in border.line.windows(2) {
                let [a, b] = [pair[0], pair[1]]
                    .map(|[lat, lon]| self.view.pixel(f64::from(lat), f64::from(lon), width));
                let (Some(a), Some(b)) = (a, b) else { continue };
                for_each_pixel(a, b, self.width, |x, y| {
                    let place = self
                        .view
                        .place(f64::from(x) + 0.5, f64::from(y) + 0.5, width);
                    let on_land = place.is_some_and(|(lat, lon)| {
                        !is_water(maps, maps.elevation_m.nearest_cell(lat, lon))
                    });
                    if on_land {
                        let slot = pixels.entry((x, y)).or_insert(alpha);
                        *slot = slot.max(alpha);
                    }
                });
            }
        }
        for ((x, y), alpha) in pixels {
            let under = *self.img.get_pixel(x, y + HEADER_PX);
            self.img
                .put_pixel(x, y + HEADER_PX, blend(under, BORDER, alpha));
        }
    }

    fn draw_routes(&mut self, map: &PoliticalMap, layer: RealmLayer) {
        if layer == RealmLayer::Provinces {
            return;
        }
        let strength = if layer == RealmLayer::Routes {
            0.95
        } else {
            0.35
        };
        // Draw weaker routes first, then Main routes, deduplicating shared edges at max level.
        let mut order: Vec<usize> = (0..map.routes.len()).collect();
        order.sort_by_key(|&i| map.routes[i].level);
        for idx in order {
            let route = &map.routes[idx];
            let radius = i32::from(route.level == RouteLevel::Main);
            let mut span_idx = 0;
            for (vi, pair) in route.line.windows(2).enumerate() {
                while span_idx + 1 < route.water_spans.len()
                    && usize::try_from(route.water_spans[span_idx + 1].start).unwrap_or(usize::MAX)
                        <= vi
                {
                    span_idx += 1;
                }
                let color = match route.way {
                    RouteWay::Road => opaque(if route.level == RouteLevel::Main {
                        MAIN_ROAD_RGB
                    } else {
                        ROAD_RGB
                    }),
                    RouteWay::Boat => {
                        let wk = route
                            .water_spans
                            .get(span_idx)
                            .map_or(WaterSpanKind::OpenWater, |s| s.kind);
                        opaque(if wk == WaterSpanKind::River {
                            RIVER_ROUTE_RGB
                        } else {
                            SEA_ROUTE_RGB
                        })
                    }
                };
                let [a, b] = [pair[0], pair[1]].map(|[lat, lon]| {
                    self.view
                        .pixel(f64::from(lat), f64::from(lon), f64::from(self.width))
                });
                if let (Some(a), Some(b)) = (a, b) {
                    self.line(a, b, radius, color, strength);
                }
            }
        }
    }

    fn draw_cities(&mut self, map: &PoliticalMap, layer: RealmLayer) {
        let capitals: BTreeSet<u32> = map.realms.iter().map(|r| r.capital).collect();
        let seats: BTreeSet<u32> = map.provinces.iter().map(|p| p.capital).collect();
        for city in &map.cities {
            let is_capital = layer == RealmLayer::Realms && capitals.contains(&city.id);
            let is_seat = matches!(layer, RealmLayer::Realms | RealmLayer::Provinces)
                && seats.contains(&city.id);
            let fill = match layer {
                RealmLayer::Cities => opaque(site_color(city.site)),
                _ if is_capital => opaque(CAPITAL_RGB),
                _ if is_seat => opaque(SEAT_RGB),
                _ => opaque(CITY_RGB),
            };
            // Dots cover about the same ground at every width of the map.
            let zoom = f64::from(self.width) / 1_024.0 * self.view.magnification().sqrt();
            let role_scale = if is_capital {
                1.15
            } else if is_seat {
                1.0
            } else {
                0.8
            };
            let radius = zoom * role_scale * (0.7 + (city.population / 5.0e5).sqrt().min(2.0));
            let width = f64::from(self.width);
            let Some(center) = self.view.pixel(city.lat_deg, city.lon_deg, width) else {
                continue;
            };
            self.dot(center, radius + 0.7, CITY, 1.0);
            self.dot(center, radius, fill, 1.0);
        }
    }

    fn dot(&mut self, (cx, cy): (f64, f64), radius: f64, color: Rgba<u8>, alpha: f32) {
        let reach = radius.ceil();
        let mut y = (cy - reach).floor();
        while y <= cy + reach {
            let mut x = (cx - reach).floor();
            while x <= cx + reach {
                if (x + 0.5 - cx).hypot(y + 0.5 - cy) <= radius {
                    self.put(x, y, color, alpha);
                }
                x += 1.0;
            }
            y += 1.0;
        }
    }

    fn line(&mut self, a: (f64, f64), b: (f64, f64), radius: i32, color: Rgba<u8>, alpha: f32) {
        let steps = (a.0 - b.0).abs().max((a.1 - b.1).abs()).ceil().max(1.0);
        if steps > 0.25 * f64::from(self.width) {
            // The line leaves the map on one side and returns on the other.
            return;
        }
        let mut k = 0.0;
        while k < steps {
            let t = k / steps;
            let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            for side in 0..=radius {
                self.put(x + f64::from(side), y, color, alpha);
                self.put(x, y + f64::from(side), color, alpha);
            }
            k += 1.0;
        }
    }

    fn put(&mut self, x: f64, y: f64, color: Rgba<u8>, alpha: f32) {
        if x < 0.0 || y < 0.0 || x >= f64::from(self.width) || y >= f64::from(self.width / 2) {
            return;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked against the size of the map"
        )]
        let (x, y) = (x as u32, y as u32 + HEADER_PX);
        let under = *self.img.get_pixel(x, y);
        self.img.put_pixel(x, y, blend(under, color, alpha));
    }
}

fn is_water(maps: RealmMaps<'_>, (x, y): (usize, usize)) -> bool {
    *maps.elevation_m.get(x, y) < 0.0 || *maps.hydrology.lake_mask.get(x, y) != 0
}

/// Calls `visit` with the pixels between two points of a map, leaving out those outside it.
fn for_each_pixel(a: (f64, f64), b: (f64, f64), width: u32, mut visit: impl FnMut(u32, u32)) {
    let steps = (a.0 - b.0).abs().max((a.1 - b.1).abs()).ceil().max(1.0);
    if steps > 0.25 * f64::from(width) {
        // The line leaves the map on one side and returns on the other.
        return;
    }
    let mut k = 0.0;
    while k < steps {
        let t = k / steps;
        let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        if x >= 0.0 && y >= 0.0 && x < f64::from(width) && y < f64::from(width / 2) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked against the size of the map"
            )]
            visit(x as u32, y as u32);
        }
        k += 1.0;
    }
}

fn ground_color(
    maps: RealmMaps<'_>,
    layer: RealmLayer,
    province: Option<usize>,
    fills: &Fills,
    (x, y): (usize, usize),
) -> Rgba<u8> {
    let elevation = maps.elevation_m;
    let elev_m = *elevation.get(x, y);
    if elev_m < 0.0 {
        return opaque(ocean_tint(elev_m));
    }
    if *maps.hydrology.lake_mask.get(x, y) != 0 {
        return opaque(LAKE_RGB);
    }
    let fill = match layer {
        RealmLayer::People => sample_ramp(&PEOPLE_STOPS, *maps.political.people_per_km2.get(x, y)),
        RealmLayer::Provinces | RealmLayer::Realms => {
            let color = province.and_then(|p| fills.color[p]);
            color.unwrap_or(EMPTY_LAND_RGB)
        }
        RealmLayer::Cities | RealmLayer::Routes => EMPTY_LAND_RGB,
    };
    let dy_m = elevation.dy_m();
    let (right, down) = central_gradient(elevation, x, y, elevation.dx_m(y).max(0.25 * dy_m), dy_m);
    let color = apply_shade(fill, light(elev_m, right, down));
    let discharge = *maps.hydrology.discharge_m3ps.get(x, y);
    if discharge >= RIVER_M3PS && layer != RealmLayer::People {
        let strength = 0.45 + 0.2 * (discharge / RIVER_M3PS).log10().min(2.0);
        return blend(color, RIVER, strength);
    }
    color
}

const SITES: [(SiteKind, &str, [u8; 3]); 9] = [
    (SiteKind::Plain, "PLAIN", [240, 236, 224]),
    (SiteKind::Pass, "PASS", [150, 90, 50]),
    (SiteKind::Coast, "COAST", [150, 200, 232]),
    (SiteKind::ShelteredCoast, "SHELTERED COAST", [60, 120, 220]),
    (SiteKind::LakeShore, "LAKE", [80, 210, 200]),
    (SiteKind::River, "RIVER", [130, 190, 90]),
    (
        SiteKind::HeadOfNavigation,
        "HEAD OF NAVIGATION",
        [240, 200, 60],
    ),
    (SiteKind::Confluence, "CONFLUENCE", [232, 130, 40]),
    (SiteKind::RiverMouth, "RIVER MOUTH", [220, 50, 60]),
];

fn site_color(kind: SiteKind) -> [u8; 3] {
    let colors: HashMap<SiteKind, [u8; 3]> = SITES.iter().map(|s| (s.0, s.2)).collect();
    colors[&kind]
}

fn draw_legend(img: &mut RgbaImage, layer: RealmLayer) {
    let entries: Vec<(String, [u8; 3])> = match layer {
        RealmLayer::People => PEOPLE_STOPS
            .iter()
            .map(|(v, c)| (format!("{v:.0}/KM2"), *c))
            .collect(),
        RealmLayer::Cities => SITES.iter().map(|s| (s.1.to_string(), s.2)).collect(),
        RealmLayer::Routes => [
            (MAIN_ROAD_RGB, "MAIN ROAD"),
            (ROAD_RGB, "ROAD"),
            (RIVER_ROUTE_RGB, "RIVER ROUTE"),
            (SEA_ROUTE_RGB, "SEA ROUTE"),
        ]
        .iter()
        .map(|&(rgb, name)| (name.to_string(), rgb))
        .collect(),
        RealmLayer::Provinces => vec![
            ("BELONGS TO NOBODY".to_string(), EMPTY_LAND_RGB),
            ("SEAT".to_string(), SEAT_RGB),
            ("CITY".to_string(), CITY_RGB),
        ],
        RealmLayer::Realms => vec![
            ("BELONGS TO NOBODY".to_string(), EMPTY_LAND_RGB),
            ("CAPITAL".to_string(), CAPITAL_RGB),
            ("SEAT".to_string(), SEAT_RGB),
            ("CITY".to_string(), CITY_RGB),
        ],
    };
    let mut x = 6;
    for (name, color) in entries {
        fill_rect(img, x, 18, 9, 9, opaque(color));
        draw_text(img, x + 13, 19, &name, 1, TEXT_MUTED);
        x += 13 + text_width(&name, 1) + 12;
    }
}
