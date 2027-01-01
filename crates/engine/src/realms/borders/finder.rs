//! Tells which province a place belongs to, from the border lines alone.

use crate::grid::wrap_lon_deg;
use crate::realms::grid::floor_index;

use super::Border;

/// Bands of latitude that border pieces are sorted into.
const BANDS: usize = 2_048;

/// A straight piece of a border with the provinces north and south, or west and east, of it.
#[derive(Debug, Clone, Copy)]
struct Piece {
    from: (f64, f64),
    to: (f64, f64),
    /// Way from one end to the other (`deg` north and east).
    way: (f64, f64),
    /// Provinces to the left and right.
    beside: [Option<u32>; 2],
}

/// Finds provinces from the border lines, so that fills and clicks end exactly at the borders.
#[derive(Debug, Clone)]
pub struct ProvinceFinder {
    pieces: Vec<Piece>,
    /// Pieces that reach into each band, from north to south.
    bands: Vec<Vec<u32>>,
}

/// Provinces along one parallel.
#[derive(Debug, Clone, PartialEq)]
pub struct ProvinceRow {
    /// Longitude (`deg`) of each border from west to east, with the provinces west and east of it.
    borders: Vec<(f64, [Option<u32>; 2])>,
    /// Province of the whole parallel if no border crosses it.
    alone: Option<u32>,
}

impl ProvinceFinder {
    #[must_use]
    pub fn new(borders: &[Border]) -> Self {
        let mut pieces = Vec::new();
        let mut bands = vec![Vec::new(); BANDS];
        for border in borders {
            for pair in border.line.windows(2) {
                let [from, to] = [pair[0], pair[1]].map(|p| p.map(f64::from));
                let piece = Piece {
                    from: (from[0], from[1]),
                    to: (to[0], to[1]),
                    way: (to[0] - from[0], wrap_lon_deg(to[1] - from[1])),
                    beside: border.provinces,
                };
                let [first, last] = [from[0].max(to[0]), from[0].min(to[0])].map(band);
                for band in &mut bands[first..=last] {
                    band.push(crate::math::cell_u32(pieces.len()));
                }
                pieces.push(piece);
            }
        }
        Self { pieces, bands }
    }

    /// Id of the province at a place (`deg`), or `None` where nobody rules.
    #[must_use]
    pub fn at(&self, lat_deg: f64, lon_deg: f64) -> Option<u32> {
        self.row(lat_deg).at(lon_deg)
    }

    /// Provinces along the parallel at `lat_deg`, to look up many places at once.
    #[must_use]
    pub fn row(&self, lat_deg: f64) -> ProvinceRow {
        // Longitude, way east for every degree north, and provinces of each border.
        let mut crossed: Vec<(f64, f64, [Option<u32>; 2])> = self.bands[band(lat_deg)]
            .iter()
            .filter_map(|&i| {
                let piece = &self.pieces[i as usize];
                // An end on the parallel counts as south of it, so that a line is crossed once
                // where two of its pieces meet.
                let is_north = |end: (f64, f64)| end.0 > lat_deg;
                if is_north(piece.from) == is_north(piece.to) {
                    return None;
                }
                let east_per_north = piece.way.1 / piece.way.0;
                let on_parallel = |end: (f64, f64)| end.0.total_cmp(&lat_deg).is_eq();
                let lon = if on_parallel(piece.from) {
                    piece.from.1
                } else if on_parallel(piece.to) {
                    piece.to.1
                } else {
                    piece.from.1 + east_per_north * (lat_deg - piece.from.0)
                };
                let [left, right] = piece.beside;
                let sides = if piece.way.0 > 0.0 {
                    [left, right]
                } else {
                    [right, left]
                };
                Some((wrap_lon_deg(lon), east_per_north, sides))
            })
            .collect();
        // Borders that meet on the parallel are in the order in which they leave it to the north.
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let borders: Vec<_> = crossed.into_iter().map(|(lon, _, p)| (lon, p)).collect();
        let alone = if borders.is_empty() {
            self.on_meridian(lat_deg)
        } else {
            None
        };
        ProvinceRow { borders, alone }
    }

    /// Province at `lat_deg` on one meridian, from the closest border north or south.
    fn on_meridian(&self, lat_deg: f64) -> Option<u32> {
        /// Any meridian will do; this one passes through no corner of a raster.
        const LON_DEG: f64 = 0.123_456_7;
        let crossed = self.pieces.iter().filter_map(|piece| {
            let west = wrap_lon_deg(piece.from.1 - LON_DEG);
            if (west > 0.0) == (west + piece.way.1 > 0.0) {
                return None;
            }
            let lat = piece.from.0 - piece.way.0 * west / piece.way.1;
            let [left, right] = piece.beside;
            let (north, south) = if piece.way.1 > 0.0 {
                (left, right)
            } else {
                (right, left)
            };
            Some((
                (lat - lat_deg).abs(),
                if lat > lat_deg { south } else { north },
            ))
        });
        crossed.min_by(|a, b| a.0.total_cmp(&b.0))?.1
    }
}

impl ProvinceRow {
    /// Id of the province at `lon_deg`, or `None` where nobody rules.
    #[must_use]
    pub fn at(&self, lon_deg: f64) -> Option<u32> {
        let lon = wrap_lon_deg(lon_deg);
        let passed = self.borders.partition_point(|b| b.0 <= lon);
        // West of the first border lies what is east of the last one.
        let border = passed
            .checked_sub(1)
            .map_or_else(|| self.borders.last(), |i| self.borders.get(i));
        border.map_or(self.alone, |b| b.1[1])
    }

    /// Whether neighbouring borders agree on the province between them.
    #[must_use]
    pub fn is_consistent(&self) -> bool {
        let next = self.borders.iter().cycle().skip(1);
        self.borders.iter().zip(next).all(|(a, b)| a.1[1] == b.1[0])
    }
}

fn band(lat_deg: f64) -> usize {
    floor_index((90.0 - lat_deg) / 180.0 * BANDS as f64, BANDS)
}
