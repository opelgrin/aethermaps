use crate::d8::tiled_flood::priority_flood_tiled;
use crate::grid::Grid;
use crate::math::cell_u32;

use super::{
    D8Geometry, DrainageNetwork, NO_RECEIVER, assign_d8_receivers, build_topological_order,
    priority_flood_serial,
};

/// Runs the tiled solver + D8 receivers + topological sort on any [`D8Geometry`] (planar or
/// spherical polar-merged) and asserts bit-exact `filled_elev` vs serial, strict acyclicity, and
/// complete tile-size invariance.
fn assert_geom_tiled_equivalent(
    geom: &D8Geometry,
    eff_m: &[f32],
    sinks: &[u32],
    tile_sides: &[usize],
) {
    let topo = geom.tiled_topology();

    let mut serial = DrainageNetwork::new(eff_m.len());
    serial.sinks = sinks.to_vec();
    priority_flood_serial(eff_m, geom, &mut serial);
    assign_d8_receivers(geom, &mut serial);
    build_topological_order(geom, &mut serial);

    let expected_active = serial
        .receiver
        .iter()
        .filter(|&&r| r != NO_RECEIVER)
        .count();
    assert_eq!(
        serial.order.len(),
        expected_active,
        "serial reference must be acyclic"
    );

    let mut reference_tiled: Option<DrainageNetwork> = None;

    for &tile_side in tile_sides {
        let mut tiled = DrainageNetwork::new(eff_m.len());
        tiled.sinks = sinks.to_vec();
        priority_flood_tiled(
            eff_m,
            &topo,
            &tiled.sinks,
            tile_side,
            &mut tiled.visited_bits,
            &mut tiled.filled_elev,
            &mut tiled.flood_rank,
        );
        assign_d8_receivers(geom, &mut tiled);
        build_topological_order(geom, &mut tiled);

        // 1. `filled_elev` must be bit-for-bit identical to serial Priority-Flood.
        for (idx, (&got, &want)) in tiled
            .filled_elev
            .iter()
            .zip(&serial.filled_elev)
            .enumerate()
        {
            assert_eq!(
                got.to_bits(),
                want.to_bits(),
                "filled_elev mismatch at cell {idx} (wraps={}) for tile_side={tile_side}: got {got}, want {want}",
                geom.wraps
            );
        }

        // 2. Every non-outlet cell must drain (zero dead ends) and form a strict DAG (zero cycles).
        let tiled_active = tiled.receiver.iter().filter(|&&r| r != NO_RECEIVER).count();
        assert_eq!(
            tiled_active, expected_active,
            "active cell count mismatch for tile_side={tile_side}"
        );
        assert_eq!(
            tiled.order.len(),
            tiled_active,
            "cycle detected in tiled D8 receivers for tile_side={tile_side}"
        );

        // 3. `flood_rank`, `receiver`, and `order` must be bit-for-bit invariant to tile size.
        if let Some(ref base) = reference_tiled {
            assert_eq!(
                tiled.flood_rank, base.flood_rank,
                "flood_rank differed for tile_side={tile_side}"
            );
            assert_eq!(
                tiled.receiver, base.receiver,
                "receiver differed for tile_side={tile_side}"
            );
            assert_eq!(
                tiled.order, base.order,
                "topological order differed for tile_side={tile_side}"
            );
        } else {
            reference_tiled = Some(tiled);
        }
    }
}

fn assert_tiled_equivalent(w: usize, h: usize, eff_m: &[f32], sinks: &[u32], tile_sides: &[usize]) {
    let geom = D8Geometry::planar(w, h, 100.0);
    assert_geom_tiled_equivalent(&geom, eff_m, sinks, tile_sides);
}

#[test]
fn tiled_matches_serial_on_multi_tile_bowls_nested_saddles_and_diagonal_corner() {
    let (w, h) = (73, 61);
    let mut eff_m = vec![200.0_f32; w * h];

    // Outer high rim with a multi-tile bowl inside (`x in 6..67, y in 6..55`).
    for y in 6..55 {
        for x in 6..67 {
            eff_m[y * w + x] = 80.0;
        }
    }
    // Deep nested sub-bowl inside the outer bowl.
    for y in 18..42 {
        for x in 20..52 {
            eff_m[y * w + x] = 20.0;
        }
    }
    // Ridge dividing the sub-bowl in two with a saddle at `x = 36, y = 30` (`55.0 m`).
    for y in 18..42 {
        eff_m[y * w + 36] = 140.0;
    }
    eff_m[30 * w + 36] = 55.0;

    // Carve a 1-cell-wide diagonal spillway that passes diagonally through tile corners
    // (including `(36, 30)` and `(36, 55..61)`): raise the outer border to 250 m except one
    // diagonal exit path of 110 m.
    for x in 0..w {
        eff_m[x] = 250.0;
        eff_m[(h - 1) * w + x] = 250.0;
    }
    for y in 0..h {
        eff_m[y * w] = 250.0;
        eff_m[y * w + (w - 1)] = 250.0;
    }
    for step in 0..=6 {
        let x = 66 + step;
        let y = 54 + step;
        if x < w && y < h {
            eff_m[y * w + x] = 110.0;
        }
    }

    assert_tiled_equivalent(w, h, &eff_m, &[], &[8, 12, 16, 24, 37]);
}

#[test]
fn tiled_matches_serial_on_diagonal_4_tile_corner_spillway() {
    // Specifically place a 1-cell diagonal connection across the exact 4-tile corner of a 2x2
    // partition (`w = 32, h = 32, tile_side = 16` → corner at `(15, 15)` ↔ `(16, 16)`).
    let (w, h) = (32, 32);
    let mut eff_m = vec![500.0_f32; w * h];

    // Basin in NW tile (`x in 2..16, y in 2..16`) at 50 m.
    for y in 2..16 {
        for x in 2..16 {
            eff_m[y * w + x] = 50.0;
        }
    }
    // Lower exit channel exclusively in SE tile (`x in 16..32, y in 16..32`) at 100 m, touching NW
    // ONLY diagonally at `(15, 15)` ↔ `(16, 16)`!
    for y in 16..32 {
        for x in 16..32 {
            eff_m[y * w + x] = 100.0;
        }
    }
    eff_m[15 * w + 15] = 80.0;
    eff_m[16 * w + 16] = 90.0;

    assert_tiled_equivalent(w, h, &eff_m, &[], &[4, 8, 16, 32]);
}

#[test]
fn tiled_matches_serial_on_meandering_channel_and_sinks() {
    let (w, h) = (64, 52);
    let mut eff_m = vec![300.0_f32; w * h];

    // Carve an S-shaped valley weaving horizontally back and forth across multiple tile seams.
    let mut elev = 40.0_f32;
    let segments: &[(usize, usize, usize)] = &[
        (8, 6, 56),
        (16, 6, 56),
        (24, 6, 56),
        (32, 6, 56),
        (40, 6, 56),
    ];
    for (seg_idx, &(y, x0, x1)) in segments.iter().enumerate() {
        for x in x0..=x1 {
            let rx = if seg_idx % 2 == 0 { x } else { x1 - (x - x0) };
            eff_m[y * w + rx] = elev;
            elev += 0.25;
        }
        if let Some(&(ny, _, _)) = segments.get(seg_idx + 1) {
            let turn_x = if seg_idx % 2 == 0 { x1 } else { x0 };
            for ty in y..=ny {
                eff_m[ty * w + turn_x] = elev;
                elev += 0.25;
            }
        }
    }
    // Open exit on the right edge at row 40.
    for x in 56..w {
        eff_m[40 * w + x] = 120.0;
    }

    // Place one sink on a tile boundary (`16, 16`) and one strictly inside a tile (`29, 24`).
    let sinks = [cell_u32(16 * w + 16), cell_u32(24 * w + 29)];
    assert_tiled_equivalent(w, h, &eff_m, &[], &[8, 13, 16, 25]);
    assert_tiled_equivalent(w, h, &eff_m, &sinks, &[8, 13, 16, 25]);
}

#[test]
fn tiled_matches_serial_on_ocean_coasts_islands_and_zero_marsh() {
    let (w, h) = (68, 54);
    let mut eff_m = vec![-250.0_f32; w * h];

    // Large island spanning multiple tiles, leaving entire ocean-only tiles on the west/north.
    for y in 18..50 {
        for x in 22..64 {
            let dx = x as f32 - 43.0;
            let dy = y as f32 - 34.0;
            let r = dx.hypot(dy);
            if r < 18.0 {
                // Caldera ring: high rim at r ~ 11, deep inner bowl at r < 7.
                eff_m[y * w + x] = if r < 7.0 {
                    15.0 + r
                } else if r < 13.0 {
                    180.0 - (r - 10.0).abs() * 20.0
                } else {
                    // Coastal marsh at exact 0.0 m touching ocean.
                    0.0
                };
            }
        }
    }
    // Add a second inland sink inside the caldera and an ocean-cell sink (must be harmless).
    let sinks = [cell_u32(34 * w + 43), cell_u32(5 * w + 5)];
    assert_tiled_equivalent(w, h, &eff_m, &[], &[8, 11, 17, 30]);
    assert_tiled_equivalent(w, h, &eff_m, &sinks, &[8, 11, 17, 30]);
}

#[test]
fn tiled_handles_flat_sheet_and_flat_labyrinth_across_seams() {
    // 1. 100% flat sheet draining to the open outer border.
    let (w1, h1) = (65, 53);
    let flat_sheet = vec![100.0_f32; w1 * h1];
    assert_tiled_equivalent(w1, h1, &flat_sheet, &[], &[6, 11, 17, 32]);

    // 2. Flat 1-cell-wide serpentine labyrinth at 50 m inside 500 m walls, with a single spill
    // outlet at the far end so flat-hop distances must cross the same seams back and forth.
    let (w2, h2) = (49, 41);
    let mut labyrinth = vec![500.0_f32; w2 * h2];
    let mut row = 3_usize;
    let mut dir_right = true;
    while row + 2 < h2 - 2 {
        for x in 3..w2 - 3 {
            labyrinth[row * w2 + x] = 50.0;
        }
        let turn_x = if dir_right { w2 - 4 } else { 3 };
        for ty in row..=(row + 2) {
            labyrinth[ty * w2 + turn_x] = 50.0;
        }
        row += 2;
        dir_right = !dir_right;
    }
    // Single exit at the start of the labyrinth to the west open edge.
    for x in 0..=3 {
        labyrinth[3 * w2 + x] = 50.0;
    }
    assert_tiled_equivalent(w2, h2, &labyrinth, &[], &[6, 9, 13, 24]);
}

#[test]
fn tiled_matches_serial_on_rough_and_quantized_random_terrains() {
    let (w, h) = (97, 83);
    let mut state = 0x5EED_CAFE_1234_5678_u64;
    let mut next_u32 = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 32) as u32
    };

    // Rough continuous terrain with ocean and peaks.
    let rough: Vec<f32> = (0..w * h)
        .map(|_| (next_u32() as f32 / u32::MAX as f32) * 1200.0 - 200.0)
        .collect();
    let sinks = [
        cell_u32(20 * w + 30),
        cell_u32(55 * w + 71),
        cell_u32(41 * w + 48),
    ];
    assert_tiled_equivalent(w, h, &rough, &[], &[10, 19, 32, 49]);
    assert_tiled_equivalent(w, h, &rough, &sinks, &[10, 19, 32, 49]);

    // Quantized staircase terrain (heavy ties & multi-tile equal-elevation flats).
    let quantized: Vec<f32> = (0..w * h)
        .map(|_| ((next_u32() % 12) as f32 - 2.0) * 10.0)
        .collect();
    assert_tiled_equivalent(w, h, &quantized, &[], &[10, 19, 32, 49]);
    assert_tiled_equivalent(w, h, &quantized, &sinks, &[10, 19, 32, 49]);
}

#[test]
fn tiled_spherical_banded_matches_serial_across_antimeridian_poles_and_all_land() {
    // 128×64 spherical grid triggers multiple polar row-merging bands (merged = 1, 2, 4, 8, ...).
    let raster = Grid::new(128, 64, 0.0_f32).expect("spherical grid");
    let geom = D8Geometry::from_grid(&raster);
    let n = geom.cell_count();
    assert!(
        geom.tiled_topology().bands.len() >= 5,
        "expected multiple polar merge bands"
    );

    let mut state = 0xD1CE_B00C_9876_5432_u64;
    let mut next_u32 = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 32) as u32
    };

    // 1. Continents straddling the ±180° seam and crossing polar merge transitions, with ocean.
    let mut mixed = vec![-300.0_f32; n];
    for (cell, slot) in mixed.iter_mut().enumerate() {
        let y = geom.row_of(cell);
        let (start, count) = geom.row_span(y);
        let k = cell - start;
        let lon_frac = k as f32 / count as f32;
        // Land continent wrapping across 0.0 / 1.0 (antimeridian) and reaching the north pole!
        let near_seam = lon_frac < 0.25 || lon_frac > 0.75;
        if near_seam && y < 48 {
            // Create a deep bowl straddling the antimeridian and polar merge boundary.
            let dist_bowl = (y as f32 - 14.0).abs();
            *slot = if dist_bowl < 6.0 && (lon_frac < 0.12 || lon_frac > 0.88) {
                25.0 + (next_u32() % 5) as f32
            } else {
                200.0 + (next_u32() % 100) as f32
            };
        }
    }
    assert_geom_tiled_equivalent(&geom, &mixed, &[], &[8, 16, 24, 48]);

    // 2. All-land spherical world (zero ocean, zero sinks — triggers global minimum outlet fallback).
    let all_land: Vec<f32> = (0..n)
        .map(|_| 50.0 + ((next_u32() % 15) as f32) * 20.0)
        .collect();
    assert_geom_tiled_equivalent(&geom, &all_land, &[], &[8, 16, 32, 64]);

    // 3. 100% flat all-land spherical world (worst-case multi-band + wrap flat relaxation).
    let mut flat_globe = vec![120.0_f32; n];
    flat_globe[n / 2] = 100.0;
    assert_geom_tiled_equivalent(&geom, &flat_globe, &[], &[8, 16, 32, 64]);
}

#[test]
fn parallel_waves_match_serial_on_single_outlet_funnel_and_spherical_globe() {
    // 1. Planar 256×256 (`65,536` cells > `PARALLEL_MIN_CELLS`) funnel draining EVERY interior cell
    //    into a single central sink — exercises multi-wave fanout from 1 root.
    let (w, h) = (256, 256);
    let geom_planar = D8Geometry::planar(w, h, 100.0);
    let cx = w / 2;
    let cy = h / 2;
    let mut eff_planar = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx as f32;
            let dy = y as f32 - cy as f32;
            // Bowl sloping inward toward the central sink, surrounded by a high outer rim.
            eff_planar[y * w + x] = 50.0 + dx.hypot(dy) * 5.0;
        }
    }
    let sink = cell_u32(cy * w + cx);
    eff_planar[sink as usize] = 1.0;

    let mut flow = DrainageNetwork::new(w * h);
    flow.sinks = vec![sink];
    let rain: Vec<f32> = (0..w * h).map(|i| 0.5 + (i % 7) as f32 * 0.2).collect();
    flow.route(&eff_planar, &geom_planar, &rain);

    assert_valid_wave_order_and_exact_gather(&geom_planar, &flow, &rain);

    // 2. Spherical 256×128 (`~24k`–`32k` merged cells) + 384×192 (`> 48k` merged cells >
    //    `PARALLEL_MIN_CELLS`) exercising spherical CSR donors + multi-wave passes.
    let raster = Grid::new(384, 192, 0.0_f32).expect("spherical grid");
    let geom_sphere = D8Geometry::from_grid(&raster);
    let ns = geom_sphere.cell_count();
    let mut state = 0xCAFE_BABE_1122_3344_u64;
    let eff_sphere: Vec<f32> = (0..ns)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((state >> 32) as u32 as f32 / u32::MAX as f32) * 1000.0 - 150.0
        })
        .collect();
    let rain_sphere: Vec<f32> = (0..ns).map(|i| 0.4 + (i % 5) as f32 * 0.3).collect();
    let mut flow_sphere = DrainageNetwork::new(ns);
    flow_sphere.route(&eff_sphere, &geom_sphere, &rain_sphere);

    assert_valid_wave_order_and_exact_gather(&geom_sphere, &flow_sphere, &rain_sphere);
}

fn assert_valid_wave_order_and_exact_gather(
    geom: &D8Geometry,
    flow: &DrainageNetwork,
    rain: &[f32],
) {
    let n = flow.receiver.len();
    let active_count = flow.receiver.iter().filter(|&&r| r != NO_RECEIVER).count();
    assert_eq!(
        flow.order.len(),
        active_count,
        "order must cover all active cells"
    );

    // Verify `flow.order` is a valid upstream → downstream topological ordering (every cell
    // appears strictly before its receiver).
    let mut pos = vec![usize::MAX; n];
    for (p, &u) in flow.order.iter().enumerate() {
        assert_eq!(pos[u as usize], usize::MAX, "duplicate cell in flow.order");
        pos[u as usize] = p;
    }
    for &u_u32 in &flow.order {
        let u = u_u32 as usize;
        let r = flow.receiver[u] as usize;
        if flow.receiver[r] != NO_RECEIVER {
            assert!(
                pos[u] < pos[r],
                "cell {u} (pos {}) must precede its receiver {r} (pos {})",
                pos[u],
                pos[r]
            );
        }
    }

    // Compare parallel wave-gathered `drainage_m2` bit-for-bit against a serial donor gather.
    let mut ref_area: Vec<f32> = (0..n)
        .map(|i| {
            if flow.receiver[i] == NO_RECEIVER {
                0.0
            } else {
                crate::grid::to_f32(geom.cell_area_m2(i) * f64::from(rain[i]))
            }
        })
        .collect();
    for &u_u32 in &flow.order {
        let u = u_u32 as usize;
        let mut sum = ref_area[u];
        flow.for_each_donor(u, |d| sum += ref_area[d]);
        ref_area[u] = sum;
    }
    for &o_u32 in flow.outlet_roots() {
        let o = o_u32 as usize;
        let mut sum = ref_area[o];
        flow.for_each_donor(o, |d| sum += ref_area[d]);
        ref_area[o] = sum;
    }
    for (i, (&got, &want)) in flow.drainage_m2.iter().zip(&ref_area).enumerate() {
        assert_eq!(
            got.to_bits(),
            want.to_bits(),
            "drainage_m2 mismatch at cell {i}: got {got}, want {want}"
        );
    }

    // Compare a downstream → upstream nonlinear recurrence (same shape as `Rivers::incise`)
    // executed via `for_each_wave_downstream` bit-for-bit against a serial `.rev()` sweep.
    let initial: Vec<f64> = (0..n).map(|i| 500.0 + (i % 97) as f64).collect();
    let mut serial_h = initial.clone();
    for &u_u32 in flow.order.iter().rev() {
        let u = u_u32 as usize;
        let r = flow.receiver[u] as usize;
        let bed = serial_h[r].max(0.0);
        if serial_h[u] > bed {
            let f = 0.05 * f64::from(flow.drainage_m2[u]).sqrt() / 100.0;
            serial_h[u] = f.mul_add(bed, serial_h[u]) / (1.0 + f);
        }
    }
    let mut par_h = initial;
    let par_bits = std::sync::atomic::AtomicU64::from_mut_slice(
        bytemuck::cast_slice_mut::<f64, u64>(&mut par_h),
    );
    flow.for_each_wave_downstream(|chunk| {
        for &u_u32 in chunk.iter().rev() {
            let u = u_u32 as usize;
            let r = flow.receiver[u] as usize;
            let bed =
                f64::from_bits(par_bits[r].load(std::sync::atomic::Ordering::Relaxed)).max(0.0);
            let h = f64::from_bits(par_bits[u].load(std::sync::atomic::Ordering::Relaxed));
            if h > bed {
                let f = 0.05 * f64::from(flow.drainage_m2[u]).sqrt() / 100.0;
                let lowered = f.mul_add(bed, h) / (1.0 + f);
                par_bits[u].store(lowered.to_bits(), std::sync::atomic::Ordering::Relaxed);
            }
        }
    });
    for (i, (&got, &want)) in par_h.iter().zip(&serial_h).enumerate() {
        assert_eq!(
            got.to_bits(),
            want.to_bits(),
            "downstream wave recurrence mismatch at cell {i}: got {got}, want {want}"
        );
    }
}
