//! Shared cartographic colormaps and RGB blending helpers for AetherMaps.
//!
//! Used as the single Rust source of truth across `aether-engine` PNG renders/lookup tables and
//! `aether-cli` validation atlases (matching `ui/src/lib/colorscales.ts`).

use crate::climate_25d::SEAWATER_FREEZING_C;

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

/// Subtle bathymetric ocean tint (`elev_m < 0.0`) used behind land-only thematic maps.
#[must_use]
pub fn ocean_tint(elev_m: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (-6_000.0, [11, 27, 56]),
        (-3_000.0, [17, 46, 86]),
        (-800.0, [28, 76, 122]),
        (0.0, [48, 114, 152]),
    ];
    sample_ramp(&STOPS, elev_m)
}

/// Hypsometric elevation & bathymetry colormap (`elev_m` in meters, `0.0` = sea level).
#[must_use]
pub fn elevation_color(elev_m: f32) -> [u8; 3] {
    if elev_m < 0.0 {
        const OCEAN_STOPS: [(f32, [u8; 3]); 5] = [
            (-6_000.0, [10, 26, 58]),
            (-3_500.0, [18, 52, 102]),
            (-1_500.0, [32, 92, 148]),
            (-250.0, [68, 144, 188]),
            (0.0, [122, 192, 214]),
        ];
        sample_ramp(&OCEAN_STOPS, elev_m)
    } else {
        const LAND_STOPS: [(f32, [u8; 3]); 7] = [
            (0.0, [64, 128, 72]),
            (350.0, [120, 166, 92]),
            (1_000.0, [196, 188, 118]),
            (2_000.0, [178, 134, 86]),
            (3_400.0, [138, 96, 72]),
            (4_800.0, [168, 164, 166]),
            (6_500.0, [246, 248, 252]),
        ];
        sample_ramp(&LAND_STOPS, elev_m)
    }
}

/// Global surface air temperature colormap (`-45 °C .. +42 °C`, crisp transition at `0 °C`).
#[must_use]
pub fn temperature_color(temp_c: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 9] = [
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
    sample_ramp(&STOPS, temp_c)
}

/// Annual precipitation colormap (`0 mm/yr` hyper-arid desert → `3600+ mm/yr` tropical rainforest).
#[must_use]
pub fn precip_annual_color(mm_yr: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 8] = [
        (0.0, [192, 128, 74]),
        (150.0, [216, 178, 106]),
        (350.0, [212, 212, 126]),
        (650.0, [132, 198, 124]),
        (1_100.0, [52, 172, 148]),
        (1_800.0, [36, 122, 188]),
        (2_600.0, [38, 68, 166]),
        (3_600.0, [72, 34, 134]),
    ];
    sample_ramp(&STOPS, mm_yr.max(0.0))
}

/// Monthly precipitation colormap (`mm/month`, scaled to annualized rate for direct comparison).
#[inline]
#[must_use]
pub fn precip_monthly_color(mm_month: f32) -> [u8; 3] {
    precip_annual_color(mm_month.max(0.0) * 12.0)
}

/// Annual runoff colormap (`mm/yr`, mapped onto the hydrological precipitation ramp).
#[inline]
#[must_use]
pub fn runoff_color(mm_yr: f32) -> [u8; 3] {
    precip_annual_color(mm_yr.max(0.0) * 1.5)
}

/// Normalized root-zone soil moisture colormap (`0.0..=1.0`).
#[must_use]
pub fn soil_moisture_color(sm: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (0.0, [178, 122, 72]),
        (0.25, [206, 184, 104]),
        (0.55, [118, 182, 112]),
        (0.80, [44, 150, 142]),
        (1.0, [28, 88, 152]),
    ];
    sample_ramp(&STOPS, sm.clamp(0.0, 1.0))
}

/// Logarithmic volumetric river discharge colormap (`m³/s`).
#[must_use]
pub fn discharge_color(q_m3ps: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (0.0, [28, 40, 56]),
        (0.25, [48, 108, 162]),
        (0.55, [62, 174, 224]),
        (0.85, [154, 228, 250]),
        (1.0, [240, 252, 255]),
    ];
    let log_norm = if q_m3ps > 1.0 {
        (q_m3ps.log10() / 5.2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    sample_ramp(&STOPS, log_norm)
}

/// Oceanographic sea surface temperature colormap (`-2 °C .. +32 °C`, sea ice highlight `<= -1.75 °C`).
#[must_use]
pub fn sst_color(temp_c: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 8] = [
        (-1.75, [34, 44, 118]),
        (3.0, [28, 88, 168]),
        (9.0, [36, 152, 188]),
        (15.0, [74, 192, 146]),
        (20.0, [196, 216, 88]),
        (25.0, [242, 156, 52]),
        (29.0, [218, 66, 42]),
        (32.0, [138, 18, 42]),
    ];
    if temp_c <= SEAWATER_FREEZING_C {
        return [216, 236, 250];
    }
    sample_ramp(&STOPS, temp_c)
}

/// Standard Peel/Beck 30-class Köppen-Geiger palette (`0 = OCEAN`, `1..=30 = land classes`).
#[must_use]
pub const fn koppen_color(id: u8) -> [u8; 3] {
    match id {
        1 => [0, 0, 255],      // Af
        2 => [0, 120, 255],    // Am
        3 => [70, 170, 250],   // Aw
        4 => [255, 0, 0],      // BWh
        5 => [255, 150, 150],  // BWk
        6 => [245, 165, 0],    // BSh
        7 => [255, 220, 100],  // BSk
        8 => [255, 255, 0],    // Csa
        9 => [200, 200, 0],    // Csb
        10 => [150, 150, 0],   // Csc
        11 => [150, 255, 150], // Cwa
        12 => [100, 200, 100], // Cwb
        13 => [50, 150, 50],   // Cwc
        14 => [200, 255, 80],  // Cfa
        15 => [100, 255, 80],  // Cfb
        16 => [50, 200, 0],    // Cfc
        17 => [255, 0, 255],   // Dsa
        18 => [200, 0, 200],   // Dsb
        19 => [150, 50, 150],  // Dsc
        20 => [150, 100, 150], // Dsd
        21 => [170, 175, 255], // Dwa
        22 => [90, 120, 220],  // Dwb
        23 => [75, 80, 180],   // Dwc
        24 => [50, 0, 135],    // Dwd
        25 => [0, 255, 255],   // Dfa
        26 => [55, 200, 255],  // Dfb
        27 => [0, 125, 125],   // Dfc
        28 => [0, 70, 95],     // Dfd
        29 => [178, 178, 178], // ET
        30 => [104, 104, 104], // EF
        _ => OCEAN_FILL_RGB,   // 0 = OCEAN
    }
}

/// 14-class simplified climate zone palette (`0 = OCEAN`, `1..=14 = zones`).
#[must_use]
pub const fn zone_color(id: u8) -> [u8; 3] {
    match id {
        1 => [12, 108, 62],    // TROPICAL_WET
        2 => [36, 152, 92],    // TROPICAL_MONSOON
        3 => [140, 194, 78],   // TROPICAL_DRY
        4 => [232, 92, 54],    // HOT_DESERT
        5 => [238, 156, 132],  // COLD_DESERT
        6 => [236, 174, 62],   // HOT_STEPPE
        7 => [226, 208, 122],  // COLD_STEPPE
        8 => [240, 224, 64],   // MEDITERRANEAN
        9 => [152, 222, 96],   // SUBTROPICAL
        10 => [74, 186, 118],  // OCEANIC
        11 => [82, 184, 212],  // CONTINENTAL
        12 => [42, 118, 138],  // SUBARCTIC
        13 => [168, 176, 184], // TUNDRA
        14 => [236, 242, 248], // ICE_CAP
        _ => OCEAN_FILL_RGB,   // 0 = OCEAN
    }
}

/// 14-class ecological biome palette (`0 = OCEAN`, `1..=14 = land biomes`).
#[must_use]
pub const fn biome_color(id: u8) -> [u8; 3] {
    match id {
        1 => [236, 242, 248],  // ICE_SHEET
        2 => [164, 174, 166],  // TUNDRA
        3 => [52, 102, 86],    // BOREAL_FOREST
        4 => [18, 128, 92],    // TEMPERATE_RAINFOREST
        5 => [86, 166, 78],    // TEMPERATE_DECIDUOUS_FOREST
        6 => [194, 204, 110],  // TEMPERATE_GRASSLAND
        7 => [178, 168, 72],   // MEDITERRANEAN
        8 => [212, 166, 86],   // SUBTROPICAL_SCRUB
        9 => [156, 186, 76],   // SAVANNA
        10 => [56, 152, 68],   // TROPICAL_SEASONAL_FOREST
        11 => [14, 112, 48],   // TROPICAL_RAINFOREST
        12 => [228, 176, 108], // HOT_DESERT
        13 => [196, 168, 138], // COLD_DESERT
        14 => [142, 136, 148], // ALPINE
        _ => OCEAN_FILL_RGB,   // 0 = OCEAN
    }
}
