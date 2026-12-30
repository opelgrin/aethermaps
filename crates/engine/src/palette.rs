//! Shared cartographic colormaps and RGB blending helpers for AetherMaps.
//!
//! The single source of truth for every colour scale: `aether-engine` PNG renders, `aether-cli`
//! validation atlases, and (through the generated `ui/src/lib/palette.generated.ts`) the editor's
//! GPU lookup tables.

pub use crate::climate_25d::SEA_ICE_THRESHOLD_C;
use crate::climate_25d::ocean::is_sea_ice;

/// Default ocean background color (`#162234`) for categorical rasters.
pub const OCEAN_FILL_RGB: [u8; 3] = [22, 34, 52];

#[inline]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped byte channel in 0..=255"
)]
const fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// Scales an RGB triple by `factor`, clamping each channel to `0..=255`.
#[inline]
#[must_use]
pub fn scale_rgb(rgb: [u8; 3], factor: f32) -> [u8; 3] {
    [
        clamp_u8(f32::from(rgb[0]) * factor),
        clamp_u8(f32::from(rgb[1]) * factor),
        clamp_u8(f32::from(rgb[2]) * factor),
    ]
}

/// Linearly blends two RGB triples by `t` clamped to `[0.0, 1.0]`.
#[inline]
#[must_use]
pub fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        clamp_u8(f32::from(a[0]) + (f32::from(b[0]) - f32::from(a[0])) * t),
        clamp_u8(f32::from(a[1]) + (f32::from(b[1]) - f32::from(a[1])) * t),
        clamp_u8(f32::from(a[2]) + (f32::from(b[2]) - f32::from(a[2])) * t),
    ]
}

/// Evaluates a piecewise-linear RGB colormap ramp at `val`.
#[must_use]
pub fn sample_ramp(stops: &[(f32, [u8; 3])], val: f32) -> [u8; 3] {
    let Some(&(first_x, first_c)) = stops.first() else {
        return OCEAN_FILL_RGB;
    };
    if val <= first_x {
        return first_c;
    }
    for pair in stops.windows(2) {
        let (x0, c0) = pair[0];
        let (x1, c1) = pair[1];
        if val <= x1 {
            let t = ((val - x0) / (x1 - x0).max(1e-6)).clamp(0.0, 1.0);
            return blend_rgb(c0, c1, t);
        }
    }
    stops.last().map_or(OCEAN_FILL_RGB, |&(_, c)| c)
}

/// One piecewise-linear colormap stop: `(value, [r, g, b])`.
pub type Stop = (f32, [u8; 3]);

// ---------------------------------------------------------------------------------------------
// Palette specification.
//
// Every colour in this file lives in one of the public consts below. The UI never keeps its own
// copy: `aether-cli palette-ts` emits `ui/src/lib/palette.generated.ts` from these consts, and a
// test in `aether-cli` fails when that file is stale.
// ---------------------------------------------------------------------------------------------

/// Bathymetric ocean tint ramp (`elev_m < 0.0`) used behind land-only thematic maps.
pub const OCEAN_TINT_STOPS: [Stop; 4] = [
    (-6_000.0, [11, 27, 56]),
    (-3_000.0, [17, 46, 86]),
    (-800.0, [28, 76, 122]),
    (0.0, [48, 114, 152]),
];

/// Hypsometric ocean ramp (`elev_m < 0.0`).
pub const OCEAN_ELEVATION_STOPS: [Stop; 5] = [
    (-6_000.0, [10, 26, 58]),
    (-3_500.0, [18, 52, 102]),
    (-1_500.0, [32, 92, 148]),
    (-250.0, [68, 144, 188]),
    (0.0, [122, 192, 214]),
];

/// Hypsometric land ramp (`elev_m >= 0.0`).
pub const LAND_ELEVATION_STOPS: [Stop; 7] = [
    (0.0, [64, 128, 72]),
    (350.0, [120, 166, 92]),
    (1_000.0, [196, 188, 118]),
    (2_000.0, [178, 134, 86]),
    (3_400.0, [138, 96, 72]),
    (4_800.0, [168, 164, 166]),
    (6_500.0, [246, 248, 252]),
];

/// Surface air temperature ramp (`°C`).
pub const TEMPERATURE_STOPS: [Stop; 9] = [
    (-45.0, [58, 28, 108]),
    (-25.0, [44, 62, 166]),
    (-10.0, [46, 128, 210]),
    (0.0, [142, 216, 236]),
    (8.0, [74, 186, 142]),
    (16.0, [172, 212, 92]),
    (24.0, [244, 178, 56]),
    (33.0, [222, 76, 42]),
    (42.0, [132, 18, 42]),
];

/// Annual precipitation ramp (`mm/yr`); also drives monthly precipitation and runoff.
pub const PRECIP_ANNUAL_STOPS: [Stop; 8] = [
    (0.0, [192, 128, 74]),
    (150.0, [216, 178, 106]),
    (350.0, [212, 212, 126]),
    (650.0, [132, 198, 124]),
    (1_100.0, [52, 172, 148]),
    (1_800.0, [36, 122, 188]),
    (2_600.0, [38, 68, 166]),
    (3_600.0, [72, 34, 134]),
];

/// Multiplier turning a `mm/month` value into the annualized rate sampled on the precipitation ramp.
pub const PRECIP_MONTHLY_SCALE: f32 = 12.0;

/// Multiplier turning `mm/yr` runoff into the precipitation-ramp value it is coloured with.
pub const RUNOFF_PRECIP_SCALE: f32 = 1.5;

/// Normalized root-zone soil moisture ramp (`0.0..=1.0`).
pub const SOIL_MOISTURE_STOPS: [Stop; 5] = [
    (0.0, [178, 122, 72]),
    (0.25, [206, 184, 104]),
    (0.55, [118, 182, 112]),
    (0.80, [44, 150, 142]),
    (1.0, [28, 88, 152]),
];

/// River discharge ramp over `log10(m³/s) / DISCHARGE_LOG10_MAX` (`0.0..=1.0`).
pub const DISCHARGE_STOPS: [Stop; 5] = [
    (0.0, [28, 40, 56]),
    (0.25, [48, 108, 162]),
    (0.55, [62, 174, 224]),
    (0.85, [154, 228, 250]),
    (1.0, [240, 252, 255]),
];

/// `log10(m³/s)` mapped to the top of [`DISCHARGE_STOPS`] (`10^5.2 ≈ 158 000 m³/s`).
pub const DISCHARGE_LOG10_MAX: f32 = 5.2;

/// Sea surface temperature ramp (`°C`).
pub const SST_STOPS: [Stop; 8] = [
    (SEA_ICE_THRESHOLD_C, [34, 44, 118]),
    (3.0, [28, 88, 168]),
    (9.0, [36, 152, 188]),
    (15.0, [74, 192, 146]),
    (20.0, [196, 216, 88]),
    (25.0, [242, 156, 52]),
    (29.0, [218, 66, 42]),
    (32.0, [138, 18, 42]),
];

/// Sea-ice highlight colour for SST at or below the freezing point.
pub const SST_ICE_RGB: [u8; 3] = [216, 236, 250];

/// Peel/Beck 30-class Köppen-Geiger palette indexed by class id (`0 = OCEAN`).
pub const KOPPEN_COLORS: [[u8; 3]; 31] = [
    OCEAN_FILL_RGB,  // 0 OCEAN
    [0, 0, 255],     // 1 Af
    [0, 120, 255],   // 2 Am
    [70, 170, 250],  // 3 Aw
    [255, 0, 0],     // 4 BWh
    [255, 150, 150], // 5 BWk
    [245, 165, 0],   // 6 BSh
    [255, 220, 100], // 7 BSk
    [255, 255, 0],   // 8 Csa
    [200, 200, 0],   // 9 Csb
    [150, 150, 0],   // 10 Csc
    [150, 255, 150], // 11 Cwa
    [100, 200, 100], // 12 Cwb
    [50, 150, 50],   // 13 Cwc
    [200, 255, 80],  // 14 Cfa
    [100, 255, 80],  // 15 Cfb
    [50, 200, 0],    // 16 Cfc
    [255, 0, 255],   // 17 Dsa
    [200, 0, 200],   // 18 Dsb
    [150, 50, 150],  // 19 Dsc
    [150, 100, 150], // 20 Dsd
    [170, 175, 255], // 21 Dwa
    [90, 120, 220],  // 22 Dwb
    [75, 80, 180],   // 23 Dwc
    [50, 0, 135],    // 24 Dwd
    [0, 255, 255],   // 25 Dfa
    [55, 200, 255],  // 26 Dfb
    [0, 125, 125],   // 27 Dfc
    [0, 70, 95],     // 28 Dfd
    [178, 178, 178], // 29 ET
    [104, 104, 104], // 30 EF
];

/// 14-class simplified climate zone palette indexed by zone id (`0 = OCEAN`).
pub const ZONE_COLORS: [[u8; 3]; 15] = [
    OCEAN_FILL_RGB,  // 0 OCEAN
    [12, 108, 62],   // 1 TROPICAL_WET
    [36, 152, 92],   // 2 TROPICAL_MONSOON
    [140, 194, 78],  // 3 TROPICAL_DRY
    [232, 92, 54],   // 4 HOT_DESERT
    [238, 156, 132], // 5 COLD_DESERT
    [236, 174, 62],  // 6 HOT_STEPPE
    [226, 208, 122], // 7 COLD_STEPPE
    [240, 224, 64],  // 8 MEDITERRANEAN
    [152, 222, 96],  // 9 SUBTROPICAL
    [74, 186, 118],  // 10 OCEANIC
    [82, 184, 212],  // 11 CONTINENTAL
    [42, 118, 138],  // 12 SUBARCTIC
    [168, 176, 184], // 13 TUNDRA
    [236, 242, 248], // 14 ICE_CAP
];

/// 14-class ecological biome palette indexed by biome id (`0 = OCEAN`).
pub const BIOME_COLORS: [[u8; 3]; 15] = [
    OCEAN_FILL_RGB,  // 0 OCEAN
    [236, 242, 248], // 1 ICE_SHEET
    [164, 174, 166], // 2 TUNDRA
    [52, 102, 86],   // 3 BOREAL_FOREST
    [18, 128, 92],   // 4 TEMPERATE_RAINFOREST
    [86, 166, 78],   // 5 TEMPERATE_DECIDUOUS_FOREST
    [194, 204, 110], // 6 TEMPERATE_GRASSLAND
    [178, 168, 72],  // 7 MEDITERRANEAN
    [212, 166, 86],  // 8 SUBTROPICAL_SCRUB
    [156, 186, 76],  // 9 SAVANNA
    [56, 152, 68],   // 10 TROPICAL_SEASONAL_FOREST
    [14, 112, 48],   // 11 TROPICAL_RAINFOREST
    [228, 176, 108], // 12 HOT_DESERT
    [196, 168, 138], // 13 COLD_DESERT
    [142, 136, 148], // 14 ALPINE
];

/// Geological province colours, indexed by [`crate::tectonics::Province`] discriminant.
pub const PROVINCE_COLORS: [[u8; 3]; 12] = [
    [22, 48, 92],    // Ocean floor
    [168, 200, 150], // Continental margin
    [206, 120, 128], // Ancient shield
    [214, 204, 150], // Interior plain
    [240, 230, 176], // Sedimentary basin
    [150, 112, 84],  // Ancient range
    [190, 156, 96],  // Highland
    [226, 92, 48],   // Rift valley
    [96, 60, 68],    // Young range
    [138, 98, 128],  // Plateau
    [142, 186, 104], // Foreland lowland
    [232, 64, 92],   // Volcanic islands
];

/// Tectonic plate colours; plates beyond the table start over.
pub const PLATE_COLORS: [[u8; 3]; 18] = [
    [214, 120, 92],
    [108, 168, 214],
    [150, 190, 96],
    [206, 170, 84],
    [156, 122, 200],
    [92, 186, 166],
    [214, 134, 178],
    [170, 150, 124],
    [82, 120, 190],
    [78, 150, 110],
    [150, 92, 110],
    [120, 130, 74],
    [70, 150, 180],
    [180, 104, 60],
    [120, 96, 160],
    [96, 110, 130],
    [186, 186, 130],
    [140, 70, 80],
];

/// Plate boundary colours, in the order of [`crate::tectonics::BoundaryKind::ALL`].
pub const BOUNDARY_COLORS: [[u8; 3]; 3] = [
    [255, 214, 92],  // Spreading
    [255, 76, 76],   // Closing
    [226, 232, 240], // Sliding or slow
];

/// Colour that plates fade towards under water, so that continents stay readable.
pub const PLATE_SEA_RGB: [u8; 3] = [14, 24, 44];
/// Share of [`PLATE_SEA_RGB`] in plates under water.
pub const PLATE_SEA_BLEND: f32 = 0.55;
/// Share of white in the plate selected for editing.
pub const PLATE_SELECTED_BLEND: f32 = 0.35;
/// Share of black along the coasts of a plate layout.
pub const LAYOUT_COAST_BLEND: f32 = 0.6;

/// Sea in exported masks.
pub const MASK_SEA_RGB: [u8; 3] = [18, 52, 102];
/// Land in exported masks.
pub const MASK_LAND_RGB: [u8; 3] = [120, 166, 92];
/// Lakes with an outlet in exports.
pub const LAKE_RGB: [u8; 3] = [42, 138, 212];
/// Lakes without an outlet in exports.
pub const CLOSED_LAKE_RGB: [u8; 3] = [54, 174, 178];

/// Salt and clay of dried-out lakes on regional maps.
pub const PAN_RGB: [u8; 3] = [226, 218, 200];
/// Reeds and open water of marshes on regional maps, drawn as short dashes.
pub const MARSH_RGB: [u8; 3] = [64, 132, 150];

/// Tables of the plate layout preview, by the name used in the generated UI module.
pub const LAYOUT_TABLES: [(&str, &[[u8; 3]]); 3] = [
    ("PROVINCE_COLORS", &PROVINCE_COLORS),
    ("PLATE_COLORS", &PLATE_COLORS),
    ("BOUNDARY_COLORS", &BOUNDARY_COLORS),
];

/// Every continuous ramp, by the name used in the generated UI module.
pub const RAMPS: [(&str, &[Stop]); 8] = [
    ("OCEAN_TINT_STOPS", &OCEAN_TINT_STOPS),
    ("OCEAN_ELEVATION_STOPS", &OCEAN_ELEVATION_STOPS),
    ("LAND_ELEVATION_STOPS", &LAND_ELEVATION_STOPS),
    ("TEMPERATURE_STOPS", &TEMPERATURE_STOPS),
    ("PRECIP_ANNUAL_STOPS", &PRECIP_ANNUAL_STOPS),
    ("SOIL_MOISTURE_STOPS", &SOIL_MOISTURE_STOPS),
    ("DISCHARGE_STOPS", &DISCHARGE_STOPS),
    ("SST_STOPS", &SST_STOPS),
];

/// Every categorical table, by the name used in the generated UI module.
pub const CATEGORICAL_TABLES: [(&str, &[[u8; 3]]); 3] = [
    ("BIOME_COLORS", &BIOME_COLORS),
    ("KOPPEN_COLORS", &KOPPEN_COLORS),
    ("ZONE_COLORS", &ZONE_COLORS),
];

/// Looks up `id` in a categorical table; ids past the end fall back to [`OCEAN_FILL_RGB`].
#[inline]
const fn categorical_color(table: &[[u8; 3]], id: u8) -> [u8; 3] {
    let i = id as usize;
    if i < table.len() {
        table[i]
    } else {
        OCEAN_FILL_RGB
    }
}

/// Subtle bathymetric ocean tint (`elev_m < 0.0`) used behind land-only thematic maps.
#[must_use]
pub fn ocean_tint(elev_m: f32) -> [u8; 3] {
    sample_ramp(&OCEAN_TINT_STOPS, elev_m)
}

/// Hypsometric elevation & bathymetry colormap (`elev_m` in meters, `0.0` = sea level).
#[must_use]
pub fn elevation_color(elev_m: f32) -> [u8; 3] {
    if elev_m < 0.0 {
        sample_ramp(&OCEAN_ELEVATION_STOPS, elev_m)
    } else {
        sample_ramp(&LAND_ELEVATION_STOPS, elev_m)
    }
}

/// Global surface air temperature colormap (`-45 °C .. +42 °C`, crisp transition at `0 °C`).
#[must_use]
pub fn temperature_color(temp_c: f32) -> [u8; 3] {
    sample_ramp(&TEMPERATURE_STOPS, temp_c)
}

/// Annual precipitation colormap (`0 mm/yr` hyper-arid desert → `3600+ mm/yr` tropical rainforest).
#[must_use]
pub fn precip_annual_color(mm_yr: f32) -> [u8; 3] {
    sample_ramp(&PRECIP_ANNUAL_STOPS, mm_yr.max(0.0))
}

/// Monthly precipitation colormap (`mm/month`, scaled to annualized rate for direct comparison).
#[inline]
#[must_use]
pub fn precip_monthly_color(mm_month: f32) -> [u8; 3] {
    precip_annual_color(mm_month.max(0.0) * PRECIP_MONTHLY_SCALE)
}

/// Annual runoff colormap (`mm/yr`, mapped onto the hydrological precipitation ramp).
#[inline]
#[must_use]
pub fn runoff_color(mm_yr: f32) -> [u8; 3] {
    precip_annual_color(mm_yr.max(0.0) * RUNOFF_PRECIP_SCALE)
}

/// Normalized root-zone soil moisture colormap (`0.0..=1.0`).
#[must_use]
pub fn soil_moisture_color(sm: f32) -> [u8; 3] {
    sample_ramp(&SOIL_MOISTURE_STOPS, sm.clamp(0.0, 1.0))
}

/// Logarithmic volumetric river discharge colormap (`m³/s`).
#[must_use]
pub fn discharge_color(q_m3ps: f32) -> [u8; 3] {
    let log_norm = if q_m3ps > 1.0 {
        (q_m3ps.log10() / DISCHARGE_LOG10_MAX).clamp(0.0, 1.0)
    } else {
        0.0
    };
    sample_ramp(&DISCHARGE_STOPS, log_norm)
}

/// Oceanographic sea surface temperature colormap (`-2 °C .. +32 °C`, sea ice highlight `<= SEA_ICE_THRESHOLD_C`).
#[must_use]
pub fn sst_color(temp_c: f32) -> [u8; 3] {
    if is_sea_ice(temp_c) {
        return SST_ICE_RGB;
    }
    sample_ramp(&SST_STOPS, temp_c)
}

/// Standard Peel/Beck 30-class Köppen-Geiger palette (`0 = OCEAN`, `1..=30 = land classes`).
#[must_use]
pub const fn koppen_color(id: u8) -> [u8; 3] {
    categorical_color(&KOPPEN_COLORS, id)
}

/// 14-class simplified climate zone palette (`0 = OCEAN`, `1..=14 = zones`).
#[must_use]
pub const fn zone_color(id: u8) -> [u8; 3] {
    categorical_color(&ZONE_COLORS, id)
}

/// 14-class ecological biome palette (`0 = OCEAN`, `1..=14 = land biomes`).
#[must_use]
pub const fn biome_color(id: u8) -> [u8; 3] {
    categorical_color(&BIOME_COLORS, id)
}

/// Geological province colour for a `Province` discriminant.
#[must_use]
pub const fn province_color(id: u8) -> [u8; 3] {
    categorical_color(&PROVINCE_COLORS, id)
}

/// Plate boundary colour for a `BoundaryKind` discriminant (`1..=3`).
#[must_use]
pub const fn boundary_color(id: u8) -> [u8; 3] {
    if id == 0 {
        return OCEAN_FILL_RGB;
    }
    categorical_color(&BOUNDARY_COLORS, id - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categorical_lookups_match_tables_and_fall_back_to_ocean() {
        for id in 0..=u8::MAX {
            let i = usize::from(id);
            let pick = |t: &[[u8; 3]]| t.get(i).copied().unwrap_or(OCEAN_FILL_RGB);
            assert_eq!(biome_color(id), pick(&BIOME_COLORS));
            assert_eq!(koppen_color(id), pick(&KOPPEN_COLORS));
            assert_eq!(zone_color(id), pick(&ZONE_COLORS));
            assert_eq!(province_color(id), pick(&PROVINCE_COLORS));
        }
        assert_eq!(biome_color(0), OCEAN_FILL_RGB);
        assert_eq!(koppen_color(31), OCEAN_FILL_RGB);
    }

    #[test]
    fn ramps_are_strictly_increasing() {
        for (name, stops) in RAMPS {
            assert!(stops.len() >= 2, "{name} needs at least two stops");
            assert!(
                stops.windows(2).all(|w| w[0].0 < w[1].0),
                "{name} stops must be strictly increasing"
            );
        }
    }

    #[test]
    fn ramp_functions_hit_their_stop_colors() {
        for &(x, rgb) in &TEMPERATURE_STOPS {
            assert_eq!(temperature_color(x), rgb);
        }
        for &(x, rgb) in &SST_STOPS[1..] {
            assert_eq!(sst_color(x), rgb);
        }
        assert_eq!(sst_color(SEA_ICE_THRESHOLD_C), SST_ICE_RGB);
        assert_eq!(
            sst_color(crate::climate_25d::SEAWATER_FREEZING_C),
            SST_ICE_RGB
        );
    }
}
