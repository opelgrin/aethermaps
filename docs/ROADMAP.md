# AetherMaps (`aethermaps-next`) — Phased Roadmap & Kickstart Plan

This roadmap sequences work to de-risk both halves of the project early:
1. Prove the **fast 2.5D physics engine** (interactive default mode, convincing Earth + fantasy maps) in a time-boxed Phase 1 via a headless Rust CLI with visual PNG atlases.
2. **Freeze Phase 1** as soon as the Macro-Plausibility Gate passes, and immediately build the **interactive Tauri + WebGL2 map editor** in Phase 2.

---

## Phase 0 — Workspace Skeleton & Agent Tooling Foundation

**Goal:** Compilable Rust workspace, fixture loading, synthetic test worlds, and PNG/JSON report renderer ready before any climate physics is written.

### Tasks
1. Initialize Cargo workspace (`Cargo.toml`) with two crates:
   - `crates/engine` (`aether-engine`)
   - `crates/cli` (`aether-cli`)
2. Define core types in `crates/engine`:
   - `Grid<T>` (row-major `width × height`, universal coordinate helpers: `lat(y)`, `lon(x)`, `wrap_x(x)`, bilinear/bicubic sampling, `cos_lat(y)` spherical metrics).
   - `PlanetParams` (4 bounded Earth-like knobs with validation/clamping).
   - `WorldElevation` (`Grid<f32>` in meters, sea level `0.0 m`, effective elevation & land mask helpers, downsampling to the configurable sim grid — default `180×90`).
   - Deterministic procedural terrain generators (FBM + ridged multifractal) and 3 named synthetic fantasy test worlds:
     - `supercontinent` (Pangea-like landmass spanning subtropics to high latitudes with a central/western mountain spine)
     - `archipelago` (equatorial & tropical volcanic islands with steep relief)
     - `cordillera` (north-south continent split by a continuous high mountain range across trade-wind and westerly belts)
3. Implement fixture loader in `crates/cli`:
   - Load `fixtures/earth_elevation_512x256.png` (16-bit PNG → `Grid<f32>` meters using `fixtures/earth_reference.json`).
   - Load `fixtures/earth_koppen_180x90.png`, `fixtures/earth_zone_180x90.png`, and landmark definitions.
4. Implement **Agent Visual Atlas Renderer** in `crates/cli`:
   - Crisp bitmap font / labels, colorbars, coastlines, gridlines, and 2×3 multi-panel PNG composer (`image` crate).
   - `aether-cli validate --out <dir>` and `aether-cli diff <dir_a> <dir_b>` subcommands (initially rendering elevation + synthetic world previews + `report.json`).

**Exit check:** `cargo test --workspace` passes and `aether-cli validate` generates crisp, labeled elevation PNGs of Earth + 3 fantasy worlds (target `~0.5s` in `--release`).

---

## Phase 1 — 2.5D Climate, Hydrology & Biome Engine (Time-Boxed Proof-of-Concept)

**Goal:** Build and visually verify all 5 physical stages in `crates/engine`, hit the Macro-Plausibility Gate, and **freeze physics**.

**Engine boundary:** Keep Stages 1–4 tightly integrated internally inside the 2.5D climate module (avoid premature per-stage traits), but expose a clean, solver-agnostic output contract (`SimClimate` on the sim grid + edit-grid downscaling interface) that Stage 5 hydrology/classification, `crates/cli`, and the Phase 2 editor consume. Keep 2.5D tuning constants out of `PlanetParams` and `.aether` user parameters so alternative physics backends can plug in cleanly at the outer boundary later.

Build one stage at a time; after each stage, run `aether-cli validate` and visually inspect `earth_atlas.png` and `fantasy_*_atlas.png`:

### 1.1 Stage 1 — Ocean Gyres & Monthly SST
- Implement a spherical barotropic vorticity solver on the configurable sim grid (default `180×90`) ocean mask (`effective_elevation_m < 0`): start with 2nd-order Stommel drag + harmonic diffusion (adding the 4th-order biharmonic Munk $\nabla^4\psi$ term only if needed) and handle polar metric stiffness (`cos(lat)` convergence near `±90°`).
- Derive surface ocean currents `(u_o, v_o)` with western boundary intensification.
- Solve monthly steady-state SST advection-diffusion-restoring (`12 × sim_width × sim_height`) with freezing floor (`-1.8°C`), plus an optional simple eastern-boundary coastal upwelling cooling term if pure gyre advection under-cools Humboldt/Benguela contrasts.
- **Check:** All 4 `ocean_sst_contrasts` in `fixtures/earth_reference.json` have the right sign and clear thermal contrast; currents visibly form clockwise NH / counterclockwise SH subtropical gyres.

### 1.2 Stage 2 — Seasonal Surface Pressure & Winds
- Monthly zonal pressure belts (migrating with solar declination × `axial_tilt_deg`) + smoothed land-sea thermal pressure anomalies.
- Solve algebraic Coriolis + Ekman friction balance per cell (`f k×u + κ u = -(1/ρ) ∇P`), with higher drag over land/mountains.
- **Check:** Trade winds, mid-latitude westerlies, seasonal Indian/East Asian monsoon reversal, and NH subtropical anticyclones clearly visible on Jan/Jul wind plates.

### 1.3 Stage 3 — Seasonal Surface Temperature & Lapse-Rate Downscaling
- Monthly radiative equilibrium land temperature + maritime advection-diffusion solve (ocean SST fixed as coastline boundary).
- On-demand high-res downscaling via bilinear/bicubic interpolation + elevation lapse rate (`-6.5 °C/km`).
- **Check:** Europe (Paris) noticeably warmer in January than Labrador at similar latitude; Yakutsk seasonal swing `> 35°C`; smooth temperature response to `global_temp_offset_c` and `axial_tilt_deg`.

### 1.4 Stage 4 — Synoptic Moisture, Storm Tracks & Smith-Barstad Orography
- Monthly sim-grid (default `180×90`) steady-state moisture advection-diffusion-condensation with:
  - Clausius-Clapeyron ocean evaporation (cold currents evaporate weakly → coastal deserts).
  - Latitude-dependent baroclinic storm-track eddy diffusivity `K_eddy(lat)` (carries rain into continental interiors!).
  - ITCZ convergence uplift + subtropical high subsidence suppression + inland evapotranspiration recycling.
  - Coarse elevation-aware condensation/depletion over major plateaus and mountain belts so continental-scale rain shadows (e.g. Gobi, `cordillera` lee) genuinely deplete downwind vapor.
- High-res edit-grid **Smith & Barstad (2004)** linear orographic precipitation downscaling (`u · ∇h` with cloud conversion/fallout smoothing) using bounded, non-negative modulation that sharpens local ridge-scale contrast without distorting macro precipitation balance.
- **Check:** Amazon wet (`>1500 mm/yr`), Sahara/Atacama/Gobi arid, India summer monsoon (`Jul >> Jan`), Seville summer-dry, Central US interior humid (`>400 mm/yr`), crisp rain shadow on the `cordillera` fantasy world!
- **Coupled calibration pass:** Once Stages 1.1–1.4 are wired together (since Stage 2 winds feed Stages 3 & 4), run one brief, time-boxed calibration pass strictly against the Macro-Plausibility Gate—with zero Earth-specific lat/lon hacks. Re-measure Stage 1.1 high-latitude SST and winter sea-ice extent here once Stage 1.3 coastal temperatures (`europe_paris`, `labrador_schefferville`, `arctic_nunavut`) and Stage 1.4 evaporation are active.

### 1.5 Stage 5 — Hydrology, Lakes, Köppen-Geiger & Biomes
- Monthly soil moisture bucket (`P - PET`) → annual runoff + lake evaporative demand. Balance speed and RAM pragmatically: cache intermediate layers where it speeds up simulation or layer switching at default/detailed resolutions, while using streaming or tiled monthly evaluation where full-resolution 12-month allocations would blow up memory (especially at `4096×2048`).
- Priority-Flood depression filling + D8 flow routing (using true spherical step distances `R cos(lat) dlon`, `R dlat` and flat-basin epsilon tie-breaking for organic drainage) + **emergent endorheic lakes** (basin fills only to evaporation equilibrium if `inflow < spill_evap`, otherwise spills to river network) + river discharge (`m³/s`).
- 30-class Köppen-Geiger (`0..=30` with `0 = OCEAN`) + 14-class simplified zones (`0..=14` with `0 = OCEAN`) + 14-class ecological biomes.

### 1.6 Scoped Physics Tuning Check (Optional, Pre-Optimization)
- Once the full 5-stage pipeline (climate, biomes, rivers, and emergent endorheic lakes) is visible end-to-end across Earth and all 3 synthetic worlds, run a strictly time-boxed review for obvious, high-leverage physical wins (e.g. humid subtropical/interior moisture reach, high-latitude summer temperature range, or endorheic lake balance) — with zero Earth-specific lat/lon hacks.
- **Anti-rabbit-hole rule:** Only keep changes that yield a clear, broad improvement across both Earth and fantasy atlases via `aether-cli diff`. **Exiting with zero changes is explicitly an acceptable outcome.**

### 1.7 Performance & Optimization Pass (Pre-Freeze)
- Profile the complete Stages 1.1–1.5 pipeline at default (`180×90` sim, `1024×512` edit) and high-res (`360×180` sim, `2048×1024` edit) using per-stage timings in `report.json`.
- Target measured hotspots without sacrificing determinism: e.g., coarse-grained 12-month `rayon` parallelism with reused matrix/preconditioner factorizations across months in `spherical_pde.rs`, eliminating redundant allocations/clones, and tuning Stage 5 downscaling/Priority-Flood memory & throughput.
- **Check:** Verify unchanged physical outputs and concrete speedups via `aether-cli diff <baseline> <current>` before freezing Phase 1.

### Phase 1 Freeze Gate (Verify Before Moving to Phase 2)
See [`ARCHITECTURE.md` §6](ARCHITECTURE.md#6-macro-plausibility-validation-criteria) for detailed criteria.
- [x] Performance: Meets interactive reference targets at default resolution (`180×90` sim, `1024×512` edit, `--release`), with timings recorded in `report.json` for `aether-cli diff` regression tracking.
- [x] Numerical sanity: Zero NaNs/Infs, exact longitude periodicity, global mean annual precip in `[700, 1200] mm/yr`, and a non-default sim-grid sanity run (e.g. `360×180`, no NaNs/blow-up).
- [x] Earth checks: Macro landmarks & SST contrasts pass qualitative checks; tolerant Köppen agreement **≥ 70%** (~75–80% aspirational) against `fixtures/earth_koppen_180x90.png`.
- [x] All 3 synthetic fantasy worlds visually approved by the user.
- **Action on pass:** Tag `phase-1-climate-frozen` and move straight to Phase 2.

---

## Phase 2 — Tauri + React + WebGL2 Interactive Map Editor (MVP)

**Goal:** Ship a fast, tactile, power-user desktop map editor wired to the frozen Phase 1 engine, with Playwright visual verification.

### 2.1 Shell, Binary IPC & Dev Bridge
- Add `src-tauri` (Tauri v2) and `ui/` (Vite + React + TypeScript + Tailwind/Radix).
- Implement `aether-cli serve-dev` exposing the real Rust `WorldState` over local binary HTTP endpoints.
- Implement TypeScript `EngineBridge` (`TauriBridge` + `HttpDevBridge`) so the entire UI runs identically in Tauri and in Chrome/Playwright.
- Set up Playwright visual test harness (`pnpm --dir ui test:visual`).

### 2.2 WebGL2 Canvas (2D Seamless-Wrap + 3D Globe Preview)
- 2D Equirectangular WebGL2 canvas with smooth pan/zoom, horizontal wrap-around, GPU hillshading from `R32F` elevation texture, bathymetry tint, crisp `0 m` coastline contour, and LUT colorscale rendering.
- Read-only **3D WebGL Globe** preview toggle sharing the exact same GPU textures.
- Vector/GPU overlays: river polylines (log-discharge width), lakes, wind vectors/streamlines, ocean current streamlines, elevation isolines.

### 2.3 Terrain Sculpting & Creation
- New World modal: Blank Ocean, Procedural Seed (FBM + ridged mountains, configurable `1024×512` / `2048×1024` / `4096×2048`), or **8/16-bit PNG Heightmap Import** (with sea-level calibration slider + auto-bathymetry generator).
- 6 sculpting brushes executed in Rust with dirty-rect texture updates: **Raise, Lower, Set Altitude, Flatten, Smooth, Mountain Ridge**.
- Brush radius/strength/falloff + land/ocean lock + Undo/Redo stack (≥ 50 steps).

### 2.4 Climate Simulation, Inspection & Exports
- **Simulate Climate** button running asynchronously on a Rust worker thread with stage progress bar & cancellation on edit, plus a **Simulation Grid Resolution** selector (e.g., Fast `180×90`, Detailed `360×180`, Ultra `540×270` / `720×360` with runtime hints) independent of the edit grid resolution.
- Variable switcher (Elevation, Biomes, Köppen, Temperature, Precipitation, Winds, Ocean Currents/SST, Soil Moisture, Runoff) + **12-month timeline scrubber** (play/pause).
- 4 bounded planetary sliders (Temp Offset, Axial Tilt, Sea Level, Moisture Factor).
- Hover status bar (`lat, lon, elevation, active value`) + click-to-pin **annual climograph** (temperature line + precip bars + Köppen/Biome badge + elevation/river discharge).
- Viewport bookmarks (save/jump to regional crops).
- **Project Save/Load (`.aether`)** (recording `engine_id` / `engine_version` in `manifest.json`) + **Creator & Game-Dev Export Pack** (shared in `crates/engine` between the UI export modal and a headless `aether-cli export` subcommand, supporting full globe or saved regional crops):
  - **Visual renders:** High-res PNG map renders with active overlays + optional legend, plus optional 12-month PNG sequence for seasonal variables.
  - **Quick masks & heightmap:** 16-bit grayscale PNG heightmap + sidecar JSON, and categorical PNG masks (Biome, Köppen-Geiger, Land/Sea/Lake, River network).
  - **Game Data Bundle (static + monthly):** Self-describing directory or `.zip` with `manifest.json` (grid dimensions, lat/lon bounds, coordinate convention, `engine_id`/`engine_version`, `PlanetParams`, per-layer `dtype`/`units`/`min`/`max`, and Biome/Köppen/Zone/Water ID lookup tables), static edit-grid layers (elevation, land/ocean/lake mask, biome, Köppen, simplified zone, river discharge, D8 flow direction, optional river polylines JSON), and user-selectable **12-month (`01`–`12`) layers** (temperature, precipitation, soil moisture, runoff, winds `(u, v)`, SST / sea-ice mask, ocean currents `(u_o, v_o)`) streamed month-by-month to disk in raw row-major `f32`/`u8` binaries or normalized 16-bit PNGs at selectable edit-grid or sim-grid resolution.

---

## Phase 3 — Polish, Scale & Distribution

**Goal:** Harden performance at `4096×2048`, give the editor a refined dual-theme design system, close desktop UX/security gaps, and ship downloadable cross-platform builds via GitHub Releases.

**Already complete from Phase 2:**
- Keyboard shortcuts (`ui/src/lib/hotkeys.ts`), `?` shortcuts guide, native menus/accelerators, and text-field Undo/Redo forwarding.
- Baseline 2K/4K memory guardrails (`FULL_MONTHLY_CACHE_CELL_LIMIT` capping monthly LRU caches above `1024×512`, streaming monthly downscales in `edit_products.rs`, `u32::MAX` sentinels in `hydrology.rs`, and streaming exports).
- Shared `WorldSession`, typed `{ code, message }` error boundary, single-source palette (`palette.rs` → `palette.generated.ts`), and WebGL2 uniform caching + `texSubImage2D` dirty-rect updates.

### 3.1 Scale & `4096×2048` Performance
- Profile and record a `4096×2048` (plus `2048×1024` reference) baseline covering brush sculpting latency, Priority-Flood hydrology time & peak RSS, `stream_edit_climate` peak RSS (including the fused-pass accumulator trade-off noted in `crates/engine/src/edit_products.rs`), 33 MB binary IPC transfer time, and `.aether` save/load + export throughput.
- Optimize measured bottlenecks only (e.g., sequential classify-then-hydrology fallback above a cell threshold if fused peak RSS hurts, Priority-Flood memory/latency tuning, or dirty-patch / undo memory tuning at 4K).
- Guard WebGL2 texture allocation against `MAX_TEXTURE_SIZE` (and handle missing `OES_texture_float_linear` cleanly) so large grids degrade gracefully on lower-end GPUs.
- Add a repeatable high-res benchmark/profiling command (e.g. `just` recipe or `aether-cli` option) for regression checks.

### 3.2 Design Tokens, Dual Themes & Visual Polish
- Migrate raw Tailwind `slate-*` / `sky-*` styling and the hardcoded `<html class="dark">` setup to semantic CSS tokens (e.g., canvas, surface, border, text, muted, accent, status).
- Implement **Dark and Light modes** with a restrained, low-saturation cartographic palette so UI chrome stands out cleanly without fighting high-saturation map LUTs (e.g., warm paper/stone light mode and deep abyssal charcoal dark mode with a muted compass/teal accent).
- Expand Playwright visual verification (`ui/tests/visual/`) beyond the single end-to-end spec to cover key states (3D globe, overlays, climograph, and both themes).

### 3.3 Desktop UX & Hardening
- Add **unsaved-changes guards** before window close (`onCloseRequested` / `beforeunload`) and before replacing the current world via New or Open when `projectDirty` is true.
- Register **`.aether` file association** in `src-tauri/tauri.conf.json` and handle OS "open with" / double-click launch arguments in `src-tauri/src/lib.rs`.
- Tighten Tauri **Content Security Policy** (replacing `"csp": null` in `src-tauri/tauri.conf.json`) and verify desktop IPC/WebGL2 behavior under it.

### 3.4 Versioning, Cross-Platform Packaging & GitHub Releases
- **Versioning (`0.x.y` pre-1.0) & release prep:**
  - Keep `Cargo.toml` (`[workspace.package] version`) as the canonical SemVer version (`CLIMATE_ENGINE_25D_VERSION` derives from `env!("CARGO_PKG_VERSION")`; keep `AETHER_PROJECT_SCHEMA_VERSION` independent for save-format compatibility).
  - Omit `version` from `src-tauri/tauri.conf.json` (Tauri inherits it from `src-tauri/Cargo.toml`) and `ui/package.json`, so there is nothing to keep in sync.
  - Add a `just release <X.Y.Z>` recipe to bump the version (+ `Cargo.lock`), roll `[Unreleased]` → `[X.Y.Z]` in `CHANGELOG.md`, commit, and tag `v<X.Y.Z>` on `main` (keep non-release milestone tags like `phase-1-climate-frozen` distinct from `v*` release tags).
- Enable `bundle.active` in `src-tauri/tauri.conf.json`, generate full platform icon sets (`.icns`, `.ico`, multi-size PNGs), and populate bundle metadata (category, license, copyright, description).
- Configure installers:
  - **macOS (Apple Silicon only):** `.dmg`, ad-hoc signed
  - **Windows:** `.msi` / NSIS `.exe`
  - **Linux:** `.AppImage`, `.deb`, and `.rpm` (confirm `rpmbuild` availability in CI)
- Add a tag-triggered (`v*`) GitHub Actions release workflow that verifies the tag is on `main` and matches `Cargo.toml`, runs the full CI suite, builds cross-platform installers, and publishes a GitHub Release with notes from `CHANGELOG.md` (with clear macOS Gatekeeper / Windows SmartScreen notes; Developer ID / Windows code signing, notarization, and auto-updater are deferred post-Phase 3). A manual run of the same workflow is a dry run that never publishes; see [`RELEASING.md`](RELEASING.md).

### Phase 3 Release Gate
- [x] `4096×2048` profile recorded with no OOM/hang and `MAX_TEXTURE_SIZE` guard verified.
- [x] Semantic tokens + dark/light themes visually verified in Playwright and desktop builds.
- [x] Unsaved-changes guard, `.aether` file association, and tightened CSP verified.
- [x] `just release <X.Y.Z>` and CI tag/version check verified; `v*` workflow publishes downloadable installers for macOS, Windows, and Linux (`.AppImage`, `.deb`, `.rpm`).
- [x] Manual smoke test passed on **macOS, Windows, and Fedora Linux** (install/launch, open `.aether`, sculpt, simulate, export, theme toggle).

---

## Post-MVP Horizon (Aspirational — Out of Scope for Phases 1–3)

Long-term directions to guide architectural boundaries without expanding MVP scope. None of these are commitments; they are ordered by priority once the Phase 2–3 editor has shipped.

### Near-Term Post-MVP (First Extensions)

**Completed post-MVP:**
- **Hydraulic & Thermal Erosion:** Multi-threaded global erosion passes and interactive erosion brush (`crates/engine/src/erosion/`) carving dendritic valleys, talus slopes, and alluvial fans into the edit heightfield.
- **Continuous Coastal Blending & Stage 4 Simplification:** Fractional coastal land/ocean blending (`f_land ∈ [0, 1]`) on the sim grid, procedural idealized physics benchmarks (`crates/engine/tests/synthetic_physics.rs`), and Stage 4 moisture ablation/simplification.
- **Lake–Climate Feedback:** Emergent lakes feed back into Stages 3 and 4 once, through area-weighted sim-grid lake cover with evaporation capped by hydrology (`crates/engine/src/coupled.rs`), so inland seas moderate and moisten their surroundings.
- **Lake Outlet Incision:** Overflowing lakes cut down their outlets in the routing surface (`crates/engine/src/hydrology/outlets.rs`), removing most of the oversized lakes that coarse or noisy terrain used to hold.

**Up next:**
- **Edit-Grid Lake-Effect Plume:** Fast upwind plume for lake-effect precipitation and shore thermal moderation narrower than a sim cell, on top of the sim-grid lake feedback. Only worth adding if the coupled atlases show shores that need it.
- **A/B Planetary Preset Comparison Split-View:** Side-by-side or wipe comparison between two climate parameter sets or simulation snapshots inside the editor canvas.
- **Glaciation & Paleoclimate Coupling:** Dynamic continental ice sheets (updating effective elevation and surface albedo), degree-day seasonal snowpack (feeding spring snowmelt carryover into Stage 4 evapotranspiration and winter snow-albedo cooling into Stage 3), and meltwater-driven spring flood pulses in hydrology.
- **2.5D Climate Refinements (In-Engine Extensions):** Modular extensions that keep the current steady-state 2.5D PDE architecture and sub-second runtime intact: anisotropic storm-track diffusivity (`K_x` vs. `K_y` on the existing 5-point spherical stencil) and an optional geometry-driven ocean overturning heat-transport proxy in Stage 1 for stronger poleward basin warmth.
- **GPU Compute (`wgpu`) Live Mode:** Accelerate the 2.5D PDEs and edit-grid downscaling on GPU for near-instant (`<300 ms`) live climate previews while sculpting or real-time `360×180` simulation grids.
- **Regional Zoom-In Maps (Multi-Scale Worldbuilding):** Select a kingdom-sized crop on the globe and generate a high-resolution local map (`~100 m – 1 km/pixel`) inheriting boundary winds, climate, and incoming river discharge from the global simulation.
- **Game Engine & GIS Export Presets:** Building on the Phase 2.4 engine-agnostic Game Data Bundle, add turnkey 3D terrain presets (tiled heightmaps, channel-packed biome splatmaps, and river flowmaps/splines for **Unreal, Unity, and Godot**) plus **GeoTIFF / GeoJSON / SVG** for QGIS, Illustrator, and Wonderdraft.

### Mid-Term Horizon (Expanded Genesis, Exotic Physics & Artistic Control)
- **Terrain Genesis & Geology:**
  - *Interactive Plate Tectonics:* Sketch tectonic plates and velocity vectors to derive subduction trenches, orogenic mountain belts, volcanic island arcs, rift valleys, and continental shelves.
  - *Soil, Bedrock & Resource Hints:* Derive soil fertility, volcanic/sedimentary geology, and natural resource zones from elevation, tectonics, rivers, and climate.
- **Exotic Worlds & Alternative Physics Backends:**
  - *Next-Gen 2.5D+ Climate Backend:* Plug a deeper intermediate-complexity backend behind `SimClimate` (ideally paired with `wgpu` acceleration, still deterministic and far below full 3D GCM cost) addressing structural limits of the 1-level monthly solver: (a) a 2-level baroclinic atmosphere with stationary planetary waves to split subtropical highs into oceanic cells (feeding humid subtropical east coasts) and separate shallow desert summer heat lows from deep moist monsoons, (b) 2-layer QTCM-style moisture & saturation-threshold convection, and (c) coupled surface energy balance with cloud albedo and evaporative cooling.
  - *Exoplanet / Alien World Engine:* Plug an alternative backend behind the `SimClimate` contract supporting custom planetary radius, gravity, rotation rate, **retrograde spin**, high obliquity (`> 45°`), and **tidally locked ("eyeball") worlds**.
- **Worldbuilding & Artistic Control:**
  - *Artistic Climate & Biome Override Layers:* Non-destructive paintable bias/override masks (e.g., magical deserts, eternal winter, custom rain belts) layered cleanly over the pure-physics baseline.
  - *Cartographic & Natural-Color Rendering Modes:* Orbital satellite view (animated seasonal greening, snowline, sea ice), parchment/fantasy inked coastlines, relief hatching, and topographic contours.

### Long-Term Horizon (Mature Ecosystem & Emergent World Layers)
- **Emergent "Living World" Overlays:**
  - *Wind- & Current-Assisted Maritime Trade Routes:* A* pathfinding weighted by simulated seasonal surface winds and ocean currents to reveal realistic Age-of-Sail shipping lanes, choked straits, and natural harbors.
  - *Weather Hazards & Suitability Maps:* Tropical cyclone genesis/track corridors (from SST, Coriolis, and trade winds), agricultural suitability, floodplains, and wildfire-prone belts.
  - *Lightweight Lore & Annotation Layer:* Pins, region/river labels, borders, and travel-time calculators (foot, horse, sail) driven by elevation, biomes, and winds.
- **Creator, RPG & Game-Dev Ecosystem:**
  - *Shareable Interactive Web Atlas:* Export a self-contained static HTML/WebGL globe + climograph viewer for players and readers.
  - *CLI World Explorer (`aether-cli explore`):* Batch procedural seed sweeps with physical filters (e.g., land fraction, inland seas, monsoon strength) to audition worlds before sculpting.
