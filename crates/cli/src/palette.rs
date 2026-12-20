//! CLI atlas palettes delegating canonical cartographic ramps to `aether_engine::palette`.

use image::Rgba;

pub(crate) use aether_engine::palette::{
    biome_color, elevation_color, koppen_color, precip_annual_color, sample_ramp, scale_rgb,
    sst_color, temperature_color,
};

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

/// Applies directional hillshading (`shade` around `1.0`) to an RGB triple.
#[must_use]
pub(crate) fn apply_shade(rgb: [u8; 3], shade: f32) -> Rgba<u8> {
    let [r, g, b] = scale_rgb(rgb, shade.clamp(0.55, 1.32));
    Rgba([r, g, b, 255])
}
