//! Deterministic, compact hash of the world inputs that a political map depends on.
//!
//! Changes to the sculpted terrain, sea level, climate parameters, or simulation grid dimensions
//! change the hash. Reloading a saved `.aether` project or updating the app alone does not.

use rayon::prelude::*;

use crate::climate::SimConfig;
use crate::elevation::WorldElevation;
use crate::noise::splitmix64;
use crate::params::PlanetParams;

/// Domain tag mixed into every digest so future input-hash formats cannot collide with this one.
const INPUT_HASH_DOMAIN: u64 = 0x726c_6d73_5f68_3031; // "rlms_h01"
const LANE_B_SALT: u64 = 0x9e37_79b9_7f4a_7c15;

/// Computes the 128-bit lowercase hex hash of the terrain, sea level, and climate settings.
#[must_use]
pub fn realms_input_hash(
    elevation: &WorldElevation,
    params: &PlanetParams,
    sim_config: SimConfig,
) -> String {
    let grid = elevation.sculpted_grid();
    let (w, h) = (grid.width(), grid.height());
    let mut lane_a = splitmix64(INPUT_HASH_DOMAIN);
    let mut lane_b = splitmix64(INPUT_HASH_DOMAIN ^ LANE_B_SALT);

    let mut mix = |value: u64| {
        lane_a = splitmix64(lane_a ^ value);
        lane_b = splitmix64(lane_b.wrapping_add(value) ^ value.rotate_left(23));
    };

    mix(w as u64);
    mix(h as u64);
    mix(sim_config.sim_width as u64);
    mix(sim_config.sim_height as u64);
    // Explicitly hash every climate field with canonical +0.0 bits so struct layout never matters.
    let PlanetParams {
        global_temp_offset_c,
        axial_tilt_deg,
        sea_level_offset_m,
        moisture_factor,
    } = *params;
    for value in [
        global_temp_offset_c,
        axial_tilt_deg,
        sea_level_offset_m,
        moisture_factor,
    ] {
        mix(u64::from(canonical_f32_bits(value)));
    }

    let row_hashes: Vec<(u64, u64)> = grid
        .as_slice()
        .par_chunks_exact(w)
        .enumerate()
        .map(|(y, row)| hash_row(y as u64, row))
        .collect();
    for (ra, rb) in row_hashes {
        mix(ra);
        mix(rb);
    }

    format!("{lane_a:016x}{lane_b:016x}")
}

/// Normalizes `-0.0` to `+0.0` before converting an `f32` to its IEEE-754 bit pattern.
#[inline]
const fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

/// Fast two-lane row hash over pairs of canonical `f32` bits.
fn hash_row(y: u64, row: &[f32]) -> (u64, u64) {
    let mut a = splitmix64(y ^ INPUT_HASH_DOMAIN);
    let mut b = splitmix64(y ^ LANE_B_SALT);
    let (pairs, rem) = row.as_chunks::<2>();
    for &[x0, x1] in pairs {
        let word = u64::from(canonical_f32_bits(x0)) | (u64::from(canonical_f32_bits(x1)) << 32);
        a = a.wrapping_mul(0x517c_c1b7_2722_0a95) ^ word;
        b = b.rotate_left(17).wrapping_add(word);
    }
    if let &[last] = rem {
        let word = u64::from(canonical_f32_bits(last));
        a = a.wrapping_mul(0x517c_c1b7_2722_0a95) ^ word;
        b = b.rotate_left(17).wrapping_add(word);
    }
    (splitmix64(a), splitmix64(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn flat_elevation(w: usize, h: usize, val: f32) -> WorldElevation {
        WorldElevation::new(Grid::new(w, h, val).expect("grid")).expect("elevation")
    }

    #[test]
    fn hash_is_deterministic_and_normalizes_negative_zero() {
        let a = flat_elevation(16, 8, 0.0);
        let b = flat_elevation(16, 8, -0.0);
        let params = PlanetParams::default();
        let sim = SimConfig::new(36, 18);
        let h1 = realms_input_hash(&a, &params, sim);
        let h2 = realms_input_hash(&b, &params, sim);
        assert_eq!(h1.len(), 32);
        assert_eq!(h1, h2);
    }

    #[test]
    fn hash_changes_for_terrain_sea_level_climate_and_sim_grid() {
        let base_elev = flat_elevation(16, 8, 100.0);
        let base_params = PlanetParams::default();
        let base_sim = SimConfig::new(36, 18);
        let base = realms_input_hash(&base_elev, &base_params, base_sim);

        let mut moved = base_elev.clone();
        *moved.sculpted_grid_mut().get_mut(5, 3) = 101.0;
        assert_ne!(base, realms_input_hash(&moved, &base_params, base_sim));

        let sea = PlanetParams {
            sea_level_offset_m: 10.0,
            ..base_params
        };
        assert_ne!(base, realms_input_hash(&base_elev, &sea, base_sim));

        let temp = PlanetParams {
            global_temp_offset_c: 1.0,
            ..base_params
        };
        assert_ne!(base, realms_input_hash(&base_elev, &temp, base_sim));

        let tilt = PlanetParams {
            axial_tilt_deg: 25.0,
            ..base_params
        };
        assert_ne!(base, realms_input_hash(&base_elev, &tilt, base_sim));

        let moist = PlanetParams {
            moisture_factor: 1.1,
            ..base_params
        };
        assert_ne!(base, realms_input_hash(&base_elev, &moist, base_sim));

        assert_ne!(
            base,
            realms_input_hash(&base_elev, &base_params, SimConfig::new(72, 36))
        );
    }
}
