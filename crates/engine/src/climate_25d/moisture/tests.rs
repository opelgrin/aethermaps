//! Unit and physical-invariant tests for Stage 1.4 moisture transport and orography.

use crate::climate::{NoopObserver, OrographicDownscaleParams, SimClimate, SimConfig};
use crate::climate_25d::simulate_climate;
use crate::grid::{Grid, to_f32};
use crate::params::PlanetParams;
use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

use super::budget::OrographicBudget;
use super::forcing::{
    budyko_recycle_fraction, local_condensation_rate, relative_humidity_condensation_factor,
    split_recycling_rates,
};
use super::orography::{
    OrographicColumn, OrographicContext, OrographicFields, OrographicRow,
    downscale_orographic_precip_month_mm, orographic_factor,
};

/// Annual rain (`mm/yr`) as the editor shows it.
fn annual_precip_on_edit_grid_mm(sim: &SimClimate, effective_elev_m: &Grid<f32>) -> Grid<f32> {
    crate::compute_edit_products(sim, effective_elev_m, &PlanetParams::default())
        .unwrap()
        .hydrology
        .annual_precip_mm
}

#[test]
fn cordillera_exhibits_clear_orographic_rain_shadow_and_global_precip_in_bounds() {
    let world = generate_synthetic_world(
        SyntheticWorldKind::Cordillera,
        256,
        128,
        SyntheticWorldKind::Cordillera.default_seed(),
    )
    .unwrap();
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    assert!(sim.is_valid());

    let annual_syn = sim.moisture.annual_precip_synoptic_mm();
    let global_mean_mm = annual_syn.area_weighted_mean();
    assert!(
        (650.0..=1_350.0).contains(&global_mean_mm),
        "expected realistic global mean precip, got {global_mean_mm:.1} mm/yr"
    );

    // Downscale onto edit grid and verify crisp mid-latitude westerly rain shadow across
    // the N-S cordillera spine (west flank wet >> east flank lee shadow at ~42°N).
    let edit_elev = world.effective_grid(0.0);
    let annual_edit = annual_precip_on_edit_grid_mm(&sim, &edit_elev);
    assert!(
        annual_edit
            .as_slice()
            .iter()
            .all(|&p| p.is_finite() && p >= 0.0)
    );

    // Find the peak ridge longitude at ~42°N on the cordillera continent
    let (_, ry) = edit_elev.nearest_cell(42.0, 0.0);
    let mut ridge_x = 0;
    let mut ridge_h = f32::NEG_INFINITY;
    for x in 0..edit_elev.width() {
        let h = *edit_elev.get(x, ry);
        if h > ridge_h {
            ridge_h = h;
            ridge_x = x;
        }
    }
    assert!(ridge_h > 2_500.0, "expected high cordillera ridge at 42°N");

    let ridge_lon = edit_elev.lon_deg(ridge_x);
    // Westerlies blow W -> E at 42°N: windward is west of ridge, lee rain shadow is east.
    let windward_mm = annual_edit.sample_bilinear(42.0, ridge_lon - 5.0);
    let leeward_mm = annual_edit.sample_bilinear(42.0, ridge_lon + 6.0);
    assert!(
        windward_mm > leeward_mm * 1.4,
        "expected crisp westerly rain shadow on cordillera: windward={windward_mm:.0} mm, leeward={leeward_mm:.0} mm"
    );
}

#[test]
fn moisture_factor_scales_precipitation_monotonically() {
    let world = generate_synthetic_world(
        SyntheticWorldKind::Supercontinent,
        128,
        64,
        SyntheticWorldKind::Supercontinent.default_seed(),
    )
    .unwrap();
    let cfg = SimConfig::new(72, 36);

    let dry = simulate_climate(
        &world,
        &PlanetParams {
            moisture_factor: 0.5,
            ..PlanetParams::default()
        },
        &cfg,
        &mut NoopObserver,
    )
    .unwrap();
    let wet = simulate_climate(
        &world,
        &PlanetParams {
            moisture_factor: 1.5,
            ..PlanetParams::default()
        },
        &cfg,
        &mut NoopObserver,
    )
    .unwrap();

    let p_dry = dry
        .moisture
        .annual_precip_synoptic_mm()
        .area_weighted_mean();
    let p_wet = wet
        .moisture
        .annual_precip_synoptic_mm()
        .area_weighted_mean();
    assert!(
        p_wet > p_dry * 2.5,
        "expected monotonic moisture scaling: dry={p_dry:.1}, wet={p_wet:.1}"
    );
}

#[test]
fn high_res_precipitation_is_smooth_across_subtropical_transition_latitudes() {
    // Flat rectangular continent spanning ±55° × ±45° so there are zero mountain slopes or
    // coastline edges inside ±20°..±44°; any spike there must come from atmospheric/moisture
    // latitude kinks rather than terrain.
    let edit = Grid::from_fn(256, 128, |x, y| {
        let lat = crate::grid::lat_deg_for_row(y, 128);
        let lon = crate::grid::lon_deg_for_col(x, 256);
        if lat.abs() <= 55.0 && lon.abs() <= 45.0 {
            200.0_f32
        } else {
            -3_000.0_f32
        }
    })
    .unwrap();
    let world = crate::elevation::WorldElevation::new(edit).unwrap();
    // High-res simulation grid (`360×180`, 1° spacing) where any C0 kink in P_trop would
    // differentiate into a sharp 1-row Dirac-delta precipitation spike at ±26° or ±38°.
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(360, 180),
        &mut NoopObserver,
    )
    .unwrap();

    let ann = sim.moisture.annual_precip_synoptic_mm();
    let (w, h) = (ann.width(), ann.height());
    let mut max_rel_spike = 0.0_f64;
    let mut worst_info = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for lon_deg in [-25.0_f64, 0.0_f64, 25.0_f64] {
        let (x, _) = ann.nearest_cell(30.0, lon_deg);
        for y in 1..h - 1 {
            let lat = ann.lat_deg(y);
            let abs_lat = lat.abs();
            if !(20.0..=44.0).contains(&abs_lat) {
                continue;
            }
            let p_prev = f64::from(*ann.get(x, y - 1));
            let p_cur = f64::from(*ann.get(x, y));
            let p_next = f64::from(*ann.get(x, y + 1));
            let neighbor_avg = f64::midpoint(p_prev, p_next);
            let rel_spike = (p_cur - neighbor_avg).abs() / neighbor_avg.max(150.0);
            if rel_spike > max_rel_spike {
                max_rel_spike = rel_spike;
                worst_info = (lat, lon_deg, p_prev, p_cur, p_next);
            }
        }
    }
    assert!(
        max_rel_spike < 0.15 && w == 360,
        "detected sharp meridional precipitation spike across ±20°..±44°: max_rel_spike={max_rel_spike:.3} at lat={:.2}, lon={:.1} ({:.1}, {:.1}, {:.1})",
        worst_info.0,
        worst_info.1,
        worst_info.2,
        worst_info.3,
        worst_info.4
    );
}

#[test]
fn budyko_recycling_and_rh_gating_obey_physical_bounds() {
    let r_max = 0.72;
    assert_eq!(budyko_recycle_fraction(100.0, 0.0, r_max), 0.0);
    // Water-limited (arid) recycles more fractionally than energy-limited (very wet),
    // while staying capped at `r_max`.
    let r_arid = budyko_recycle_fraction(15.0, 150.0, r_max);
    let r_mid = budyko_recycle_fraction(150.0, 100.0, r_max);
    let r_wet = budyko_recycle_fraction(300.0, 60.0, r_max);
    assert!(r_arid <= r_max + 1.0e-12);
    assert!(r_arid > r_mid && r_mid > r_wet && r_wet > 0.0);

    // Condensation efficiency rises monotonically with relative humidity and stays bounded.
    let rh_dry = relative_humidity_condensation_factor(8.0, 50.0);
    let rh_mid = relative_humidity_condensation_factor(25.0, 50.0);
    let rh_wet = relative_humidity_condensation_factor(45.0, 50.0);
    assert!(rh_dry < rh_mid && rh_mid < rh_wet);
    assert!(rh_dry >= 0.12 && rh_wet <= 2.4);
}

#[test]
fn gentle_coastal_slopes_do_not_inflate_edit_grid_precipitation() {
    // Gentle ramp rising from 0 m to 200 m over 30° longitude (~3000 km) should fall inside
    // the orographic deadzone so edit-grid downscaling matches synoptic precipitation closely.
    let edit = Grid::from_fn(256, 128, |x, y| {
        let lat = crate::grid::lat_deg_for_row(y, 128);
        let lon = crate::grid::lon_deg_for_col(x, 256);
        if (35.0..=60.0).contains(&lat) && (-30.0..=30.0).contains(&lon) {
            let frac = to_f32((lon + 30.0) / 60.0);
            20.0 + 180.0 * frac
        } else {
            -3_000.0_f32
        }
    })
    .unwrap();
    let world = crate::elevation::WorldElevation::new(edit).unwrap();
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    let eff = world.effective_grid(0.0);
    let p_syn = sim.moisture.annual_precip_synoptic_mm();
    let p_edit = annual_precip_on_edit_grid_mm(&sim, &eff)
        .downsample_area_weighted(90, 45)
        .unwrap();

    let (mut sum_syn, mut sum_edit) = (0.0_f64, 0.0_f64);
    for (i, &is_ocean) in sim.ocean_mask.as_slice().iter().enumerate() {
        if is_ocean == 0 {
            sum_syn += f64::from(p_syn.as_slice()[i]);
            sum_edit += f64::from(p_edit.as_slice()[i]);
        }
    }
    let ratio = sum_edit / sum_syn;
    assert!(
        (0.95..=1.05).contains(&ratio),
        "gentle coastal ramp should not distort land precip: P_edit/P_syn={ratio:.3}"
    );
}

#[test]
fn equatorial_cordillera_east_flank_sustains_year_round_af_rainforest() {
    let world = generate_synthetic_world(
        SyntheticWorldKind::Cordillera,
        256,
        128,
        SyntheticWorldKind::Cordillera.default_seed(),
    )
    .unwrap();
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    let eff = world.effective_grid(0.0);
    let cls = crate::compute_edit_products(&sim, &eff, &PlanetParams::default())
        .unwrap()
        .classification;
    let mut land_area = 0.0_f64;
    let mut af_area = 0.0_f64;
    for y in 0..eff.height() {
        let a = eff.cell_area_m2(y);
        for x in 0..eff.width() {
            let k = *cls.koppen.get(x, y);
            if k != 0 {
                land_area += a;
                if k == crate::classification::KoppenClass::Af.id() {
                    af_area += a;
                }
            }
        }
    }
    let af_pct = 100.0 * af_area / land_area;
    assert!(
        af_pct > 1.2,
        "expected meaningful equatorial Af rainforest band on Cordillera, got {af_pct:.2}%"
    );
}

#[test]
fn split_recycling_rates_satisfies_m_matrix_floor_without_land_convergence_inflation() {
    let conv_gain = 1.07;
    for &gamma_base in &[2.0e-7, 1.5e-6, 5.0e-6] {
        for &conv in &[0.0, 5.0e-7, 3.0e-6, 1.0e-5] {
            let (net_ocean, rec_ocean) =
                split_recycling_rates(gamma_base, conv, conv, 0.0, conv_gain);
            assert_eq!(rec_ocean, 0.0);
            let tot_ocean = net_ocean + rec_ocean;

            for &r in &[0.2, 0.5, 0.72] {
                let (net_land, rec_land) =
                    split_recycling_rates(gamma_base, conv, conv, r, conv_gain);
                let floor = conv * 1.05 + 1.0e-7;
                assert!(
                    net_land >= floor - 1.0e-18,
                    "M-matrix floor violated: net={net_land} < floor={floor}"
                );
                assert!(rec_land >= 0.0);
                let tot_land = net_land + rec_land;
                assert!(
                    (tot_land - tot_ocean).abs() < 1.0e-15,
                    "total condensation must not inflate by 1/(1-r) over land: ocean={tot_ocean}, land={tot_land}"
                );
            }
        }
    }
}

#[test]
fn orographic_downscale_is_smooth_across_calm_itcz_wind_reversals() {
    // High mountain range centered at 17.5°N with flat basin south of ~15°N, and winds
    // reversing smoothly through (u, v) = (0, 0) right at 15°N (crossing `speed = 0.25 m/s`
    // and flipping upwind direction 180° from the mountain range to the flat basin).
    let edit_w = 1024;
    let edit_h = 512;
    let edit = Grid::from_fn(edit_w, edit_h, |_, y| {
        let lat = crate::grid::lat_deg_for_row(y, edit_h);
        let ridge = (-((lat - 17.5) / 1.1).powi(2)).exp();
        to_f32(400.0 + 3_200.0 * ridge)
    })
    .unwrap();

    let sim_w = 180;
    let sim_h = 90;
    let p_syn = Grid::new(sim_w, sim_h, 200.0_f32).unwrap();
    let u_q = Grid::from_fn(sim_w, sim_h, |_, y| {
        let lat = crate::grid::lat_deg_for_row(y, sim_h);
        to_f32(((15.0 - lat) * 0.35).clamp(-6.0, 6.0))
    })
    .unwrap();
    let v_q = Grid::from_fn(sim_w, sim_h, |_, y| {
        let lat = crate::grid::lat_deg_for_row(y, sim_h);
        to_f32(((15.0 - lat) * 0.45).clamp(-6.0, 6.0))
    })
    .unwrap();

    let p_edit = downscale_orographic_precip_month_mm(
        &OrographicFields {
            precip_synoptic_mm: &p_syn,
            wind_u_mps: &u_q,
            wind_v_mps: &v_q,
            edit_effective_elev_m: &edit,
        },
        &OrographicDownscaleParams::default(),
    )
    .unwrap();

    let x = edit_w / 2;
    let mut max_weak_wind_df = 0.0_f64;
    for y in 0..edit_h - 1 {
        let lat0 = edit.lat_deg(y);
        let lat1 = edit.lat_deg(y + 1);
        if !(12.0..=16.5).contains(&lat0) {
            continue;
        }
        let s0 = f64::from(u_q.sample_bilinear(lat0, 0.0))
            .hypot(f64::from(v_q.sample_bilinear(lat0, 0.0)));
        let s1 = f64::from(u_q.sample_bilinear(lat1, 0.0))
            .hypot(f64::from(v_q.sample_bilinear(lat1, 0.0)));
        if s0.min(s1) < 1.2 {
            let f0 = f64::from(*p_edit.get(x, y)) / 200.0;
            let f1 = f64::from(*p_edit.get(x, y + 1)) / 200.0;
            max_weak_wind_df = max_weak_wind_df.max((f1 - f0).abs());
        }
    }
    assert!(
        max_weak_wind_df < 0.05,
        "detected sharp cliff across calm ITCZ wind reversal: max_df={max_weak_wind_df:.3}"
    );
}

#[test]
fn narrow_sculpted_ridge_casts_smooth_non_striped_rain_shadow() {
    // Narrow ~35 km-wide (sigma = 0.16° ≈ 18 km), 3000 m N–S ridge at lon = 0° under steady
    // 8 m/s westerlies; downwind shadow must recover smoothly without sparse-ray echo stripes.
    let edit_w = 1024;
    let edit_h = 512;
    let edit = Grid::from_fn(edit_w, edit_h, |x, _| {
        let lon = crate::grid::lon_deg_for_col(x, edit_w);
        let ridge = (-((lon) / 0.16).powi(2)).exp();
        to_f32(200.0 + 3_000.0 * ridge)
    })
    .unwrap();

    let p_syn = Grid::new(90, 45, 150.0_f32).unwrap();
    let u_q = Grid::new(90, 45, 8.0_f32).unwrap();
    let v_q = Grid::new(90, 45, 0.0_f32).unwrap();
    let p_edit = downscale_orographic_precip_month_mm(
        &OrographicFields {
            precip_synoptic_mm: &p_syn,
            wind_u_mps: &u_q,
            wind_v_mps: &v_q,
            edit_effective_elev_m: &edit,
        },
        &OrographicDownscaleParams::default(),
    )
    .unwrap();

    let (_, eq_y) = edit.nearest_cell(0.0, 0.0);
    // Sample downwind from +0.5° (~55 km) to +3.5° (~390 km) east of the ridge.
    let mut downwind = Vec::new();
    for x in 0..edit_w {
        let lon = edit.lon_deg(x);
        if (0.5..=3.5).contains(&lon) {
            downwind.push((lon, f64::from(*p_edit.get(x, eq_y))));
        }
    }
    let min_p = downwind
        .iter()
        .map(|&(_, p)| p)
        .fold(f64::INFINITY, f64::min);
    let far_p = downwind.last().unwrap().1;
    assert!(
        min_p < 150.0 * 0.65,
        "expected clear lee rain shadow behind narrow ridge, got min_p={min_p:.1}"
    );
    assert!(
        (far_p - 150.0).abs() < 5.0,
        "expected rain shadow to recover smoothly far downwind, got far_p={far_p:.1}"
    );

    // Once past the shadow minimum, recovery must not exhibit large secondary dips (echo stripes).
    let min_idx = downwind
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.1.partial_cmp(&b.1.1).unwrap())
        .unwrap()
        .0;
    let mut max_echo_dip = 0.0_f64;
    let mut running_peak = downwind[min_idx].1;
    for &(_, p) in &downwind[min_idx + 1..] {
        running_peak = running_peak.max(p);
        max_echo_dip = max_echo_dip.max(running_peak - p);
    }
    assert!(
        max_echo_dip < 150.0 * 0.04,
        "detected discrete-ray echo stripes in downwind rain shadow: max_echo_dip={max_echo_dip:.1} mm"
    );
}

/// Rain (`mm·m²`) of `field` over land and sea, sampled at the cells of `elev`.
fn rain_total(field: &Grid<f32>, elev: &Grid<f32>) -> f64 {
    let mut sum = 0.0;
    for y in 0..elev.height() {
        for x in 0..elev.width() {
            let mm = field.sample_bilinear(elev.lat_deg(y), elev.lon_deg(x));
            sum += f64::from(mm) * elev.cell_area_m2(y);
        }
    }
    sum
}

/// Synoptic and downscaled rain over rough islands and ranges, with everything shifted east by
/// `shift_deg` (`180°` keeps every grid aligned).
fn downscale_rough_land(shift_deg: f64) -> (Grid<f32>, Grid<f32>, Grid<f32>) {
    let (w, h) = (512, 256);
    let edit = Grid::from_fn(w, h, |x, y| {
        let lon = (crate::grid::lon_deg_for_col(x, w) - shift_deg).to_radians();
        let lat = crate::grid::lat_deg_for_row(y, h).to_radians();
        let relief = (3.0 * lon).sin() * (4.0 * lat).cos() + 0.6 * (40.0 * lon + 21.0 * lat).sin();
        to_f32(2_500.0 * relief)
    })
    .unwrap();
    let sim = |f: fn(f64, f64) -> f64| {
        Grid::from_fn(90, 45, |x, y| {
            let lon = (crate::grid::lon_deg_for_col(x, 90) - shift_deg).to_radians();
            to_f32(f(lon, crate::grid::lat_deg_for_row(y, 45).to_radians()))
        })
        .unwrap()
    };
    let p_syn = sim(|lon, lat| 120.0 + 80.0 * (2.0 * lon).cos() * lat.cos());
    let u_q = sim(|lon, lat| 9.0 * (3.0 * lat).cos() + 2.0 * lon.sin());
    let v_q = sim(|lon, lat| 4.0 * (2.0 * lon + lat).sin());
    let p_edit = downscale_orographic_precip_month_mm(
        &OrographicFields {
            precip_synoptic_mm: &p_syn,
            wind_u_mps: &u_q,
            wind_v_mps: &v_q,
            edit_effective_elev_m: &edit,
        },
        &OrographicDownscaleParams::default(),
    )
    .unwrap();
    (edit, p_syn, p_edit)
}

#[test]
fn orographic_downscale_never_adds_rain() {
    let (edit, p_syn, p_edit) = downscale_rough_land(0.0);
    let before = rain_total(&p_syn, &edit);
    let after = rain_total(&p_edit, &edit);
    let ratio = after / before;
    // This land is all steep relief, so shadows outweigh windward gains by more than on real maps.
    assert!(
        (0.8..=1.0 + 1.0e-6).contains(&ratio),
        "rain total changed by a factor of {ratio:.6}"
    );

    // The balance must not be met by switching the modulation off.
    let (mut wettest, mut driest) = (0.0_f32, f32::INFINITY);
    for y in 64..192 {
        for x in 0..edit.width() {
            if *edit.get(x, y) >= 0.0 {
                let ratio =
                    p_edit.get(x, y) / p_syn.sample_bilinear(edit.lat_deg(y), edit.lon_deg(x));
                wettest = wettest.max(ratio);
                driest = driest.min(ratio);
            }
        }
    }
    assert!(
        wettest > 1.5 && driest < 0.5,
        "expected windward/lee contrast, got factors {driest:.2}..{wettest:.2}"
    );
}

#[test]
fn orographic_balance_has_no_seam_at_the_date_line() {
    let (_, _, centred) = downscale_rough_land(0.0);
    let (_, _, shifted) = downscale_rough_land(180.0);
    let (w, h) = (centred.width(), centred.height());
    for y in 0..h {
        for x in 0..w {
            let a = *centred.get(x, y);
            let b = *shifted.get((x + w / 2) % w, y);
            assert!(
                (a - b).abs() <= 1.0e-3 * a.max(1.0),
                "rain depends on longitude at ({x}, {y}): {a} vs {b}"
            );
        }
    }
}

#[test]
fn humid_air_never_condenses_more_than_saturated_ascent_on_slopes() {
    let gamma_orog = 1.0e-5;
    let slope_rate = |rh| {
        let rh_factor = relative_humidity_condensation_factor(rh * 20.0, 20.0);
        local_condensation_rate(0.0, gamma_orog, rh_factor)
    };
    let mut previous = 0.0;
    for rh in [0.1, 0.3, 0.55, 0.8, 1.0, 1.5] {
        let rate = slope_rate(rh);
        assert!(
            rate >= previous && rate <= gamma_orog,
            "slope rainout {rate} at RH {rh} exceeds the saturated rate {gamma_orog}"
        );
        previous = rate;
    }
    assert!(slope_rate(0.2) < 0.5 * gamma_orog, "dry air rains out less");
}

#[test]
fn moisture_stage_stays_valid_and_ordered_across_planet_param_extremes() {
    let world = generate_synthetic_world(
        SyntheticWorldKind::Cordillera,
        128,
        64,
        SyntheticWorldKind::Cordillera.default_seed(),
    )
    .unwrap();
    let cfg = SimConfig::new(72, 36);

    let cold = simulate_climate(
        &world,
        &PlanetParams {
            global_temp_offset_c: -8.0,
            ..PlanetParams::default()
        },
        &cfg,
        &mut NoopObserver,
    )
    .unwrap();
    let hot = simulate_climate(
        &world,
        &PlanetParams {
            global_temp_offset_c: 8.0,
            ..PlanetParams::default()
        },
        &cfg,
        &mut NoopObserver,
    )
    .unwrap();
    let low_tilt = simulate_climate(
        &world,
        &PlanetParams {
            axial_tilt_deg: 10.0,
            ..PlanetParams::default()
        },
        &cfg,
        &mut NoopObserver,
    )
    .unwrap();
    let high_tilt = simulate_climate(
        &world,
        &PlanetParams {
            axial_tilt_deg: 35.0,
            ..PlanetParams::default()
        },
        &cfg,
        &mut NoopObserver,
    )
    .unwrap();

    for sim in [&cold, &hot, &low_tilt, &high_tilt] {
        assert!(sim.is_valid());
        let p_mean = sim
            .moisture
            .annual_precip_synoptic_mm()
            .area_weighted_mean();
        assert!(
            (300.0..=2_200.0).contains(&p_mean),
            "global mean precip out of plausible range: {p_mean:.1}"
        );
    }

    let p_cold = cold
        .moisture
        .annual_precip_synoptic_mm()
        .area_weighted_mean();
    let p_hot = hot
        .moisture
        .annual_precip_synoptic_mm()
        .area_weighted_mean();
    assert!(
        p_hot > p_cold * 1.4,
        "warmer planet should have stronger hydrologic cycle: cold={p_cold:.1}, hot={p_hot:.1}"
    );
}

/// Downscaled rain (`mm`) over `edit` under a uniform `100 mm` supply and `10 m/s` westerly.
fn downscale_uniform_westerly(edit: &Grid<f32>) -> Grid<f32> {
    let uniform = |value: f32| Grid::new(90, 45, value).unwrap();
    downscale_orographic_precip_month_mm(
        &OrographicFields {
            precip_synoptic_mm: &uniform(100.0),
            wind_u_mps: &uniform(10.0),
            wind_v_mps: &uniform(0.0),
            edit_effective_elev_m: edit,
        },
        &OrographicDownscaleParams::default(),
    )
    .unwrap()
}

#[test]
fn orographic_balance_treats_a_ridge_alike_at_every_latitude() {
    // A pole-to-pole ridge on a plain, equally wide in km everywhere, so only the balance can make
    // its rain depend on latitude.
    let (w, h) = (1024, 512);
    let east_km = |x: usize, y: usize| {
        let km_per_deg = 111.2 * crate::grid::lat_deg_for_row(y, h).to_radians().cos();
        crate::grid::lon_deg_for_col(x, w) * km_per_deg
    };
    let edit = Grid::from_fn(w, h, |x, y| {
        to_f32(200.0 + 3_000.0 * (-(east_km(x, y) / 170.0).powi(2)).exp())
    })
    .unwrap();
    let rain = downscale_uniform_westerly(&edit);

    let row_range = |lat: f64, west_km: f64, east_limit_km: f64| {
        let y = edit.nearest_cell(lat, 0.0).1;
        (0..w)
            .filter(|&x| (west_km..=east_limit_km).contains(&east_km(x, y)))
            .map(|x| *rain.get(x, y))
            .fold((f32::INFINITY, 0.0_f32), |(lo, hi), p| {
                (lo.min(p), hi.max(p))
            })
    };
    let (_, tropical_peak) = row_range(10.0, -1_000.0, 1_000.0);
    assert!(tropical_peak > 130.0, "windward gain lost: {tropical_peak}");
    for lat in [-75.0, -60.0, 30.0, 45.0, 60.0, 75.0] {
        let (driest, peak) = row_range(lat, -1_000.0, 1_000.0);
        assert!(
            (0.9..=1.15).contains(&(peak / tropical_peak)),
            "{lat}°: ridge peak {peak:.0} mm vs {tropical_peak:.0} mm at 10°"
        );
        // Only the gains are scaled back: shadows keep their floor and the plain its supply.
        let floor = 100.0 * OrographicDownscaleParams::default().min_factor;
        assert!(
            f64::from(driest) > floor - 1.0e-3,
            "{lat}°: rain shadow {driest:.1} mm below the {floor:.1} mm floor"
        );
        let (plain_lo, plain_hi) = row_range(lat, -900.0, -500.0);
        assert!(
            (plain_lo - 100.0).abs() < 0.1 && (plain_hi - 100.0).abs() < 0.1,
            "{lat}°: upwind plain got {plain_lo:.1}..{plain_hi:.1} mm"
        );
    }
}

#[test]
fn small_islands_are_balanced_wherever_they_fall_on_the_sample_grid() {
    // Fine enough that cells away from coasts are skipped; the islands are smaller than the sample
    // spacing, and so are their rain shadows over the sea.
    let (w, h) = (2048, 1024);
    let mut islands_mm = Vec::new();
    for (x0, y0) in [
        (1000, 350),
        (1001, 350),
        (1000, 351),
        (1001, 351),
        (1002, 353),
    ] {
        let edit = Grid::from_fn(w, h, |x, y| {
            if x == x0 && y == y0 {
                3_000.0
            } else {
                -3_000.0
            }
        })
        .unwrap();
        let rain = downscale_uniform_westerly(&edit);
        let (mut gained, mut lost) = (0.0, 0.0);
        for y in 0..h {
            for x in 0..w {
                let change = (f64::from(*rain.get(x, y)) - 100.0) * edit.cell_area_m2(y);
                gained += change.max(0.0);
                lost += (-change).max(0.0);
            }
        }
        assert!(
            gained <= lost * (1.0 + 1.0e-6),
            "island at ({x0}, {y0}) adds rain: gained {gained:.3e}, lost {lost:.3e}"
        );
        islands_mm.push(*rain.get(x0, y0));
    }
    let (least, most) = islands_mm
        .iter()
        .fold((f32::INFINITY, 0.0_f32), |(lo, hi), &mm| {
            (lo.min(mm), hi.max(mm))
        });
    assert!(
        most / least < 1.02,
        "rain depends on the sample grid: {islands_mm:?}"
    );
}

#[test]
fn rain_shadow_continues_over_the_sea() {
    // A 3000 m range whose lee coast lies 80 km behind the crest, in a wind from the west.
    let (w, h) = (1024, 512);
    let km_per_cell = 360.0 / w as f64 * 111.2 * 45.0_f64.to_radians().cos();
    let east_km = |x: usize| (x as f64 - 512.0) * km_per_cell;
    let edit = Grid::from_fn(w, h, |x, y| {
        let lat = crate::grid::lat_deg_for_row(y, h);
        if (35.0..=55.0).contains(&lat) && (-300.0..=80.0).contains(&east_km(x)) {
            to_f32(200.0 + 3_000.0 * (-(east_km(x) / 60.0).powi(2)).exp())
        } else {
            -3_000.0
        }
    })
    .unwrap();
    let rain = downscale_uniform_westerly(&edit);
    let y = edit.nearest_cell(45.0, 0.0).1;
    let coast = (512..w).find(|&x| *edit.get(x, y) < 0.0).unwrap();
    let (on_land, at_sea) = (*rain.get(coast - 1, y), *rain.get(coast, y));
    assert!(on_land < 40.0, "no rain shadow on land: {on_land:.0} mm");
    assert!(
        (0.8..=1.25).contains(&(at_sea / on_land)),
        "rain jumps from {on_land:.0} to {at_sea:.0} mm at the coast"
    );
    // It fades without another jump, and open sea keeps its rain.
    for x in coast..w - 1 {
        let (here, next) = (*rain.get(x, y), *rain.get(x + 1, y));
        assert!((next - here).abs() < 25.0, "{here:.0} to {next:.0} mm");
        if east_km(x) > 500.0 {
            assert!((here - 100.0).abs() < 1.0e-3, "open sea got {here:.1} mm");
        }
    }
}

#[test]
fn no_wind_brings_mountain_air_to_the_open_sea() {
    // Peaks at many latitudes. Near a pole, a short way crosses many columns.
    let (w, h) = (512, 256);
    let peaks = [
        (100, 2),
        (300, 12),
        (420, 40),
        (60, 128),
        (200, 200),
        (350, 250),
    ];
    let edit = Grid::from_fn(w, h, |x, y| {
        if peaks.contains(&(x, y)) {
            6_000.0
        } else {
            -3_000.0
        }
    })
    .unwrap();
    let params = OrographicDownscaleParams::default();
    let ctx = OrographicContext::for_edit_grid(&edit, params);
    let uniform = |value: f64| Grid::new(90, 45, to_f32(value)).unwrap();
    let rain = uniform(100.0);
    for direction in 0..16 {
        let (v, u) = (f64::from(direction) * std::f64::consts::PI / 8.0).sin_cos();
        // Strong enough for the longest drift of clouds.
        let (wind_u, wind_v) = (uniform(60.0 * u), uniform(60.0 * v));
        let fields = |_| OrographicFields {
            precip_synoptic_mm: &rain,
            wind_u_mps: &wind_u,
            wind_v_mps: &wind_v,
            edit_effective_elev_m: &edit,
        };
        let budget = OrographicBudget::new(fields, &params).unwrap();
        let mut open_sea = 0;
        for y in 0..h {
            let row = OrographicRow::new(&rain, budget.month(0), edit.lat_deg(y));
            for x in (0..w).filter(|&x| budget.is_open_sea(x, y)) {
                let column = OrographicColumn::new(&rain, budget.month(0), edit.lon_deg(x));
                let cell = row.cell(column, f64::from(*edit.get(x, y)));
                let factor = orographic_factor(&fields(0), cell, &ctx);
                assert_eq!(factor, 1.0, "at ({x}, {y}) in wind {direction}");
                open_sea += 1;
            }
        }
        assert!(2 * open_sea > w * h, "only {open_sea} cells of open sea");
    }
}
