//! Color palettes for hypsometric elevation, bathymetry, slope relief, Köppen, zones, and diffs.

use image::Rgba;

/// Hypsometric elevation & bathymetry colormap (`elev_m` in meters, `0.0` = sea level).
#[must_use]
pub(crate) fn elevation_color(elev_m: f32) -> [u8; 3] {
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

/// Bathymetry & land mask palette highlighting shelves, abyssal basins, and continents.
#[expect(dead_code, reason = "retained for bathymetry diagnostic views")]
#[must_use]
pub(crate) fn bathymetry_land_color(elev_m: f32) -> [u8; 3] {
    if elev_m < 0.0 {
        const STOPS: [(f32, [u8; 3]); 5] = [
            (-5_500.0, [8, 22, 48]),
            (-3_200.0, [18, 62, 114]),
            (-1_200.0, [36, 116, 168]),
            (-200.0, [94, 182, 206]),
            (0.0, [160, 224, 232]),
        ];
        sample_ramp(&STOPS, elev_m)
    } else {
        const STOPS: [(f32, [u8; 3]); 4] = [
            (0.0, [212, 204, 180]),
            (1_200.0, [188, 172, 144]),
            (3_000.0, [146, 128, 108]),
            (6_000.0, [238, 238, 242]),
        ];
        sample_ramp(&STOPS, elev_m)
    }
}

/// Slope / orographic barrier intensity colormap (`norm` in `[0.0, 1.0]`).
#[expect(dead_code, reason = "retained for slope/orography diagnostic views")]
#[must_use]
pub(crate) fn slope_relief_color(norm: f32, is_land: bool) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (0.0, [38, 52, 64]),
        (0.2, [74, 120, 118]),
        (0.45, [196, 178, 92]),
        (0.72, [224, 110, 56]),
        (1.0, [252, 236, 184]),
    ];
    if !is_land {
        return [18, 30, 48];
    }
    sample_ramp(&STOPS, norm.clamp(0.0, 1.0))
}

/// Amplified difference heatmap (`norm` in `[0.0, 1.0]`).
#[must_use]
pub(crate) fn diff_heat_color(norm: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (0.0, [16, 20, 28]),
        (0.15, [44, 92, 172]),
        (0.45, [224, 164, 48]),
        (0.75, [232, 64, 54]),
        (1.0, [255, 238, 210]),
    ];
    sample_ramp(&STOPS, norm.clamp(0.0, 1.0))
}

/// Oceanographic sea surface temperature colormap (`-2 °C .. +32 °C`, sea ice highlight `<= -1.75 °C`).
#[must_use]
pub(crate) fn sst_color(temp_c: f32) -> [u8; 3] {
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
    if temp_c <= -1.75 {
        return [216, 236, 250];
    }
    sample_ramp(&STOPS, temp_c)
}

/// Diverging ocean gyre streamfunction palette (`norm` in `[-1.0, +1.0]`: blue = CCW, red = CW).
#[expect(
    dead_code,
    reason = "retained for ocean streamfunction diagnostic views"
)]
#[must_use]
pub(crate) fn streamfunction_color(norm: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (-1.0, [28, 92, 214]),
        (-0.35, [56, 156, 212]),
        (0.0, [26, 36, 52]),
        (0.35, [222, 142, 62]),
        (1.0, [224, 56, 48]),
    ];
    sample_ramp(&STOPS, norm.clamp(-1.0, 1.0))
}

/// Synoptic sea-level pressure colormap (`990 hPa` deep low → `1013.25 hPa` neutral → `1036 hPa` high).
#[expect(
    dead_code,
    reason = "retained for seasonal pressure & wind diagnostic views"
)]
#[must_use]
pub(crate) fn pressure_color(pressure_hpa: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 7] = [
        (990.0, [28, 44, 132]),
        (999.0, [42, 108, 196]),
        (1007.0, [92, 174, 210]),
        (1013.25, [198, 210, 218]),
        (1020.0, [236, 182, 92]),
        (1028.0, [222, 102, 54]),
        (1036.0, [148, 28, 42]),
    ];
    sample_ramp(&STOPS, pressure_hpa)
}

/// Diverging Jul − Jan pressure swing palette (`-24 hPa` summer monsoon low → `0` → `+24 hPa` summer ocean high).
#[expect(
    dead_code,
    reason = "retained for seasonal pressure swing diagnostic views"
)]
#[must_use]
pub(crate) fn pressure_delta_color(delta_hpa: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (-24.0, [26, 86, 206]),
        (-8.0, [68, 162, 214]),
        (0.0, [28, 36, 50]),
        (8.0, [226, 148, 66]),
        (24.0, [214, 52, 46]),
    ];
    sample_ramp(&STOPS, delta_hpa.clamp(-24.0, 24.0))
}

/// Global surface air temperature colormap (`-45 °C .. +42 °C`, crisp transition at `0 °C`).
#[must_use]
pub(crate) fn temperature_color(temp_c: f32) -> [u8; 3] {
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

/// Seasonal temperature range (`|Jul - Jan|` in `°C`, `0 °C` maritime → `55 °C` hyper-continental).
#[expect(
    dead_code,
    reason = "retained for temperature continentality diagnostic views"
)]
#[must_use]
pub(crate) fn temp_range_color(range_c: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 6] = [
        (0.0, [22, 42, 68]),
        (8.0, [34, 114, 148]),
        (18.0, [78, 182, 144]),
        (30.0, [226, 198, 76]),
        (42.0, [232, 104, 52]),
        (56.0, [252, 224, 204]),
    ];
    sample_ramp(&STOPS, range_c.clamp(0.0, 56.0))
}

/// Annual precipitation colormap (`0 mm/yr` hyper-arid desert → `3000+ mm/yr` tropical rainforest).
#[must_use]
pub(crate) fn precip_annual_color(mm_yr: f32) -> [u8; 3] {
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

/// Diverging precipitation seasonality (`Jul − Jan` in `mm/month`: amber = Jan-wet, blue = Jul-wet).
#[expect(
    dead_code,
    reason = "retained for precipitation seasonality diagnostic views"
)]
#[must_use]
pub(crate) fn precip_seasonality_color(delta_mm: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (-200.0, [214, 86, 44]),
        (-55.0, [232, 176, 82]),
        (0.0, [42, 52, 64]),
        (55.0, [68, 168, 206]),
        (200.0, [32, 74, 188]),
    ];
    sample_ramp(&STOPS, delta_mm.clamp(-200.0, 200.0))
}

/// Standard Peel/Beck 30-class Köppen-Geiger palette (`0 = OCEAN`, `1..=30 = land classes`).
#[must_use]
pub(crate) const fn koppen_color(id: u8) -> [u8; 3] {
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
        _ => [22, 34, 52],     // 0 = OCEAN
    }
}

/// 14-class simplified climate zone palette (`0 = OCEAN`, `1..=14 = zones`).
#[expect(
    dead_code,
    reason = "used in Stage 1.5 simplified zone validation plates"
)]
#[must_use]
pub(crate) const fn zone_color(id: u8) -> [u8; 3] {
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
        _ => [22, 34, 52],     // 0 = OCEAN
    }
}

/// 14-class ecological biome palette (`0 = OCEAN`, `1..=14 = land biomes`).
#[must_use]
pub(crate) const fn biome_color(id: u8) -> [u8; 3] {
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
        _ => [22, 34, 52],     // 0 = OCEAN
    }
}

/// Applies directional hillshading (`shade` around `1.0`) to an RGB triple.
#[must_use]
pub(crate) fn apply_shade(rgb: [u8; 3], shade: f32) -> Rgba<u8> {
    let s = shade.clamp(0.55, 1.32);
    Rgba([
        scale_channel(rgb[0], s),
        scale_channel(rgb[1], s),
        scale_channel(rgb[2], s),
        255,
    ])
}

#[inline]
fn scale_channel(c: u8, factor: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=255.0"
    )]
    let v = (f32::from(c) * factor).round().clamp(0.0, 255.0) as u8;
    v
}

fn sample_ramp(stops: &[(f32, [u8; 3])], val: f32) -> [u8; 3] {
    if val <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (v0, c0) = pair[0];
        let (v1, c1) = pair[1];
        if val <= v1 {
            let t = ((val - v0) / (v1 - v0)).clamp(0.0, 1.0);
            return [
                lerp_u8(c0[0], c1[0], t),
                lerp_u8(c0[1], c1[1], t),
                lerp_u8(c0[2], c1[2], t),
            ];
        }
    }
    stops[stops.len() - 1].1
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let v = f32::from(a) + (f32::from(b) - f32::from(a)) * t;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "lerp between u8 values is strictly within 0..=255"
    )]
    let out = v.round().clamp(0.0, 255.0) as u8;
    out
}
