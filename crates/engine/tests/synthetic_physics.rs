//! Idealized synthetic physics benchmark suite (zero binary fixtures).
//!
//! Each test isolates a single physical regime on a clean procedural world (aqua-planet, flat
//! slab continent, single N–S ridge, resolution-invariance pair, and closed inland basin) so
//! regressions in circulation, moisture reach, rain shadows, or hydrology show up directly
//! without Earth geographic confounding.
//!
//! This suite is intended to grow alongside the engine: when fixing a cross-stage physics bug
//! or adding a new physical mechanism, extend an existing world or add a new minimal procedural
//! world following the guidelines in `docs/TESTING.md`.

use aether_engine::{
    Biome, Climate25dConfig, Grid, KoppenClass, LakeKind, NoopObserver, PlanetParams, SimConfig,
    WorldElevation, WorldSimOptions, WorldSimulation, compute_edit_products, lat_deg_for_row,
    lon_deg_for_col, resolve_climate_with_lakes, simulate_climate, simulate_climate_with_config,
    simulate_world,
};

fn build_aqua_planet(w: usize, h: usize) -> WorldElevation {
    let grid = Grid::new(w, h, -3_500.0_f32).expect("valid aqua-planet dimensions");
    WorldElevation::new(grid).expect("finite aqua-planet grid")
}

/// Flat `200 m` rectangular continent (`-45°..+45°` lon) spanning `lat_range_deg` in deep ocean.
fn build_slab_continent(
    w: usize,
    h: usize,
    lat_range_deg: std::ops::RangeInclusive<f64>,
) -> WorldElevation {
    let grid = Grid::from_fn(w, h, |x, y| {
        let lat = lat_deg_for_row(y, h);
        let lon = lon_deg_for_col(x, w);
        if lat_range_deg.contains(&lat) && (-45.0..=45.0).contains(&lon) {
            200.0_f32
        } else {
            -3_500.0_f32
        }
    })
    .expect("valid slab continent dimensions");
    WorldElevation::new(grid).expect("finite slab continent grid")
}

/// Flat mid-latitude slab continent (`10°N..62°N`).
fn build_flat_slab_continent(w: usize, h: usize) -> WorldElevation {
    build_slab_continent(w, h, 10.0..=62.0)
}

/// Flat equatorial slab continent (`30°S..30°N`).
fn build_equatorial_slab_continent(w: usize, h: usize) -> WorldElevation {
    build_slab_continent(w, h, -30.0..=30.0)
}

/// Flat `200 m` continent (`15°N..60°N`, `-50°..+50°` lon) bisected by a `3200 m` N–S Gaussian ridge.
fn build_single_ridge_continent(w: usize, h: usize) -> WorldElevation {
    let grid = Grid::from_fn(w, h, |x, y| {
        let lat = lat_deg_for_row(y, h);
        let lon = lon_deg_for_col(x, w);
        if (15.0..=60.0).contains(&lat) && (-50.0..=50.0).contains(&lon) {
            let ridge = 3_000.0 * (-(lon / 2.2).powi(2)).exp();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "bounded synthetic elevation fits in f32"
            )]
            let elev = (200.0 + ridge) as f32;
            elev
        } else {
            -3_500.0_f32
        }
    })
    .expect("valid ridge continent dimensions");
    WorldElevation::new(grid).expect("finite ridge continent grid")
}

/// Elevated continent (`18°N..62°N`, `-45°..+45°` lon) with a large rimmed closed basin at `(42°N, 0°)`.
fn build_closed_basin_continent(w: usize, h: usize) -> WorldElevation {
    let grid = Grid::from_fn(w, h, |x, y| {
        let lat = lat_deg_for_row(y, h);
        let lon = lon_deg_for_col(x, w);
        if !(18.0..=62.0).contains(&lat) || !(-45.0..=45.0).contains(&lon) {
            return -3_500.0_f32;
        }
        let d_lat = lat - 42.0;
        let d_lon = lon * 42.0_f64.to_radians().cos();
        let r = d_lat.hypot(d_lon);
        // Smooth circular mountain ring at radius ~12° enclosing a wide temperate bowl down to ~100 m.
        let rim = 1_100.0 * (-((r - 12.0) / 3.5).powi(2)).exp();
        let bowl = -450.0 * (-(r / 7.5).powi(2)).exp();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "bounded synthetic elevation fits in f32"
        )]
        let elev = (550.0 + rim + bowl) as f32;
        elev
    })
    .expect("valid closed-basin dimensions");
    WorldElevation::new(grid).expect("finite closed-basin grid")
}

fn zonal_band_mean(grid: &Grid<f32>, abs_lat_min: f64, abs_lat_max: f64) -> f64 {
    let mut sum = 0.0_f64;
    let mut area_sum = 0.0_f64;
    for y in 0..grid.height() {
        let abs_lat = grid.lat_deg(y).abs();
        if (abs_lat_min..=abs_lat_max).contains(&abs_lat) {
            let area = grid.cell_area_m2(y);
            for x in 0..grid.width() {
                sum += f64::from(*grid.get(x, y)) * area;
                area_sum += area;
            }
        }
    }
    sum / area_sum
}

fn land_ocean_area_means(field: &Grid<f32>, ocean_mask: &Grid<u8>) -> (f64, f64) {
    let (mut l_sum, mut l_area, mut o_sum, mut o_area) = (0.0, 0.0, 0.0, 0.0);
    for y in 0..field.height() {
        let area = field.cell_area_m2(y);
        for x in 0..field.width() {
            let v = f64::from(*field.get(x, y));
            if *ocean_mask.get(x, y) == 0 {
                l_sum += v * area;
                l_area += area;
            } else {
                o_sum += v * area;
                o_area += area;
            }
        }
    }
    (l_sum / l_area.max(1.0), o_sum / o_area.max(1.0))
}

#[test]
fn aqua_planet_obeys_hemispheric_symmetry_and_zonal_precip_belts() {
    let world = build_aqua_planet(128, 64);
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    assert!(sim.is_valid());

    let annual_sst = sim.ocean.annual_mean_sst_c();
    let annual_t = sim.temperature.annual_mean_surface_temp_c();
    let annual_p = sim.moisture.annual_precip_synoptic_mm();

    // Annual fields on a symmetric aqua-planet must obey exact N/S hemispheric symmetry.
    let h = annual_p.height();
    let mut max_t_asym = 0.0_f32;
    let mut max_p_asym = 0.0_f32;
    for y in 0..h / 2 {
        let y_s = h - 1 - y;
        for x in 0..annual_p.width() {
            max_t_asym = max_t_asym.max((*annual_t.get(x, y) - *annual_t.get(x, y_s)).abs());
            max_p_asym = max_p_asym.max((*annual_p.get(x, y) - *annual_p.get(x, y_s)).abs());
        }
    }
    assert!(
        max_t_asym < 0.05,
        "aqua-planet annual temperature broke N/S symmetry: max_diff={max_t_asym:.3} C"
    );
    assert!(
        max_p_asym < 2.0,
        "aqua-planet annual precip broke N/S symmetry: max_diff={max_p_asym:.2} mm/yr"
    );
    assert!(
        annual_sst.area_weighted_mean() > 14.0,
        "unexpectedly cold aqua-planet SST"
    );

    // Zonal precipitation structure: wet ITCZ > dry subtropics, and mid-latitude storm track > dry subtropics.
    let p_itcz = zonal_band_mean(&annual_p, 0.0, 12.0);
    let p_subtrop = zonal_band_mean(&annual_p, 20.0, 32.0);
    let p_midlat = zonal_band_mean(&annual_p, 42.0, 58.0);
    assert!(
        p_itcz > p_subtrop * 1.5,
        "expected wet ITCZ over dry subtropics: itcz={p_itcz:.0}, subtrop={p_subtrop:.0}"
    );
    assert!(
        p_midlat > p_subtrop * 1.15,
        "expected mid-latitude storm-track recovery above subtropics: midlat={p_midlat:.0}, subtrop={p_subtrop:.0}"
    );
    // Open-ocean mid-latitude storm-track band must stay physically bounded (not spike > 1500 mm/yr).
    let mut midlat_peak_mm = 0.0_f32;
    for y in 0..h {
        if (40.0..=65.0).contains(&annual_p.lat_deg(y).abs()) {
            midlat_peak_mm = midlat_peak_mm.max(*annual_p.get(0, y));
        }
    }
    assert!(
        midlat_peak_mm < 1_450.0,
        "aqua-planet mid-latitude open-ocean precip peak too high: {midlat_peak_mm:.0} mm/yr"
    );

    let global_p = annual_p.area_weighted_mean();
    assert!(
        (700.0..=1_450.0).contains(&global_p),
        "aqua-planet global mean precip out of physical range: {global_p:.1} mm/yr"
    );
}

#[test]
fn flat_slab_continent_exhibits_coastal_interior_and_monsoon_regimes() {
    let world = build_flat_slab_continent(180, 90);
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    assert!(sim.is_valid());

    // 1. Maritime west coast warmer in winter (Jan) than leeward east coast at 48°N.
    let t_west_jan = sim.temperature.sample_point_c(0, 48.0, -40.0, 200.0);
    let t_east_jan = sim.temperature.sample_point_c(0, 48.0, 40.0, 200.0);
    assert!(
        t_west_jan > t_east_jan + 5.0,
        "expected warmer maritime west coast in Jan: west={t_west_jan:.1} C, east={t_east_jan:.1} C"
    );

    // 2. Subtropical west coast (24°N) drier than mid-latitude westerly west coast (48°N).
    let ann_p = sim.moisture.annual_precip_synoptic_mm();
    let p_subtrop_west = f64::from(ann_p.sample_bilinear(24.0, -40.0));
    let p_midlat_west = f64::from(ann_p.sample_bilinear(48.0, -40.0));
    let p_midlat_interior = f64::from(ann_p.sample_bilinear(48.0, 0.0));
    assert!(
        p_midlat_west > p_subtrop_west * 1.4,
        "expected wetter mid-lat west coast than subtropical west coast: midlat={p_midlat_west:.0}, subtrop={p_subtrop_west:.0}"
    );

    // 3. Storm-track moisture reaches the continental interior without dumping everything on the coast.
    assert!(
        p_midlat_interior > 250.0 && p_midlat_west > p_midlat_interior,
        "expected plausible coastal-to-interior decay at 48°N: west={p_midlat_west:.0}, interior={p_midlat_interior:.0}"
    );

    // 4. Subtropical south coast exhibits summer monsoon wind reversal and rainfall seasonality.
    let u_mon_jan = f64::from(sim.atmosphere.wind_u_monthly_mps[0].sample_bilinear(12.0, 0.0));
    let v_mon_jan = f64::from(sim.atmosphere.wind_v_monthly_mps[0].sample_bilinear(12.0, 0.0));
    let u_mon_jul = f64::from(sim.atmosphere.wind_u_monthly_mps[6].sample_bilinear(12.0, 0.0));
    let v_mon_jul = f64::from(sim.atmosphere.wind_v_monthly_mps[6].sample_bilinear(12.0, 0.0));
    let rev_deg = ((u_mon_jan * u_mon_jul + v_mon_jan * v_mon_jul)
        / (u_mon_jan.hypot(v_mon_jan) * u_mon_jul.hypot(v_mon_jul)).max(1.0e-6))
    .clamp(-1.0, 1.0)
    .acos()
    .to_degrees();
    assert!(
        v_mon_jan < -1.0 && v_mon_jul > 1.0 && rev_deg >= 100.0,
        "expected seasonal monsoon wind reversal on south coast: jan=({u_mon_jan:.2},{v_mon_jan:.2}), jul=({u_mon_jul:.2},{v_mon_jul:.2}), angle={rev_deg:.1}°"
    );
    let p_monsoon_jan =
        f64::from(sim.moisture.precip_synoptic_monthly_mm[0].sample_bilinear(16.0, 0.0));
    let p_monsoon_jul =
        f64::from(sim.moisture.precip_synoptic_monthly_mm[6].sample_bilinear(16.0, 0.0));
    assert!(
        p_monsoon_jul > p_monsoon_jan * 1.5 && p_monsoon_jul > 80.0,
        "expected summer monsoon on subtropical south coast: jan={p_monsoon_jan:.1}, jul={p_monsoon_jul:.1}"
    );

    // 5. Land-vs-ocean precipitation ratio stays physically plausible (no dry-continent / wet-ocean collapse).
    let (land_p, ocean_p) = land_ocean_area_means(&ann_p, &sim.ocean_mask);
    let ratio = land_p / ocean_p;
    assert!(
        (0.40..=1.35).contains(&ratio),
        "unphysical land/ocean precip ratio on slab continent: land={land_p:.0}, ocean={ocean_p:.0} (ratio={ratio:.2})"
    );

    // 6. Winter continental interior transitions smoothly across ~30°N with no spurious
    //    latitude-pinned convergence ridge at 34°N or sharp step cliff into the subtropics.
    let p_jan = &sim.moisture.precip_synoptic_monthly_mm[0];
    let p_jan_44 = f64::from(p_jan.sample_bilinear(44.0, 0.0));
    let p_jan_34 = f64::from(p_jan.sample_bilinear(34.0, 0.0));
    let p_jan_28 = f64::from(p_jan.sample_bilinear(28.0, 0.0));
    assert!(
        p_jan_34 <= p_jan_44 * 1.05,
        "spurious winter convergence ridge near 34°N on flat slab: p34={p_jan_34:.2}, p44={p_jan_44:.2}"
    );
    assert!(
        p_jan_34 < p_jan_28 * 8.0,
        "overly sharp winter precip cliff across 30°N on flat slab: p34={p_jan_34:.2}, p28={p_jan_28:.2}"
    );
}

#[test]
fn single_ridge_continent_produces_crisp_westerly_rain_shadow() {
    let world = build_single_ridge_continent(256, 128);
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    let eff = world.effective_grid(0.0);
    let ann_edit = sim.moisture.downscale_annual_precip_mm(&eff).unwrap();
    assert!(
        ann_edit
            .as_slice()
            .iter()
            .all(|&p| p.is_finite() && p >= 0.0)
    );

    // At 45°N under westerlies, the western windward flank must be substantially wetter than the eastern lee.
    let windward = f64::from(ann_edit.sample_bilinear(45.0, -4.0));
    let leeward = f64::from(ann_edit.sample_bilinear(45.0, 6.0));
    assert!(
        windward > leeward * 1.4,
        "expected crisp rain shadow across single N-S ridge at 45°N: windward={windward:.0}, leeward={leeward:.0}"
    );
}

/// Downscaling only moves rain within a mountain region: windward gains are paid for in the lee, at
/// any sim resolution, and the rain shadow survives.
#[test]
fn single_ridge_redistributes_rain_without_adding_any() {
    let world = build_single_ridge_continent(256, 128);
    let eff = world.effective_grid(0.0);
    for (sim_w, sim_h) in [(90, 45), (180, 90)] {
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(sim_w, sim_h),
            &mut NoopObserver,
        )
        .unwrap();
        let synoptic = sim.moisture.annual_precip_synoptic_mm();
        let edit = sim.moisture.downscale_annual_precip_mm(&eff).unwrap();

        // Mean land rain (mm/yr) between two longitudes in the westerlies, before and after
        // downscaling.
        let mean_between = |west: f64, east: f64| {
            let (mut before, mut after, mut area) = (0.0, 0.0, 0.0);
            for y in 0..eff.height() {
                for x in 0..eff.width() {
                    let (lat, lon) = (eff.lat_deg(y), eff.lon_deg(x));
                    if *eff.get(x, y) < 0.0 || !(38.0..=55.0).contains(&lat) {
                        continue;
                    }
                    if (west..=east).contains(&lon) {
                        let a = eff.cell_area_m2(y);
                        before += a * f64::from(synoptic.sample_bilinear(lat, lon));
                        after += a * f64::from(*edit.get(x, y));
                        area += a;
                    }
                }
            }
            (before / area, after / area)
        };
        let (before, after) = mean_between(-12.0, 12.0);
        assert!(
            (0.9..=1.01).contains(&(after / before)),
            "{sim_w}x{sim_h}: ridge region rain changed from {before:.0} to {after:.0} mm/yr"
        );
        let (_, windward) = mean_between(-4.5, -1.0);
        let (_, lee) = mean_between(1.0, 4.5);
        assert!(
            windward > 2.0 * lee,
            "{sim_w}x{sim_h}: rain shadow lost, windward={windward:.0}, lee={lee:.0}"
        );
    }
}

#[test]
fn simulation_is_resolution_consistent_between_coarse_and_default_sim_grids() {
    let world = build_flat_slab_continent(180, 90);
    let coarse = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    let default = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(180, 90),
        &mut NoopObserver,
    )
    .unwrap();

    let t_coarse = coarse
        .temperature
        .annual_mean_surface_temp_c()
        .area_weighted_mean();
    let t_default = default
        .temperature
        .annual_mean_surface_temp_c()
        .area_weighted_mean();
    assert!(
        (t_coarse - t_default).abs() < 1.5,
        "mean temperature drifted across sim resolutions: 90x45={t_coarse:.2} C, 180x90={t_default:.2} C"
    );

    let p_coarse_grid = coarse.moisture.annual_precip_synoptic_mm();
    let p_default_grid = default.moisture.annual_precip_synoptic_mm();
    let p_coarse = p_coarse_grid.area_weighted_mean();
    let p_default = p_default_grid.area_weighted_mean();
    let global_rel_diff = (p_coarse - p_default).abs() / p_default;
    assert!(
        global_rel_diff < 0.12,
        "global precip drifted across sim resolutions: 90x45={p_coarse:.1}, 180x90={p_default:.1}"
    );

    let (land_coarse, _) = land_ocean_area_means(&p_coarse_grid, &coarse.ocean_mask);
    let (land_default, _) = land_ocean_area_means(&p_default_grid, &default.ocean_mask);
    let land_rel_diff = (land_coarse - land_default).abs() / land_default;
    assert!(
        land_rel_diff < 0.18,
        "land precip drifted across sim resolutions: 90x45={land_coarse:.1}, 180x90={land_default:.1}"
    );
}

#[test]
fn closed_inland_basin_conserves_runoff_and_shifts_endorheic_vs_exorheic() {
    let world = build_closed_basin_continent(256, 128);
    let eff = world.effective_grid(0.0);
    let sim_cfg = SimConfig::new(90, 45);

    let arid_params = PlanetParams {
        moisture_factor: 0.7,
        ..PlanetParams::default()
    };
    let wet_params = PlanetParams {
        moisture_factor: 1.5,
        ..PlanetParams::default()
    };

    let arid_sim = simulate_climate(&world, &arid_params, &sim_cfg, &mut NoopObserver).unwrap();
    let wet_sim = simulate_climate(&world, &wet_params, &sim_cfg, &mut NoopObserver).unwrap();

    let arid_products = compute_edit_products(&arid_sim, &eff, &arid_params).unwrap();
    let wet_products = compute_edit_products(&wet_sim, &eff, &wet_params).unwrap();

    for (label, hydro) in [
        ("arid", &arid_products.hydrology),
        ("wet", &wet_products.hydrology),
    ] {
        let s = &hydro.stats;
        let balance_err = (s.total_runoff_m3ps - (s.ocean_outflow_m3ps + s.lake_evap_m3ps)).abs()
            / s.total_runoff_m3ps.max(1.0);
        assert!(
            balance_err < 0.02,
            "{label} closed-basin hydrology broke water conservation: err={balance_err:.4}"
        );
    }

    // Center of the closed basin at (42°N, 0°) must develop an emergent endorheic lake under semi-arid forcing.
    let (cx, cy) = eff.nearest_cell(42.0, 0.0);
    assert_eq!(
        *arid_products.hydrology.lake_mask.get(cx, cy),
        LakeKind::Endorheic.id(),
        "expected emergent endorheic lake in closed basin under semi-arid forcing"
    );
    assert!(
        arid_products.hydrology.stats.lake_evap_m3ps > 0.0,
        "expected positive evaporative loss from closed-basin lake"
    );
    assert!(
        wet_products.hydrology.stats.total_runoff_m3ps
            > arid_products.hydrology.stats.total_runoff_m3ps * 1.8,
        "expected wet forcing to drive substantially higher runoff than semi-arid forcing"
    );
}

/// Wet version of the closed basin, whose floor holds a lake hundreds of kilometres across.
fn simulate_inland_sea(lake_feedback: bool, sim_config: SimConfig) -> (Grid<f32>, WorldSimulation) {
    let world = build_closed_basin_continent(256, 128);
    let eff = world.effective_grid(0.0);
    let params = PlanetParams {
        moisture_factor: 1.5,
        ..PlanetParams::default()
    };
    let options = WorldSimOptions {
        lake_feedback,
        ..WorldSimOptions::new(sim_config)
    };
    let sim = simulate_world(&world, &eff, &params, &options, &mut NoopObserver)
        .expect("inland sea world simulates");
    (eff, sim)
}

#[test]
fn lake_feedback_leaves_a_world_without_lakes_untouched() {
    let world = build_flat_slab_continent(180, 90);
    let eff = world.effective_grid(0.0);
    let params = PlanetParams::default();
    let run = |lake_feedback| {
        let options = WorldSimOptions {
            lake_feedback,
            ..WorldSimOptions::new(SimConfig::new(60, 30))
        };
        simulate_world(&world, &eff, &params, &options, &mut NoopObserver).unwrap()
    };
    let (coupled, uncoupled) = (run(true), run(false));
    assert!(coupled.lake_filled_elev_m.is_none());
    assert_eq!(coupled.climate, uncoupled.climate);
    assert_eq!(coupled.edit_products, uncoupled.edit_products);
}

#[test]
fn inland_sea_moderates_its_shores_and_moistens_the_land_around_it() {
    let sim_config = SimConfig::new(90, 45);
    let (eff, dry) = simulate_inland_sea(false, sim_config);
    let (_, lake) = simulate_inland_sea(true, sim_config);
    assert!(lake.climate.is_valid());
    assert!(
        lake.edit_products
            .hydrology
            .is_valid_for(eff.width(), eff.height())
    );

    let temp_c = |sim: &WorldSimulation, month: usize| {
        let sealevel = &sim.climate.temperature.sealevel_temp_monthly_c[month];
        f64::from(sealevel.sample_bilinear(42.0, 0.0))
    };
    let (jan_dry, jul_dry) = (temp_c(&dry, 0), temp_c(&dry, 6));
    let (jan_lake, jul_lake) = (temp_c(&lake, 0), temp_c(&lake, 6));
    assert!(
        jan_lake > jan_dry + 1.0 && jul_lake < jul_dry - 1.0,
        "lake should warm winter and cool summer: Jan {jan_dry:.1} -> {jan_lake:.1} C, Jul {jul_dry:.1} -> {jul_lake:.1} C"
    );

    // The evaporated water must come back as rain around the lake...
    let basin_precip_mm = |sim: &WorldSimulation| {
        let precip = sim.climate.moisture.annual_precip_synoptic_mm();
        let (mut sum, mut count) = (0.0, 0.0);
        for lat in [36.0, 42.0, 48.0] {
            for lon in [-10.0, 0.0, 10.0, 20.0] {
                sum += f64::from(precip.sample_bilinear(lat, lon));
                count += 1.0;
            }
        }
        sum / count
    };
    assert!(basin_precip_mm(&lake) > basin_precip_mm(&dry) * 1.02);

    // ...without disturbing the far side of the planet.
    let far = |sim: &WorldSimulation| {
        let precip = sim.climate.moisture.annual_precip_synoptic_mm();
        f64::from(precip.sample_bilinear(-30.0, 180.0))
    };
    assert!((far(&lake) / far(&dry) - 1.0).abs() < 1.0e-3);
}

#[test]
fn lake_feedback_is_consistent_across_sim_resolutions() {
    // How much the lake warms winter air must not depend on how many sim cells it spans.
    let winter_warming_c = |sim_config| {
        let area_mean = |sim: &WorldSimulation| {
            let jan = &sim.climate.temperature.sealevel_temp_monthly_c[0];
            let (mut sum, mut count) = (0.0, 0.0);
            for dy in -6..=6 {
                for dx in -8..=8 {
                    sum += f64::from(jan.sample_bilinear(42.0 + f64::from(dy), f64::from(dx)));
                    count += 1.0;
                }
            }
            sum / count
        };
        area_mean(&simulate_inland_sea(true, sim_config).1)
            - area_mean(&simulate_inland_sea(false, sim_config).1)
    };
    let coarse = winter_warming_c(SimConfig::new(90, 45));
    let default = winter_warming_c(SimConfig::new(180, 90));
    assert!(default > 0.5, "expected winter warming, got {default:.2} C");
    assert!(
        (coarse / default - 1.0).abs() < 0.25,
        "lake warming drifted across sim resolutions: 90x45={coarse:.2} C, 180x90={default:.2} C"
    );
}

#[test]
fn a_second_lake_feedback_pass_changes_little() {
    // `simulate_world` feeds lakes back once; that is only sound if iterating further converges.
    let world = build_closed_basin_continent(256, 128);
    let eff = world.effective_grid(0.0);
    let params = PlanetParams {
        moisture_factor: 1.5,
        ..PlanetParams::default()
    };
    let sim_config = SimConfig::new(90, 45);
    let lake_free = simulate_climate(&world, &params, &sim_config, &mut NoopObserver).unwrap();

    let mut evap_m3ps = Vec::new();
    let mut products = compute_edit_products(&lake_free, &eff, &params).unwrap();
    for _ in 0..2 {
        evap_m3ps.push(products.hydrology.stats.lake_evap_m3ps);
        let lakes = products
            .hydrology
            .sim_lakes(&eff, (sim_config.sim_width, sim_config.sim_height))
            .unwrap()
            .expect("closed basin holds a lake");
        let coupled = resolve_climate_with_lakes(
            lake_free.clone(),
            &lakes,
            &world,
            &Climate25dConfig::default(),
            &mut NoopObserver,
        )
        .unwrap();
        products = compute_edit_products(&coupled, &eff, &params).unwrap();
    }
    evap_m3ps.push(products.hydrology.stats.lake_evap_m3ps);
    let first = evap_m3ps[1] - evap_m3ps[0];
    let second = evap_m3ps[2] - evap_m3ps[1];
    assert!(
        first > 0.0 && second.abs() < 0.4 * first,
        "lake feedback should converge: evaporation {evap_m3ps:.0?} m3/s"
    );
}

#[test]
fn equatorial_highland_has_no_hemisphere_seam_or_spurious_mediterranean_biome() {
    // Asymmetric continent extending further north (-18°..+45° lat) with a uniform 2400 m
    // highland plateau across the equator (-6°..+6° lat, -25°..+25° lon). The northern landmass
    // shifts the ITCZ unevenly between solstices; a latitude-gated summer rule would flip Cw <-> Cs
    // across y = h/2 - 1 vs y = h/2 and paint a straight Mediterranean band south of the equator.
    let (w, h) = (128, 64);
    let grid = Grid::from_fn(w, h, |x, y| {
        let lat = lat_deg_for_row(y, h);
        let lon = lon_deg_for_col(x, w);
        if !(-18.0..=45.0).contains(&lat) || !(-45.0..=45.0).contains(&lon) {
            return -3_500.0_f32;
        }
        if (-6.0..=6.0).contains(&lat) && (-25.0..=25.0).contains(&lon) {
            2_400.0_f32
        } else {
            250.0_f32
        }
    })
    .expect("valid equatorial highland dimensions");
    let world = WorldElevation::new(grid).expect("finite equatorial highland grid");
    let params = PlanetParams::default();
    let sim =
        simulate_climate(&world, &params, &SimConfig::new(90, 45), &mut NoopObserver).unwrap();
    let eff = world.effective_grid(params.sea_level_offset_m);
    let cls = compute_edit_products(&sim, &eff, &params)
        .unwrap()
        .classification;

    let y_n = h / 2 - 1;
    let y_s = h / 2;
    let mut plateau_cols = 0_usize;
    let mut temperate_cols = 0_usize;
    for x in 0..w {
        let lon = eff.lon_deg(x);
        if !(-22.0..=22.0).contains(&lon) {
            continue;
        }
        plateau_cols += 1;
        let kn = KoppenClass::from_id(*cls.koppen.get(x, y_n)).unwrap();
        let ks = KoppenClass::from_id(*cls.koppen.get(x, y_s)).unwrap();
        let bn = Biome::from_id(*cls.biome.get(x, y_n)).unwrap();
        let bs = Biome::from_id(*cls.biome.get(x, y_s)).unwrap();
        if matches!(
            kn,
            KoppenClass::Csa
                | KoppenClass::Csb
                | KoppenClass::Csc
                | KoppenClass::Cwa
                | KoppenClass::Cwb
                | KoppenClass::Cwc
                | KoppenClass::Cfa
                | KoppenClass::Cfb
                | KoppenClass::Cfc
        ) {
            temperate_cols += 1;
        }
        assert_ne!(
            bn,
            Biome::Mediterranean,
            "spurious equatorial Mediterranean north of equator at lon={lon:.1} (K={kn:?})"
        );
        assert_ne!(
            bs,
            Biome::Mediterranean,
            "spurious equatorial Mediterranean south of equator at lon={lon:.1} (K={ks:?})"
        );
        assert_eq!(
            bn, bs,
            "unexpected biome split across lat=0° on uniform equatorial highland at lon={lon:.1}"
        );
    }
    assert!(plateau_cols > 10);
    assert!(
        temperate_cols > 5,
        "expected temperate (Group C) highland cells on the 2400 m equatorial plateau, got {temperate_cols}/{plateau_cols}"
    );
}

fn equatorial_band_wind_mps(
    u_months: &[Grid<f32>; 12],
    v_months: &[Grid<f32>; 12],
    ocean_mask: &Grid<u8>,
    want_ocean: bool,
) -> f64 {
    let (mut sum, mut w_sum) = (0.0_f64, 0.0_f64);
    for m in [0_usize, 6] {
        for y in 0..u_months[m].height() {
            if u_months[m].lat_deg(y).abs() > 5.0 {
                continue;
            }
            let area = u_months[m].cell_area_m2(y);
            for x in 0..u_months[m].width() {
                if (*ocean_mask.get(x, y) != 0) == want_ocean {
                    let s =
                        f64::from(*u_months[m].get(x, y)).hypot(f64::from(*v_months[m].get(x, y)));
                    sum += s * area;
                    w_sum += area;
                }
            }
        }
    }
    sum / w_sum
}

/// Jan/Jul mean `|lat| <= 5°` wind speeds (`m/s`) of one simulated world.
struct EquatorialWinds {
    sfc_land: f64,
    trop_land: f64,
    sfc_ocean: f64,
}

fn simulate_equatorial_winds(
    world: &WorldElevation,
    params: &PlanetParams,
    sim_cfg: &SimConfig,
) -> EquatorialWinds {
    let sim =
        simulate_climate(world, params, sim_cfg, &mut NoopObserver).expect("valid sim inputs");
    assert!(sim.is_valid(), "invalid climate for {params:?}");
    let surface = |want_ocean| {
        equatorial_band_wind_mps(
            &sim.atmosphere.wind_u_monthly_mps,
            &sim.atmosphere.wind_v_monthly_mps,
            &sim.ocean_mask,
            want_ocean,
        )
    };
    EquatorialWinds {
        sfc_land: surface(false),
        trop_land: equatorial_band_wind_mps(
            &sim.moisture.transport_wind_u_monthly_mps,
            &sim.moisture.transport_wind_v_monthly_mps,
            &sim.ocean_mask,
            false,
        ),
        sfc_ocean: surface(true),
    }
}

#[test]
fn flat_equatorial_continent_surface_wind_is_calm_and_no_faster_than_transport_wind() {
    let world = build_equatorial_slab_continent(360, 180);

    // Holds across both default (180x90) and quality (360x180) simulation grids.
    let mut sfc_land_by_res = Vec::new();
    for (w, h) in [(180, 90), (360, 180)] {
        let EquatorialWinds {
            sfc_land,
            trop_land,
            sfc_ocean,
        } = simulate_equatorial_winds(&world, &PlanetParams::default(), &SimConfig::new(w, h));
        assert!(
            sfc_land <= trop_land + 0.05,
            "{w}x{h}: surface equatorial land wind ({sfc_land:.2} m/s) exceeds transport wind ({trop_land:.2} m/s)"
        );
        assert!(
            sfc_land < sfc_ocean,
            "{w}x{h}: surface equatorial land wind ({sfc_land:.2} m/s) exceeds ocean ({sfc_ocean:.2} m/s)"
        );
        assert!(
            sfc_land < 5.0,
            "{w}x{h}: surface equatorial land wind ({sfc_land:.2} m/s) is unphysically strong"
        );
        sfc_land_by_res.push(sfc_land);
    }
    assert!(
        (sfc_land_by_res[0] - sfc_land_by_res[1]).abs() < 0.35,
        "equatorial land wind drifted across resolutions: 180x90={:.2}, 360x180={:.2}",
        sfc_land_by_res[0],
        sfc_land_by_res[1]
    );

    // Holds across axial-tilt and global-temperature extremes without blow-up or inversion.
    let small_world = build_equatorial_slab_continent(180, 90);
    for params in [
        PlanetParams {
            axial_tilt_deg: 10.0,
            ..PlanetParams::default()
        },
        PlanetParams {
            axial_tilt_deg: 35.0,
            ..PlanetParams::default()
        },
        PlanetParams {
            global_temp_offset_c: -8.0,
            ..PlanetParams::default()
        },
        PlanetParams {
            global_temp_offset_c: 8.0,
            ..PlanetParams::default()
        },
    ] {
        let EquatorialWinds {
            sfc_land,
            trop_land,
            ..
        } = simulate_equatorial_winds(&small_world, &params, &SimConfig::new(90, 45));
        assert!(
            sfc_land <= trop_land + 0.25 && sfc_land < 6.5,
            "extreme params {params:?}: sfc_land={sfc_land:.2} m/s, trop_land={trop_land:.2} m/s"
        );
    }
}

#[test]
fn tropical_convective_drag_spares_midlatitude_summers_and_high_plateaus() {
    // NH continent (5°S..70°N) plus a 4000 m subtropical/equatorial plateau (5°S..32°N, -15°..+15°).
    let (w, h) = (180, 90);
    let grid = Grid::from_fn(w, h, |x, y| {
        let lat = lat_deg_for_row(y, h);
        let lon = lon_deg_for_col(x, w);
        if (-5.0..=70.0).contains(&lat) && (-50.0..=50.0).contains(&lon) {
            if (-5.0..=32.0).contains(&lat) && (-15.0..=15.0).contains(&lon) {
                4_000.0_f32
            } else {
                200.0_f32
            }
        } else {
            -3_500.0_f32
        }
    })
    .unwrap();
    let world = WorldElevation::new(grid).unwrap();
    let sim_cfg = SimConfig::new(90, 45);
    let default_cfg = Climate25dConfig::default();
    let mut no_conv_cfg = default_cfg;
    no_conv_cfg.atmosphere.convective_drag_inv_s = 0.0;

    let land_band_speed_jul = |sim: &aether_engine::SimClimate,
                               lat_lo: f64,
                               lat_hi: f64,
                               min_elev: f32,
                               max_elev: f32| {
        let u = &sim.atmosphere.wind_u_monthly_mps[6];
        let v = &sim.atmosphere.wind_v_monthly_mps[6];
        let (mut sum, mut count) = (0.0_f64, 0.0_f64);
        for y in 0..u.height() {
            let lat = u.lat_deg(y);
            if !(lat_lo..=lat_hi).contains(&lat) {
                continue;
            }
            for x in 0..u.width() {
                let elev = *sim.sim_elevation_m.get(x, y);
                if *sim.ocean_mask.get(x, y) == 0 && elev >= min_elev && elev <= max_elev {
                    sum += f64::from(*u.get(x, y)).hypot(f64::from(*v.get(x, y)));
                    count += 1.0;
                }
            }
        }
        assert!(count > 0.0, "empty test band [{lat_lo}, {lat_hi}]");
        sum / count
    };

    // Mid-latitude summer winds (35°..65°N) and 4000 m plateaus must be untouched at both 23.44° and 35° tilt.
    for tilt in [23.44_f32, 35.0_f32] {
        let params = PlanetParams {
            axial_tilt_deg: tilt,
            ..PlanetParams::default()
        };
        let with_conv = simulate_climate_with_config(
            &world,
            &params,
            &sim_cfg,
            &default_cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let without_conv = simulate_climate_with_config(
            &world,
            &params,
            &sim_cfg,
            &no_conv_cfg,
            &mut NoopObserver,
        )
        .unwrap();

        for (lat_lo, lat_hi) in [(35.0, 45.0), (45.0, 55.0), (55.0, 65.0)] {
            let s_with = land_band_speed_jul(&with_conv, lat_lo, lat_hi, 0.0, 500.0);
            let s_without = land_band_speed_jul(&without_conv, lat_lo, lat_hi, 0.0, 500.0);
            assert!(
                (s_with - s_without).abs() < 1.0e-5,
                "tilt={tilt}: tropical convective drag leaked into {lat_lo}..{lat_hi}°N July land: {s_with:.3} vs {s_without:.3} m/s"
            );
        }

        let plateau_with = land_band_speed_jul(&with_conv, 0.0, 30.0, 3_500.0, 4_500.0);
        let plateau_without = land_band_speed_jul(&without_conv, 0.0, 30.0, 3_500.0, 4_500.0);
        assert!(
            (plateau_with - plateau_without).abs() < 1.0e-5,
            "tilt={tilt}: tropical lowland convective drag leaked onto 4000 m plateau: {plateau_with:.3} vs {plateau_without:.3} m/s"
        );
    }
}

#[test]
fn polar_cap_continent_retains_lasting_cold_high_without_deep_summer_cyclone() {
    // Antarctic-like polar continent south of 70°S.
    let (w, h) = (180, 90);
    let grid = Grid::from_fn(w, h, |_x, y| {
        if lat_deg_for_row(y, h) <= -70.0 {
            200.0_f32
        } else {
            -3_500.0_f32
        }
    })
    .unwrap();
    let world = WorldElevation::new(grid).unwrap();
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(90, 45),
        &mut NoopObserver,
    )
    .unwrap();
    assert!(sim.is_valid());

    // The cap is the only land in this world.
    let cap_mean_hpa = |month: usize| {
        land_ocean_area_means(&sim.atmosphere.pressure_monthly_pa[month], &sim.ocean_mask).0 * 0.01
    };

    let p_jan_hpa = cap_mean_hpa(0);
    let p_jul_hpa = cap_mean_hpa(6);
    let p_ann_hpa: f64 = (0..12).map(cap_mean_hpa).sum::<f64>() / 12.0;
    assert!(
        p_ann_hpa > 1_016.0 && p_jul_hpa > 1_025.0 && p_jan_hpa > 1_004.0,
        "polar cap should keep a lasting cold high without a deep summer cyclone: jan={p_jan_hpa:.1} hPa, jul={p_jul_hpa:.1} hPa, ann={p_ann_hpa:.1} hPa"
    );
}

/// Area-weighted `(annual_mean_c, annual_swing_c)` of sea-level temperature over land within
/// `|lat| <= max_abs_lat_deg`.
fn equatorial_land_temp_stats(sim: &aether_engine::SimClimate, max_abs_lat_deg: f64) -> (f64, f64) {
    let months = &sim.temperature.sealevel_temp_monthly_c;
    let g0 = &months[0];
    let (mut mean_sum, mut swing_sum, mut w_sum) = (0.0_f64, 0.0_f64, 0.0_f64);
    for y in 0..g0.height() {
        if g0.lat_deg(y).abs() > max_abs_lat_deg {
            continue;
        }
        let area = g0.cell_area_m2(y);
        for x in 0..g0.width() {
            if *sim.ocean_mask.get(x, y) != 0 {
                continue;
            }
            let (mut t_min, mut t_max, mut t_sum) = (f32::INFINITY, f32::NEG_INFINITY, 0.0_f64);
            for m in months {
                let t = *m.get(x, y);
                t_min = t_min.min(t);
                t_max = t_max.max(t);
                t_sum += f64::from(t);
            }
            mean_sum += (t_sum / 12.0) * area;
            swing_sum += f64::from(t_max - t_min) * area;
            w_sum += area;
        }
    }
    assert!(
        w_sum > 0.0,
        "no equatorial land cells within ±{max_abs_lat_deg}°"
    );
    (mean_sum / w_sum, swing_sum / w_sum)
}

#[test]
fn equatorial_land_temp_swing_shrinks_across_tilts_and_resolutions() {
    let world = build_equatorial_slab_continent(360, 180);
    let default_cfg = Climate25dConfig::default();
    let mut dry_cfg = default_cfg;
    dry_cfg.temperature.surface_heat_sensitivity_w_m2_k = 0.0;

    // Evaporative cooling lowers equatorial mean temperature and shrinks the seasonal swing
    // across axial tilts 10°, 23.44°, and 35°.
    let small_world = build_equatorial_slab_continent(180, 90);
    for tilt in [10.0_f32, 23.44_f32, 35.0_f32] {
        let params = PlanetParams {
            axial_tilt_deg: tilt,
            ..PlanetParams::default()
        };
        let sim_cfg = SimConfig::new(90, 45);
        let wet = simulate_climate_with_config(
            &small_world,
            &params,
            &sim_cfg,
            &default_cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let dry = simulate_climate_with_config(
            &small_world,
            &params,
            &sim_cfg,
            &dry_cfg,
            &mut NoopObserver,
        )
        .unwrap();
        assert!(wet.is_valid() && dry.is_valid());
        let (mean_wet, swing_wet) = equatorial_land_temp_stats(&wet, 4.0);
        let (mean_dry, swing_dry) = equatorial_land_temp_stats(&dry, 4.0);
        assert!(
            mean_wet + 3.0 < mean_dry,
            "tilt={tilt}: evaporative cooling should substantially cool wet equatorial land (wet={mean_wet:.2}C, dry={mean_dry:.2}C)"
        );
        if tilt <= 12.0 {
            assert!(
                swing_wet < 3.0,
                "tilt={tilt}: low-obliquity equatorial land should remain nearly isothermal (swing={swing_wet:.2}C)"
            );
        } else {
            assert!(
                swing_wet + 2.0 < swing_dry,
                "tilt={tilt}: evaporative cooling should shrink equatorial yearly swing (wet={swing_wet:.2}C, dry={swing_dry:.2}C)"
            );
        }
    }

    // Resolution consistency between 180x90 (default) and 360x180 (quality).
    let sim_180 = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(180, 90),
        &mut NoopObserver,
    )
    .unwrap();
    let sim_360 = simulate_climate(
        &world,
        &PlanetParams::default(),
        &SimConfig::new(360, 180),
        &mut NoopObserver,
    )
    .unwrap();
    let (mean_180, swing_180) = equatorial_land_temp_stats(&sim_180, 4.0);
    let (mean_360, swing_360) = equatorial_land_temp_stats(&sim_360, 4.0);
    assert!(
        (mean_180 - mean_360).abs() < 0.5 && (swing_180 - swing_360).abs() < 0.5,
        "equatorial temperature drifted across resolutions: 180x90=({mean_180:.2}, {swing_180:.2}), 360x180=({mean_360:.2}, {swing_360:.2})"
    );
    assert!(
        swing_180 < 5.0 && swing_360 < 5.0,
        "equatorial yearly swing should stay well below the old 8.3 C slab swing: 180x90={swing_180:.2}C, 360x180={swing_360:.2}C"
    );
}

#[test]
fn wet_equatorial_land_is_cooler_than_dry_and_monotone_across_global_temp_offsets() {
    let world = build_equatorial_slab_continent(180, 90);
    let sim_cfg = SimConfig::new(90, 45);

    let wet_world = simulate_climate(
        &world,
        &PlanetParams {
            moisture_factor: 1.5,
            ..PlanetParams::default()
        },
        &sim_cfg,
        &mut NoopObserver,
    )
    .unwrap();
    let dry_world = simulate_climate(
        &world,
        &PlanetParams {
            moisture_factor: 0.5,
            ..PlanetParams::default()
        },
        &sim_cfg,
        &mut NoopObserver,
    )
    .unwrap();
    let (t_wet, sw_wet) = equatorial_land_temp_stats(&wet_world, 4.0);
    let (t_dry, sw_dry) = equatorial_land_temp_stats(&dry_world, 4.0);
    assert!(
        t_wet + 2.0 < t_dry && sw_wet < sw_dry,
        "wetter equatorial land should be cooler with smaller seasonal swing than dry land: wet=({t_wet:.2}C, sw={sw_wet:.2}C), dry=({t_dry:.2}C, sw={sw_dry:.2}C)"
    );

    // Extreme global temperature offsets (-8 C, 0 C, +8 C) stay valid and strictly monotonic.
    let mut means = Vec::new();
    for offset_c in [-8.0_f32, 0.0_f32, 8.0_f32] {
        let sim = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: offset_c,
                ..PlanetParams::default()
            },
            &sim_cfg,
            &mut NoopObserver,
        )
        .unwrap();
        assert!(
            sim.is_valid(),
            "invalid climate at global_temp_offset_c={offset_c}"
        );
        let (t_eq, _) = equatorial_land_temp_stats(&sim, 4.0);
        means.push(t_eq);
    }
    assert!(
        means[0] + 4.0 < means[1] && means[1] + 4.0 < means[2],
        "expected monotonic warming across global_temp_offset_c -8/0/+8 C: {means:.2?}"
    );
}

#[test]
fn small_lake_does_not_perturb_evaporative_cooling_on_distant_continent() {
    // Two separate continents in opposite hemispheres: a NH continent with a closed basin that
    // forms a lake, and a distant SH continent spanning temperate/cool-spring latitudes (`-55°..-10°`,
    // `+105°..+165°`) with no lakes. Feeding back the NH lake must leave distant SH land untouched.
    let (w, h) = (256, 128);
    let grid = Grid::from_fn(w, h, |x, y| {
        let lat = lat_deg_for_row(y, h);
        let lon = lon_deg_for_col(x, w);
        if (18.0..=62.0).contains(&lat) && (-45.0..=45.0).contains(&lon) {
            let d_lat = lat - 42.0;
            let d_lon = lon * 42.0_f64.to_radians().cos();
            let r = d_lat.hypot(d_lon);
            let rim = 1_100.0 * (-((r - 12.0) / 3.5).powi(2)).exp();
            let bowl = -450.0 * (-(r / 7.5).powi(2)).exp();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "bounded synthetic elevation fits in f32"
            )]
            let elev = (550.0 + rim + bowl) as f32;
            elev
        } else if (-55.0..=-10.0).contains(&lat) && (105.0..=165.0).contains(&lon) {
            250.0_f32
        } else {
            -3_500.0_f32
        }
    })
    .unwrap();
    let world = WorldElevation::new(grid).unwrap();
    let eff = world.effective_grid(0.0);
    let params = PlanetParams::default();
    let sim_cfg = SimConfig::new(90, 45);

    let lake_free = simulate_climate(&world, &params, &sim_cfg, &mut NoopObserver).unwrap();
    let products = compute_edit_products(&lake_free, &eff, &params).unwrap();
    let lakes = products
        .hydrology
        .sim_lakes(&eff, (sim_cfg.sim_width, sim_cfg.sim_height))
        .unwrap()
        .expect("NH closed basin should hold a lake");
    let coupled = resolve_climate_with_lakes(
        lake_free.clone(),
        &lakes,
        &world,
        &Climate25dConfig::default(),
        &mut NoopObserver,
    )
    .unwrap();

    let mut max_dt_c = 0.0_f32;
    let mut max_dp_mm = 0.0_f32;
    let mut checked = 0_usize;
    for y in 0..sim_cfg.sim_height {
        let lat = lake_free.sim_elevation_m.lat_deg(y);
        if !(-52.0..=-12.0).contains(&lat) {
            continue;
        }
        for x in 0..sim_cfg.sim_width {
            let lon = lake_free.sim_elevation_m.lon_deg(x);
            if !(110.0..=160.0).contains(&lon) || *lake_free.ocean_mask.get(x, y) != 0 {
                continue;
            }
            checked += 1;
            for m in 0..12 {
                let dt = (*coupled.temperature.surface_temp_monthly_c[m].get(x, y)
                    - *lake_free.temperature.surface_temp_monthly_c[m].get(x, y))
                .abs();
                let dp = (*coupled.moisture.precip_synoptic_monthly_mm[m].get(x, y)
                    - *lake_free.moisture.precip_synoptic_monthly_mm[m].get(x, y))
                .abs();
                max_dt_c = max_dt_c.max(dt);
                max_dp_mm = max_dp_mm.max(dp);
            }
        }
    }
    assert!(
        checked > 20,
        "expected distant SH land cells, got {checked}"
    );
    assert!(
        max_dt_c < 0.02 && max_dp_mm < 0.2,
        "distant SH continent shifted when NH lake was added: max_dt={max_dt_c:.4}C, max_dp={max_dp_mm:.4} mm/mo"
    );
}

#[test]
fn polar_continent_has_smooth_precipitation_and_isotropic_winds_across_poles() {
    // Half-hemisphere polar continent (`lat >= 60°N`, `lon in [-150°, 30°]`) touching the North
    // Pole with open ocean on the opposite side, plus a mirrored southern landmass (`lat <= -60°S`,
    // `lon in [30°, 180°]` or `[-180°, -150°]`) so both poles see a strong summer cross-pole
    // land–sea thermal pressure gradient.
    let (edit_w, edit_h) = (256, 128);
    let grid = Grid::from_fn(edit_w, edit_h, |x, y| {
        let lat = lat_deg_for_row(y, edit_h);
        let lon = lon_deg_for_col(x, edit_w);
        let north_land = lat >= 60.0 && (-150.0..=30.0).contains(&lon);
        let south_land = lat <= -60.0 && !(-150.0..=30.0).contains(&lon);
        if north_land || south_land {
            300.0_f32
        } else {
            -3_000.0_f32
        }
    })
    .unwrap();
    let world = WorldElevation::new(grid).unwrap();

    // `180×90` is fine enough that an asymmetric polar gradient taper (`cos(lat) / 0.08`) or
    // one-sided polar derivative would produce both a `> 4×` convergence rain spike on the pole
    // row and a secondary halo bump near `±85.4°`.
    let sim_cfg = SimConfig::new(180, 90);
    let sim = simulate_climate(
        &world,
        &PlanetParams::default(),
        &sim_cfg,
        &mut NoopObserver,
    )
    .unwrap();
    assert!(sim.is_valid());

    let (w, h) = (sim_cfg.sim_width, sim_cfg.sim_height);
    for (label, month, pole_y, neighbor_y, band_rows) in [
        ("North Pole July", 6_usize, 0_usize, 1_usize, 0..6),
        ("South Pole January", 0_usize, h - 1, h - 2, (h - 6)..h),
    ] {
        let p = &sim.moisture.precip_synoptic_monthly_mm[month];
        let u = &sim.moisture.transport_wind_u_monthly_mps[month];
        let v = &sim.moisture.transport_wind_v_monthly_mps[month];

        let row_max = |grid: &Grid<f32>, y: usize| -> f32 {
            (0..w).fold(0.0_f32, |acc, x| acc.max(grid.get(x, y).abs()))
        };

        // Cross-pole wind isotropy: meridional `|v|` must not be crushed relative to `|u|`.
        let max_u = row_max(u, pole_y);
        let max_v = row_max(v, pole_y);
        assert!(
            max_u > 1.0 && max_v > 0.65 * max_u,
            "{label}: expected isotropic cross-pole flow, got max|u|={max_u:.2}, max|v|={max_v:.2}"
        );

        // No convergence rain spike on the pole row itself.
        let p_pole = row_max(p, pole_y);
        let p_next = row_max(p, neighbor_y);
        assert!(
            p_pole <= p_next * 1.25 + 2.0,
            "{label}: spurious polar rain spike on pole row: pole={p_pole:.1} mm, neighbor={p_next:.1} mm"
        );

        // No halo ring kink inside `|lat| ∈ [80°, 88°]` (around the old `85.4°` taper cutoff).
        for y in band_rows {
            if y == 0 || y + 1 == h {
                continue;
            }
            let p_cur = row_max(p, y);
            let p_avg = f32::midpoint(row_max(p, y - 1), row_max(p, y + 1));
            assert!(
                p_cur <= p_avg * 1.20 + 2.0,
                "{label}: polar ring bump at y={y} (lat={:.1}°): cur={p_cur:.1} mm, neighbors_avg={p_avg:.1} mm",
                p.lat_deg(y)
            );
        }
    }
}
