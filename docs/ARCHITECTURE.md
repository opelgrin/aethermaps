# AetherMaps — Architecture & Technical Charter

> **Status:** Reboot foundation (`aethermaps`).
> **Product name:** AetherMaps — an interactive, physically grounded worldbuilding map editor for RPG campaigns, video games, and fiction.

---

## 1. Product Vision & Non-Goals

### Vision
A desktop map editor for power users who want **physically believable worlds** without waiting half an hour for a climate simulator. Users start from a blank ocean, a procedural continent seed, or an imported heightmap, sculpt elevation and mountain chains directly with brushes, and let pure physical simulation derive **ocean currents, seasonal winds, monthly temperatures, precipitation, rivers, lakes, biomes, and Köppen-Geiger climates** in seconds.

### Explicit Non-Goals (Anti-Rabbit-Hole Contract)
To avoid repeating the failure modes of the previous prototype:

**Permanent non-goals:**
- **No 3D primitive-equation GCM.** Multi-year spectral GCMs take minutes to hours, smear narrow mountain ranges at coarse truncation (e.g. T42 ≈ 310 km), and require months of radiative/sea-ice/albedo tuning.
- **No Earth cell-by-cell fitting.** Real Earth is a qualitative & macro-scale sanity check, not an optimization target. Chasing scalar RMS errors or sub-2% Köppen improvements is forbidden.
- **No slow default core loops.** At default resolutions, the core climate loop must stay interactive (roughly a few seconds on a modern laptop, not minutes).

**Deferred past MVP:**
- **No exoplanet physics.** MVP simulates **Earth-like planets** (Earth radius, gravity, rotation rate, atmospheric composition) with 4 bounded worldbuilding knobs.
- **No artistic climate overrides.** Climate, hydrology, and biomes emerge purely from elevation and planetary parameters in MVP.

---

## 2. Workspace & Tech Stack

**Core stack:** Rust compute workspace + **Tauri v2** desktop shell + **React / TypeScript / WebGL2** editor frontend.

```text
aethermaps/
├── AGENTS.md                  # Engineering rules & agent workflow guardrails
├── Cargo.toml                 # Cargo workspace root
├── docs/
│   ├── ARCHITECTURE.md        # This technical charter
│   ├── RELEASING.md           # Release checklist and recovery
│   ├── ROADMAP.md             # Planned features & horizon
│   ├── TESTING.md             # Testing philosophy & verification tiers
│   └── design/                # Specs for planned features
├── crates/
│   ├── engine/                # Pure Rust: terrain, 2.5D climate, hydrology, biomes, project I/O
│   └── cli/                   # Headless agent/dev CLI: run, validate, diff, export, PNG atlases, dev server
├── src-tauri/                 # Thin Tauri shell: owns WorldState, binary IPC, worker threads
├── ui/                        # Vite + React + TypeScript + WebGL2 canvas + Playwright visual tests
└── fixtures/                  # Compact Earth elevation, Köppen/zone refs, landmarks (<200 KB)
```

**Separation rule:** `crates/engine` has **zero** UI, Tauri, or browser dependencies. It compiles cleanly on its own (`cargo test`, `cargo bench`) and drives both `crates/cli` and `src-tauri`.

---

## 3. Coordinate System & Two-Grid Data Model

### Grid Orientation Convention (Universal)
Every 2D raster in the entire codebase (Rust, fixtures, WebGL textures, exports) follows one invariant layout:
- **Storage:** Row-major `Vec<f32>` (or `Vec<u8>`), length `width * height`, indexed as `y * width + x`.
- **Latitude (`y`):** Row `0` is **North (`+90°`)**, row `height - 1` is **South (`-90°`)**. Cell centers: `lat(y) = 90.0 - (y + 0.5) * (180.0 / height)`.
- **Longitude (`x`):** Col `0` is **West (`-180°`)**, col `width - 1` is **East (`+180°`)**, wrapping seamlessly modulo `width`. Cell centers: `lon(x) = -180.0 + (x + 0.5) * (360.0 / width)`.
- **Regional maps are the exception:** their rasters are row-major with north at the top and west on the left, but they are flat maps in metres (Lambert azimuthal equal-area) whose edges do not wrap. North is exactly up only on the central meridian. See [Regional Maps](#regional-maps).
- **Elevation:** Single continuous `f32` heightfield in **meters** (`-6000 m` to `+8848 m` typical; `fixtures/earth_elevation_512x256.png` is encoded to `[-6000, +6000] m`). **Sea level is `0.0 m`**: `effective_elevation_m = sculpted_elevation_m - sea_level_offset_m`, where `>= 0.0` is land and `< 0.0` is ocean (bathymetry).

### Two-Grid Separation
| Grid | Resolution | Purpose | Memory Footprint |
|---|---|---|---|
| **Edit / Render Grid** | Configurable: `1024×512` (default), `2048×1024` (detailed), `4096×2048` (power user) | Elevation sculpting, high-res hillshading, coastlines, rivers, lakes, biomes, Köppen, on-demand downscaled monthly overlays | ~2–33 MB per `f32` layer |
| **Climate Sim Grid** | Configurable: `180×90` (`2° × 2°`, **default & validation reference**), e.g. `360×180` (`1° × 1°`, opt-in quality mode) | Global 12-month ocean gyres, SST, pressure, winds, temperature, synoptic moisture & precip | ~1.5 MB at `180×90` (~6 MB at `360×180`) for all 12 months × all fields |

**Why two grids:**
- Global PDE solves at the default `180×90` sim grid stay fast enough for interactive iteration on a modern laptop CPU, while users can opt into finer sim grids (e.g. `360×180`) at higher compute cost.
- Parameterize `crates/engine` by `(sim_width, sim_height)` with smoothing lengths, diffusivities, and damping in **physical units** (`m`, `km`, `m²/s`, `deg`) rather than cell counts so changing resolution doesn't silently alter the physics.
- Storing 12-month fields on the sim grid and downscaling onto the edit grid preserves razor-sharp elevation lapse rates and orographic rain shadows without unbounded RAM growth. Apply pragmatic speed-vs-memory judgement: cache intermediate or active edit-grid layers freely when doing so meaningfully speeds up simulation or layer switching (e.g. at `1024×512` / `2048×1024`), while using streaming or tiled monthly evaluation where holding all 12 full-resolution grids simultaneously would bloat memory (especially at `4096×2048`).

### Performance Targets
Wall-clock numbers below are **reference targets** (`--release` on a modern multi-core laptop CPU), **not** hard pass/fail cutoffs across different machines. Use `aether-cli diff` to catch relative slowdowns against a saved baseline on the same machine.

| Workload | Reference Resolution | Target (`--release`) | Note |
|---|---|---|---|
| Climate (`Stages 1–4` + classification) | `180×90` sim grid | `~1–3 s` | Default interactive mode |
| Hydrology (`Stage 5`) | `1024×512` edit grid | `~1.5 s` | Default edit resolution |
| Hydrology (`Stage 5`) | `2048×1024` edit grid | `~7 s` | Detailed edit resolution |
| Higher-res sim (e.g. `360×180`) | `360×180` sim grid | Opt-in (~4×–8× default) | Quality mode at longer compute time |

MVP compute runs on pure CPU Rust (`rayon` for parallel loops). GPU compute is not required for MVP, and isn't ruled out as a future optimization.

---

## 4. Planetary Parameters (Bounded Earth-Like Knobs)

All planetary physics assume Earth's radius (`6,371 km`), gravity (`9.81 m/s²`), and rotation rate (`7.292e-5 rad/s`). Four bounded knobs give worldbuilders dramatic variety without destabilizing atmospheric dynamics:

| Parameter | Default | Range | Effect |
|---|---|---|---|
| `global_temp_offset_c` | `0.0 °C` | `[-8.0, +8.0]` | Ice Age ↔ Hothouse global mean shift (shifts snow/ice lines, SST baseline, and Clausius-Clapeyron moisture capacity) |
| `axial_tilt_deg` | `23.44°` | `[10.0, 35.0]` | Controls seasonal insolation amplitude, ITCZ migration range, and monsoon strength |
| `sea_level_offset_m` | `0.0 m` | `[-500.0, +500.0]` | Non-destructive sea-level shift: `effective_elevation_m = sculpted_elevation_m - sea_level_offset_m` (positive values raise sea level and flood shelves; negative values expose land bridges) |
| `moisture_factor` | `1.0` | `[0.5, 1.5]` | Global atmospheric moisture/precipitation multiplier (arid ↔ lush worlds) |

---

## 5. The 5-Stage 2.5D Climate & Hydrology Engine (`crates/engine`)

All 5 stages are deterministic, unconditionally stable, and parameterized by physical units and configurable grid dimensions (see [Performance Targets](#performance-targets)).

**Engine boundary:** Stages 1–4 remain tightly integrated inside the 2.5D climate solver module and emit a solver-agnostic `SimClimate` output contract (monthly sim-grid ocean, wind, temperature, and synoptic precipitation fields + edit-grid downscaling interface). Stage 5 hydrology/classification, `crates/cli`, and `src-tauri`/UI depend only on these physical outputs, and 2.5D tuning constants live in an internal config struct rather than `PlanetParams` or `.aether` user parameters—allowing alternative physics backends (e.g. exoplanet or GPU solvers) to plug in cleanly at the outer boundary later without premature internal trait hierarchies.

### Stage 1 — Wind-Driven Ocean Gyres & Monthly SST
Ocean currents are the single biggest driver of realistic coastal climates (warm Gulf Stream/Kuroshio vs. cold Humboldt/Benguela/California currents).
1. **Zonal wind stress forcing** $\tau_x(\phi)$: Standard Earth-like easterlies in tropics (`|lat| < 30°`), westerlies in mid-latitudes (`30°–60°`), polar easterlies (`> 60°`).
2. **Stommel–Munk barotropic vorticity equation** on the ocean mask (`effective_elevation_m < 0`, Dirichlet $\psi = 0$ on land boundaries and coastlines):
   $$r \nabla^2 \psi - A_H \nabla^4 \psi + \beta \frac{\partial \psi}{\partial x} = \frac{1}{\rho_0 H} \nabla \times \boldsymbol{\tau}$$
   Start with the 2nd-order Stommel + harmonic diffusion form ($A_H = 0$, adding the 4th-order biharmonic Munk term only if needed for visual sharpness), solved iteratively in spherical coordinates with explicit handling of polar metric stiffness (`cos(lat)` convergence near `±90°`). Naturally produces **western boundary intensification** (narrow fast warm poleward currents on western ocean margins; broad cool equatorward return flow on eastern margins).
3. **Surface velocity** $\mathbf{u}_o = (-\frac{\partial \psi}{\partial y}, \frac{\partial \psi}{\partial x})$ (with `1/(R cos φ)` spherical metric, scaled to realistic m/s surface drift).
4. **Monthly SST (`12 × sim_width × sim_height`)**: Steady-state (or periodic annual harmonic) 2D advection-diffusion-restoring equation on ocean cells:
   $$\mathbf{u}_o \cdot \nabla T_s - K_o \nabla^2 T_s + \frac{T_s - T_{\text{eq}}(\phi, m)}{\tau_o} = 0$$
   where $T_{\text{eq}}(\phi, m)$ is radiative-equilibrium ocean temperature shifted by `global_temp_offset_c` and lagged ~1.5 months behind solar declination, optionally augmented with a simple eastern-boundary coastal upwelling cooling term if pure gyre advection under-cools Humboldt/Benguela contrasts. Clamped below at freezing (`-1.8°C`).
5. **Sea-ice fraction (`12 × sim_width × sim_height`)**: The part of the solution lost to the freezing clamp measures the heat deficit that grows ice, so cover rises smoothly from `0` at freezing to `1` at `2 °C` below it. Stages 3 and 4 use this continuous fraction; the categorical ice mask (SST tint, `sea_ice_mask` export) is for display only, because an on/off ice switch in the physics produces a visible one-cell temperature cliff at the ice edge.

### Stage 2 — Seasonal Surface Pressure & Winds
For each month $m \in \{0..11\}$:
1. **Baseline zonal pressure** $P_{\text{zonal}}(\phi, m)$: Equatorial trough (migrating seasonally with solar declination, scaled by `axial_tilt_deg`), subtropical high belts (~30° shifted seasonally), subpolar low belts (~60°), polar highs.
2. **Land-sea thermal pressure anomaly**: Compute smoothed land heating anomaly relative to zonal/ocean baseline (hot summer continental interiors → thermal lows; freezing winter interiors → high-pressure anticyclones like the Siberian High). Land heating uses the same radiative equilibrium $T_{\text{rad}}(\phi, m)$ as Stage 3, minus its positive annual-mean bias over zonal SST.
3. **Geostrophic + Ekman friction wind balance**:
   $$f \hat{\mathbf{k}} \times \mathbf{u} + \kappa \mathbf{u} = -\frac{1}{\rho} \nabla P, \qquad \kappa^2 = k_{\text{conv}}^2 + c_d^2 \left(|\mathbf{u}|^2 + U_{\text{gust}}^2\right)$$
   where $c_d = C_D / H$ is bulk aerodynamic drag and $k_{\text{conv}}$ is convective/canopy damping over perennially warm tropical lowlands. Solving this system in closed form per cell yields smooth, realistic winds everywhere (including cross-equatorial flow where $f \to 0$ without singular division!). Higher surface drag $c_d$ over land and steep orography slows and turns winds toward low pressure, producing **emergent summer/winter monsoons**, **subtropical anticyclones** (dry Mediterranean summers, moist east-coast summers), and **mid-latitude westerlies**.

### Stage 3 — Seasonal Surface Temperature
For each month $m \in \{0..11\}$ on the sim grid:
1. **Radiative land equilibrium temperature** $T_{\text{rad}}(\phi, m)$ from solar insolation (including `axial_tilt_deg` and `global_temp_offset_c`) with strong seasonal amplitude over land.
2. **Near-surface air advection-diffusion solve** over land and ocean:
   $$\mathbf{u} \cdot \nabla T - K_T \nabla^2 T + \frac{T - T_{\text{target}}}{\tau} = 0$$
   - Land air relaxes toward $T_{\text{rad}}$ over $\tau_{\text{land}} = 1.2$ days.
   - Marine air relaxes toward the ocean surface over $\tau_{\text{marine}} = 0.5$ days: SST over open water, blended by sea-ice fraction toward a cold insulated ice skin temperature. Air therefore adjusts over a finite distance across coastlines and the ice edge instead of being pinned to the cell below it.
   - Windward west coasts inherit maritime SST moderation (warm Europe, mild Pacific NW).
   - Winter continental air spills offshore and cools the sea air downwind of east coasts.
   - Deep continental interiors and leeward east coasts revert toward $T_{\text{rad}}$ (harsh Siberia, wide continental seasonal range).
3. **High-res downscaling (on demand for edit grid)**: Bilinear/bicubic interpolation of sea-level-equivalent sim temperature minus environmental lapse rate ($\Gamma \approx 6.5\text{ °C/km}$) applied to the exact edit-grid elevation.

### Stage 4 — Synoptic Moisture, Precipitation & High-Res Orography
Solves the structural flaw of naive local advection (dry continental interiors) by explicitly modeling **baroclinic storm-track eddy transport** alongside mean-wind advection:
1. **Sim-grid steady-state moisture balance** per month $m$:
   - Ocean cells inject evaporation scaled by Clausius-Clapeyron saturation at SST (warm ocean currents evaporate heavily; cold eastern-boundary currents evaporate weakly and stabilize the boundary layer → Atacama/Namib coastal deserts!), reduced in proportion to sea-ice fraction.
   - Atmospheric moisture $q$ obeys a spherical **advection-diffusion-condensation** equation:
     $$\mathbf{u} \cdot \nabla q - \nabla \cdot (K_{\text{eddy}}(\phi) \nabla q) = E_{\text{ocean}} + E_{\text{recycle}} - P_{\text{synoptic}}$$
     where:
     - $K_{\text{eddy}}(\phi)$ peaks in mid-latitude baroclinic storm tracks (`35°–60°`), carrying moisture hundreds to thousands of km into continental interiors (fixing the previous prototype's dry-core failure!).
     - Convergence uplift ($\max(0, -\nabla \cdot \mathbf{u})$) drives intense **ITCZ** and **monsoon** rainfall; subtropical subsidence suppresses precipitation in descending Hadley/subtropical-high belts (Sahara, Arabian, Australian deserts).
     - Land evapotranspiration recycles a temperature- and moisture-dependent fraction of precipitation inland (supporting deep tropical basins like the Amazon).
     - Coarse elevation-aware condensation/depletion over major plateaus and mountain belts depletes downwind vapor on the sim grid so continental-scale rain shadows (e.g. Gobi, broad cordillera lee) form realistically. Rising saturated air condenses its vapor flux at rate $w / H_q$; the relative-humidity efficiency can lower this slope rainout for dry air but never raises it.
2. **High-res Orographic Downscaling (Smith & Barstad 2004 Linear Theory)**:
   - On the **edit grid**, modulate the smooth synoptic precipitation field using local wind-aligned slope forcing ($\mathbf{u} \cdot \nabla h$) with an advective cloud-formation & fallout decay length scale ($\tau_c, \tau_f$), bounded to remain non-negative.
   - **Rain budget:** the sim grid has already rained out what the broad slopes deserve, so this step may only move rain within a region (`~330 km` at any latitude, the reach of a rain shadow), never add to it (`moisture/budget.rs`). Windward gains beyond the lee losses are scaled back; flat land and rain shadows are left alone. Where lee losses are larger, the remainder stays in the air, which leaves land rain about `1–3%` below the sim-grid total on continents.
   - **Land and sea alike:** air dried by a range stays dry beyond the coast, so rain shadows continue over the sea until they taper off (`140`–`310 km` from the range). They count in the rain budget, so a mountainous island can get more rain than the sea around it, but no more than its shadow gives up. Over the sea, slopes are measured from the sea surface, not the sea floor.
   - Produces **crisp windward precipitation maxima and sharp leeward rain shadows** even on narrow mountain chains like the Andes, Cascades, or custom sculpted fantasy ridges!

### Stage 5 — Hydrology, Lakes, Köppen-Geiger & Biomes
Computed on the **edit grid** from annual/monthly downscaled climate (using streaming or tiled monthly evaluation where appropriate at `4096×2048`, while caching intermediate buffers freely at lower resolutions when it improves responsiveness):
1. **Water Balance & Runoff**: Monthly soil moisture bucket (`P - PET` via Thornthwaite/Hargreaves PET) yields effective local runoff $R \ge 0$ and evaporative deficit over standing water.
2. **Priority-Flood Hydrology (Barnes 2014)**:
   - Depression-filling + D8 flow routing (`O(N log N)` in Rust — fast even at `2048×1024`), using true spherical neighbor distances ($\Delta x = R\cos\phi\,\Delta\lambda$, $\Delta y = R\Delta\phi$) and gentle flat-basin epsilon gradients so polar and flat-plain rivers remain organic.
   - **Emergent endorheic basins & lakes**: Before spilling a depression to the ocean, compare total catchment inflow against basin surface evaporation (`E_lake`). If evaporation balances inflow below the spill elevation, it remains a realistic **inland/salt lake**; otherwise it fills to the spill point (freshwater lake) and routes outflow onward to the sea!
   - **Outlet incision** (`crates/engine/src/hydrology/outlets.rs`): Coarse or noisy terrain is full of pits that real rivers would have drained. An overflowing lake therefore cuts its outlet down. Knickpoints retreat at a speed proportional to $\sqrt{Q}$, so an outlet cuts through at most $L = L_0 \sqrt{Q / 1000\text{ m³/s}}$ of barrier, and never deeper than a fixed limit. Water is rerouted after cutting because a cut can expose further sills. Cuts exist only in the routing surface (gorges are narrower than a cell); the edited terrain is unchanged and closed lakes are never cut.
     - **Tuning:** `HydrologyConfig::outlet_retreat_km` ($L_0$, default `200 km`; `0` disables cutting) and `HydrologyConfig::max_outlet_incision_m` (default `300 m`). Longer reach or deeper cuts mean fewer lakes. Try values without rebuilding via `aether-cli validate --outlet-retreat-km <KM> --max-outlet-incision-m <M>`.
   - Accumulate volumetric river discharge (`m³/s`) for width-scaled vector river rendering.
   - **Frozen land:** snow runs off like rain, since there is no snowpack or ice yet. Rivers are therefore not shown where the land stays frozen all year (Köppen `EF`), on maps and in exports. Discharge still counts that water, so rivers appear at the edge of the frozen land at full size. Lakes stay.
3. **Classification**:
   - **Köppen-Geiger (30 land classes + ocean; 14 simplified zones + ocean)**: Standard Peel/Beck rules on 12-month downscaled `T` and `P` (inclusive IDs `0..=30` for Köppen and `0..=14` for zones, where `0 = OCEAN`, matching `fixtures/earth_reference.json`).
   - **Ecological Biomes (14 classes)**: Elevation-, aridity-, and seasonality-aware Whittaker scheme (Ice Sheet, Tundra, Boreal Forest, Temperate Rainforest, Temperate Deciduous Forest, Temperate Grassland, Mediterranean, Subtropical Scrub, Savanna, Tropical Seasonal Forest, Tropical Rainforest, Hot Desert, Temperate/Cold Desert, Alpine).

### Lake–Climate Feedback (Stages 5 → 3 → 4 → 5)
Lakes are only known once Stage 5 has routed water, so `simulate_world` (`crates/engine/src/coupled.rs`, shared by the editor and `aether-cli`) feeds them back once:
1. Stages 1–5 run without lakes. If none emerge, that result is final.
2. Lakes are aggregated onto the sim grid by exact area overlap (`SimLakes`: cover `f_lake`, surface elevation, depth, annual evaporation). Stages 1–4 only see this leaf type and never depend on Stage 5.
3. **Lake surface:** a well-mixed layer (up to `50 m`) follows the lake-free air temperature with time constant $\tau = \rho c_p H / \lambda$, so deep lakes lag and damp the seasons. Below `0 °C` it freezes over with an insulating ice skin.
4. **Stage 3** is re-solved with each cell relaxing toward a flux-weighted mix of land ($\tau_{\text{land}}$) and lake ($\tau_{\text{marine}}$).
5. **Stage 4** is re-solved with lake evaporation as an extra vapor source, while only the lake-free part of the cell recycles rain through soil. The annual total is what hydrology says each lake actually loses (a closed lake cannot evaporate more than flows in); the lake–air vapor pressure deficit spreads it over the ice-free months.
6. Stage 5 is rerun. Temperature and precipitation are downscaled over the water surface on lakes, not the submerged terrain.

Ocean currents and winds are not re-solved. One pass is enough: a further pass changes lakes several times less than the first, and a fixed pass count cannot oscillate. The rerun starts from the lake outlets already cut in the first routing. Use `aether-cli validate --no-lake-feedback` to compare against the uncoupled climate.

### Known 1-Level 2.5D Scope Boundaries
The built-in `aether-2.5d` solver is a fast, steady-state 1-level monthly PDE model. The following real-world phenomena are **known structural limits** of this formulation and are explicitly deferred to post-MVP extensions or a future pluggable `2.5D+` / exoplanet backend (see [`docs/ROADMAP.md`](ROADMAP.md)) rather than approximated with stacked latitude/temperature gates inside Stage 4:
- **Subtropical oceanic anticyclones:** Splitting the subtropical high belt into distinct oceanic cells via stationary planetary waves (which feed warm, moist return flow onto humid subtropical east coasts); without them, subtropical east coasts run drier than on Earth.
- **Vertical separation of heat lows & monsoons:** Separating shallow, dry continental summer heat lows from deep, moist monsoon troughs.
- **Multi-layer convection & radiative feedbacks:** Zonal overturning cells (Walker circulation), explicit CAPE / convective adjustment (equatorial rainforests currently rely on a unified ITCZ land-convection boost and RH exemption), and cloud-albedo radiative feedback.
- **High-latitude boreal interior wet bias:** Broad mid-latitude baroclinic storm-track eddy diffusivity combined with high cold-air relative humidity leaves deep subarctic continental interiors slightly wetter than Earth's driest boreal basins.
- **Mountain ranges dry the air too little:** Mid-latitude moisture transport is mostly eddy *diffusion*, which stands for weather systems `~1000 km` across but acts at every scale. It refills the air above a range almost as fast as rain empties it (it supplies about two thirds of the rain around a steep mid-latitude range), so vapor barely drops along the windward slope. Wet peaks therefore still grow with sim resolution, and rain shadows far downwind are weaker than on Earth. Fixing this needs scale-aware or advective eddy transport, not a cap on mountain rain.
- **Earth-like rotation rate & gravity:** Baseline Hadley, ITCZ, and storm-track latitudes migrate with `axial_tilt_deg` but are fixed for Earth-like planetary rotation and radius rather than dynamically rescaled for exotic or tidally locked worlds.
- **Simplified lakes:** Lakes do not alter winds (no lake breezes) and all freeze at `0 °C`, since salinity is not simulated. Lake-effect rain and shore moderation narrower than a sim cell are not resolved.
- **Uncoupled surface reservoirs:** Dynamic continental ice sheets and multi-season snowpack albedo/meltwater feedback (tracked as explicit near-term post-MVP extensions).

---

## 6. Macro-Plausibility Validation Criteria

Earth reference validation stays anchored at the default `180×90` sim grid (`fixtures/earth_koppen_180x90.png` and `fixtures/earth_zone_180x90.png`).

1. **Performance:** Meets the interactive reference targets in [Performance Targets](#performance-targets) (`--release`) with no unexplained regression vs. baseline in `aether-cli diff`.
2. **Numerical Invariants:** Zero NaNs/Infs, bounded temperatures (`[-90°C, +60°C]`), non-negative precipitation, global mean annual precipitation within `[700, 1200] mm/yr`, exact longitude periodicity (no seam at `±180°`), plus a non-default sim-grid sanity run (e.g. `360×180`, no NaNs/blow-up).
3. **Earth Macro-Landmarks** (verified via `fixtures/earth_reference.json`):
   - **Ocean SST contrasts**: All 4 cross-ocean pairs have the right sign and realistic magnitude (warm Gulf Stream vs. Labrador, cold Humboldt vs. Coral Sea, cold Benguela vs. Brazil, warm Kuroshio vs. California).
   - **Landmarks**: Amazon wet rainforest (`>1500 mm/yr`), Sahara & Atacama & Gobi arid (`<250–300 mm/yr`), India summer monsoon (`Jul >> Jan`), Seville/Mediterranean summer-dry, Paris noticeably warmer in Jan than Labrador at similar latitude, Yakutsk extreme seasonal range (`>35°C`), Central US continental interior receives meaningful rain (`>400 mm/yr`), PNW wet windward coast.
   - **Coarse Köppen agreement**: **≥ 70% tolerant agreement** (same simplified zone or adjacent Köppen class; ~75–80% aspirational) against `fixtures/earth_koppen_180x90.png`.
   - **Idealized synthetic physics suite** (`crates/engine/tests/synthetic_physics.rs`): Procedural zero-binary diagnostic worlds (aqua-planet, flat slab continent, single N–S ridge, resolution invariance, closed inland basin, inland sea) verify circulation belts, coastal/interior gradients, monsoon reversal, rain shadows, lake/runoff balance, and lake–climate feedback free of Earth geographic confounding.
   - **Universal land/ocean macro balance**: `validate` records `land_mean_precip_mm_yr` and `ocean_mean_precip_mm_yr` alongside `global_mean_precip_mm_yr` for every world (Earth and fantasy) so wet-ocean / dry-land misallocations show up immediately without overfitting to Earth reanalysis data. These are sim-grid values; `edit_precip_max_mm_yr` and `edit_land_mean_precip_mm_yr` record the downscaled rain the map shows.
4. **3 Synthetic Fantasy Test Worlds** (generated procedurally by `crates/cli`):
   - *Supercontinent (Pangea-like)*: coastal monsoon, dry subtropical interior, western-boundary warmth.
   - *Equatorial Archipelago*: lush tropical islands with local orographic windward/leeward contrast.
   - *North-South Cordillera Continent*: dramatic rain shadow across a continuous north-south mountain wall in both trade-wind and westerly belts.
   - All 3 pass human visual review of the CLI PNG atlas plates.

---

## 7. Application & Editor Architecture (Tauri + React + WebGL2)

### IPC & State Ownership
- **Rust (`src-tauri`)** owns the authoritative `WorldState` (edit elevation buffer, brush undo stack, planetary params, simulation cache, downscaled layer cache, hydrology graph).
- **Binary IPC (never JSON for grids):** Map rasters transfer as raw `Float32Array` / `Uint8Array` bytes via Tauri raw binary `Response` (or custom `aether://` asset protocol). Metadata, brush strokes, and point queries use small typed JSON commands.
- **World creation:** New worlds are generated without holding the session lock, with progress events (named stage, `step`, `fraction`, `message`). The open project stays usable and is replaced only when the new world is complete, so cancelling or a failure leaves it untouched. Opening or importing another project cancels a running build.
- **Background execution:** Simulation and hydrology run on a dedicated Rust worker thread (`rayon` internally for multi-core speed) emitting progress events (`stage`, `fraction`, `message`) with cancellation support if the user edits terrain mid-run.

### TypeScript `EngineBridge` Abstraction
To enable fast browser dev and headless Playwright visual verification without needing to launch a native Tauri window:
```ts
export interface EngineBridge {
  getWorldMeta(): Promise<WorldMeta>;
  fetchLayerBinary(layer: LayerId, month?: number): Promise<ArrayBuffer>;
  applyBrush(stroke: BrushStroke): Promise<DirtyRect>;
  runSimulation(params: PlanetParams, onProgress: ProgressCb): Promise<SimSummary>;
  inspectPoint(lat: number, lon: number): Promise<CellClimateReport>;
  exportFile(req: ExportRequest): Promise<void>;
}
```
- **Desktop mode:** `TauriBridge` calls Tauri `invoke` + binary responses.
- **Browser / Agent test mode:** `HttpDevBridge` talks to `crates/cli serve-dev` (tiny local HTTP server exposing the exact same Rust engine over binary HTTP endpoints!) so Vite + Playwright tests the **real Rust physics and real WebGL2 shaders** headlessly!

### WebGL2 Rendering Pipeline (`ui/`)
- **2D Canvas (Primary Editor):** Seamless-wrap equirectangular viewport (`pan`, `zoom`, `horizontal wrap`). Single GPU shader pipeline compositing:
  - Active data texture (`R32F` or `R8UI`) + LUT colorscale texture.
  - Real-time **GPU hillshading** computed directly from the elevation texture normal gradient.
  - Crisp coastline contour (`elevation == 0`), bathymetry tinting, optional elevation isolines.
  - Vector/GPU overlays: river network polylines (width scaled by `log(discharge)`), lake fill, animated or static wind vectors/streamlines, ocean current streamlines.
  - Live brush cursor overlay with radius & strength preview.
- **3D Globe Toggle:** Spherical mesh in WebGL2 reusing the **exact same GPU textures** (orbit camera to inspect poles, ocean connectivity, and global circulation without equirectangular distortion). Terrain brushes and plate editing work on both: strokes, plate edits, and the brush outline are positions and distances on the globe, never map or screen coordinates.

### Terrain Sculpting & Project Format
- **Starting states:** Plate Tectonics (default: plates, crust history, uplift, and river erosion, with a live layout preview), Procedural Generator (FBM + ridged multifractal mountain chains, deterministic seed), 8/16-bit PNG Heightmap Import (with interactive sea-level slider + optional auto-bathymetry), or Blank Ocean. Tectonic terrain solves its long uplift history on a fixed `20 km` grid (`2048×1024`) and refines to `4096×2048` before averaging down for smaller edit sizes, so edit resolution controls editing speed and memory rather than initial build time.
- **Edit Plates (worlds built from plates, and blank oceans):** A temporary task, not a permanent mode, that swaps the tool rail and options bar. The client keeps an ordered list of `PlateEdit`s and sends all of it with each request; the engine applies it to the saved layout, so undo within the task drops the last edit and nothing changes until **Build terrain**. Edits hold positions on the globe, never map coordinates, so 2D and 3D share them. `preview_plates` answers with one binary frame (crust height, plate ids, boundary segments with their setting and speeds, and plate positions and motion) in about `0.1 s` at `512×256`; the client runs one preview at a time and skips to the latest edits. The sea level is held while editing unless the user asks to keep the ocean share. `rebuild_plates` runs the full build with progress and cancel, replaces terrain and layout in one undo step, and drops the old climate.
  - *Splitting and joining:* A plate carries any number of continents and patches of ocean floor. Splitting stores a great circle, in the frame before the continents drifted, as an edge of both parts. The parts keep sharing the blocks, belts, and basins of the whole, and the same outline irregularity bends the cut, so their coasts match. Land stays unchanged until the parts move; then crust stretches across the opening and thins until a sea takes its place. Joining only changes which plate carries what, so joining two halves gives back the land as it was.
  - *Painting and removing continents:* A stroke with a width (`PlateEdit::PaintContinent`) says about how much land there is and where; the engine lays blocks of crust along it and shapes the coast like that of any other continent, so it moves, turns, and splits like one. The blocks of each section of the stroke then grow or shrink together until about as much sea has turned into land as the stroke covers (`land_fit.rs`), measured at the sea level that the editor holds. Seas that flood an inland basin count as land there. The draws depend only on where the stroke starts, so the shape stays put while the stroke grows. A stroke extends the painted continent it touches first; next to any other land it becomes a continent of its own on the same plate. Strokes on ground that is land already are refused. A painted continent never was part of the landmass that broke up, so its blocks are marked `standalone`: they neither trim the coasts of others nor are trimmed. Its geology only sets what those blocks are (shield), how they join (belts), and how the interior is warped (highland, basin); young mountains, rifts, and volcanoes still come only from plate boundaries. A removed continent leaves its blocks in the layout, because they still explain the coasts that once faced it, and takes along slivers that had merged with it. A plate that loses its last continent keeps its place as a patch of ocean floor.
  - *Plates from scratch:* A blank ocean starts with `PlateLayout::blank_ocean`: one plate at rest whose patch of ocean floor reaches around the globe. Such a patch lies beneath all others, so an added plate has the reach the user gave it, and only cuts limit it. Its terrain keeps the depth chosen in New Project until the first build. An ocean share says nothing about the sea level of a world without land, so the sea then stands where old sea floor is as deep as on Earth (`OPEN_OCEAN_LEVEL_KM`), close to the level of generated worlds; the relief builder keeps that level instead of solving for a share. Once there is land, the layout stores the ocean share it was built with, even beyond the range the generator offers.
- **Where controls go:** The same kind of control is always in the same place.
  - *Options bar (top):* settings of the tool in hand, and nothing else but how to finish a task such as plate editing. Every tool in hand can be put down by its key, `V`, `Esc`, its button in the rail, or the ✕ in the bar. The bar gets more compact and wraps where there is little room, but never hides a control.
  - *Right panel:* what is selected, with everything that can be changed about it (a plate, a boundary), or readings of it (a pinned point); its Planet tab holds settings of the whole planet. While a tool needs explaining, such as painting continents, the panel does that.
  - *Pop-ups beside the tool rail:* what the map shows (Layers), and passes over the whole world that are set up and then run (Global Erosion).
  - Sizes of brushes and strokes are shown as their full width on the ground, whatever the engine takes.
- **6 Core Brushes:** `Raise`, `Lower`, `Set Altitude`, `Flatten / Plateau`, `Smooth`, `Mountain Ridge` (directional/ridged noise stamp). Configurable width, falloff curve, strength, and optional land-only/ocean-only lock. Snapshot/tile-based Undo/Redo stack (≥ 50 steps).
- **Inspection UI:** Map-first layout (collapsible left tool/param sidebar, collapsible right inspector/legend, bottom 12-month timeline scrubber). Hover readout (`lat, lon, altitude, active layer value`); click-pin opens an **annual climograph** (Walter-Lieth temperature curve + monthly precip bars + Köppen/Biome badge + elevation/river readout).
- **Project File (`.aether`):** Zip archive containing `manifest.json` (schema version, `engine_id`/`engine_version`, grid dimensions, planetary params, saved viewport views — stored under `bookmarks`) + `elevation.f32.zst` (lossless compressed heightfield) + `plates.json` for worlds with plates (the plate layout, and whether the terrain has been changed since) + `regions/index.json` and `regions/<id>/{snapshot.json,snapshot.bin.zst,rivers.bin.zst,elevation.f32.zst,cover.u8.zst}` for worlds with saved regional maps. Files without `plates.json` or region entries open normally; older versions skip unknown entries. World climate is deterministically recomputed in a few seconds on load.
- **Exports (Creator & Game-Dev Pack):** Implemented in `crates/engine` so both the UI export modal and headless `aether-cli export` share one pipeline (supporting the full globe, saved regional crops, or an open regional map with `lambert_azimuthal_equal_area` projection, centre, and cell-size metadata):
  - **Visual PNG renders:** High-res map renders with active overlays + optional legend, plus optional 12-month PNG sequences for seasonal layers.
  - **Heightmap & categorical masks:** 16-bit grayscale PNG heightmap (with sidecar `heightmap.json` documenting min/max meters) and categorical PNG masks (Biome, Köppen-Geiger, Land/Sea/Lake, River network).
  - **Game Data Bundle (static + 12-month):** Self-describing folder or `.zip` with `manifest.json` (dimensions, lat/lon bounds, coordinate convention, `engine_id`/`engine_version`, `PlanetParams`, per-layer `dtype`/`units`/`min`/`max`, and categorical ID tables), static edit-grid rasters (elevation, land/ocean/lake mask, biome, Köppen, simplified zone, river discharge, D8 flow direction, optional river polylines JSON), and user-selectable **monthly (`01`–`12`) layers** (temperature, precipitation, soil moisture, runoff, winds `(u, v)`, SST / sea-ice, ocean currents `(u_o, v_o)`). Streamed month-by-month to disk to bound RAM at high resolutions, with selectable raw row-major `f32`/`u8` binaries or normalized 16-bit PNGs and selectable edit-grid or sim-grid resolution.

### Regional Maps
A saved regional map (`crates/engine/src/regional/`) selects part of a simulated world and builds a detailed 2D local map (`100 m – 1 km` per cell) that agrees with the world's elevation, coastlines, main rivers, and climate.
- **Frame & projection:** Defined by a centre `(lat, lon)` and size `(width_km, height_km)` using a **Lambert azimuthal equal-area** projection centred on the frame. Every cell has equal area, poles and the date line need no special handling, and edges do not wrap. North is exactly up only on the central meridian, so the view shows a north arrow.
- **Cell size & detail tiers:** Driven by a working-cell budget covering the visible frame plus a hidden border (`1.5` world cells on each side, capped at `600` cells): `Draft` (`1M` cells), `Standard` (`4M`, default), and `Detailed` (`16M`). Cell size is at least `100 m`, each visible side stays within `4096` cells (baseline WebGL2 `MAX_TEXTURE_SIZE`), and sizes snap to clean steps (`10 m` below `200 m`, `25 m` below `500 m`, `50 m` below `1 km`, `100 m` from `1 km`).
- **Boundaries & non-goals:** Terrain is shaped on the world map — regions have no sculpting, no endless zoom, and never alter the world map or its climate.
- **Generation pipeline:**
  1. `RegionSnapshot::take` copies elevation, monthly climate, runoff, rivers, and lakes under the frame and hidden border.
  2. Main rivers, lakes, and coasts follow the world using noise tied to positions on the globe so overlapping regions agree on them; river beds always descend (showing gorges where the world only cut outlets in its routing surface).
  3. Resolution doubles repeatedly, adding relief scaled to surrounding relief, carving valleys, and restoring world-cell averages.
  4. Local lakes (ice-dug hollows in cold land, wind-dug hollows in deserts, sediment fill, water balance into overflowing lakes, salt lakes, or dry pans) and gently sloping filled hollows are added below the world map's lake threshold.
  5. Water routes through the shared flat open-edge `D8Geometry` solver with world river inflows at the border; runoff between gauges scales so main rivers keep their world discharge. Rivers are drawn as lines and hidden where even the warmest month is below `0 °C`.
  6. Monthly climate and biomes are computed on demand from the snapshot (`-6.5 °C/km` temperature lapse rate, relief-adjusted rain preserving world-cell averages with rain shadows continuing over the sea, river-floodplain greening, marshes, and the same Köppen/biome rules as the world).
- **Persistence & staleness:** `.aether` stores each region's permanent ID, settings, snapshot, and finished working-grid terrain/cover; rivers, climate, and biomes are recalculated when reopened. A region is marked outdated when the world data in its snapshot changes (known limit: exact comparison can over-mark distant regions after small edits).
- **Settlements & realms compatibility:** Anything placed on maps in future features uses latitude/longitude with a permanent ID and physical units (never cell indices), has a single owner (world vs. region), stores borders once on the globe, and keeps political provinces separate from crust provinces in `tectonics/provinces.rs`.

---

## 8. First-Class Agent Tooling

Tooling is designed so AI agents can **run, measure, and visually see** every change without human verbal translation:
1. **`crates/cli validate`** — Runs Earth + 3 synthetic worlds, writes to `target/agent-reports/<run-id>/` (gitignored):
   - `earth_atlas.png` (2×3 labeled plate: Elevation, Ocean Currents+SST, Jan/Jul Winds, Jan/Jul Temp, Annual Precip, Köppen + reference side-by-side).
   - `fantasy_<name>_atlas.png` (same plate for each synthetic world).
   - `report.json` (timings per stage, invariants pass/fail, all 15 Earth landmarks modeled vs. reference, all 4 SST contrasts, exact & tolerant Köppen scores).
2. **`crates/cli diff <dir_a> <dir_b>`** — Generates side-by-side comparison PNGs, difference heatmaps, and a JSON delta summary.
3. **`crates/cli serve-dev`** — Exposes the real Rust `engine` over localhost HTTP binary endpoints for `ui/` browser dev & **Playwright** headless visual verification (`pnpm test:visual`), capturing labeled screenshots of the actual React + WebGL2 editor, brush strokes, overlays, and 3D globe preview.
4. **`crates/cli region-preview`** — Builds regional maps beside their parent world (with `--gallery` for inspecting a fixed set of ordinary places and `--overlap` for checking agreement between overlapping frames).
5. **`crates/cli realms-preview`** — Draws every stage of the political map (`crates/engine/src/realms/`) for Earth, the three synthetic worlds, and worlds built from plates, over several seeds, resolutions, and close-up views.
