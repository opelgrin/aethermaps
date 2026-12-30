# Changelog

All notable changes to AetherMaps are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Regional Maps (Beta):** Turn part of the world into a detailed map of its own with the new **Regional map** tool (`R`). Draw a frame on the 2D map or the globe, or click to place one, then move and resize it. Regions measure `20` to `2000 km` a side, with cells of `100 m` to `1 km`. The new map keeps the coasts, mountains, main rivers, and climate of the world and adds local relief, tributaries, lakes, salt pans, and marshes. Look at its terrain, rivers, climate, and biomes, zoom in, and click any place for its climate over the year. Regional maps need a simulated world. They are not saved with the project yet, and one is kept at a time.

### Changed
- **Views:** Bookmarks of the map are now called views, to tell them from regional maps. Saved ones stay as they are.

### Fixed
- **Rain at Coasts behind Mountains:** The dry side of a mountain range now continues over the sea and fades out there. Before, rain could jump to several times as much from the last land cell to the first sea cell.

## [0.6.0] - 2026-12-30

### Added
- **Plate Editor (Beta):** Worlds built from plates have a new **Edit Plates** tool (`T`) that works on the 2D map and the 3D globe. Drag arrows to change where plates head and how fast, move and turn continents, and add, move, resize, or remove ocean plates, with a live preview. Split a plate by drawing a line across it (`S`), continent and all, and pull the halves apart to open a new sea between matching coasts, or join neighbours into one plate (`J`). Paint continents (`C`) with a wide brush: pick a kind of land (mixed, ancient shield, plains, old mountains, highland, or inland basin) and a width, then paint where the land goes, or click for a round continent. You paint about how much land there is and where, and natural coasts form while you paint. Further strokes extend a continent into any shape. Remove continents to leave open ocean. Click a boundary to read what happens there. **Build terrain** then makes new mountains, coasts, and islands from the edited plates, in a single step you can undo.
- **Plates from Scratch (Beta):** A new **Blank Ocean** world now starts as a single plate of ocean floor. Open **Edit Plates** to split it or add plates of any size, paint continents, set everything moving, and build the terrain. Blank worlds can still be sculpted with brushes as before.
- **Brushes on the Globe:** All terrain brushes now also work on the 3D globe, so you can sculpt across the poles and the date line. Turn the globe with right-drag, by holding `Space`, or by dragging beside it. The brush outline now shows its true reach on the ground, also near the poles of the 2D map.
- **Plates in Project Files:** `.aether` files now keep the plates a world was built from. Projects saved by earlier versions still open, but their plates cannot be edited.

### Changed
- **Consistent Tool Controls:** The brush bar now shows the full width of a brush, like the continent brush, instead of its radius; brushes themselves work as before. Pressing the key of a brush again, or clicking its button again, puts it down. In tight windows the bar gets more compact or wraps instead of hiding controls.
- **Volcanic Islands:** Each volcano of an island arc now depends only on its own stretch of boundary, so that editing one plate leaves the islands of all others alone. The same seed gives slightly different islands than in v0.5.0.

### Fixed
- **Gaps in Quick Strokes:** Fast brush strokes no longer break up into dots. A stroke now has the same strength however fast it is drawn.
- **Keyboard Shortcuts on Linux & Windows:** Menus, tooltips, and the shortcuts window now show `Ctrl` shortcuts instead of macOS `⌘` symbols, including `Ctrl+Y` for redo on Windows.

## [0.5.0] - 2026-12-26

### Added
- **Plate Tectonic Worlds (Beta):** New Project can build a planet from moving plates. Pick a stage of plate motion (Earth-like, Assembled, Breaking Up, Dispersed, Colliding, or Oceanic), adjust oceans, continents, activity, coasts, shelves, and globe orientation, and watch land, geological provinces, and plates in a live preview. The finished world has mountains, plateaus, worn ranges, river valleys, and ocean ridges and trenches, and shows the same continents at every resolution.
- **Progress & Cancel for New Worlds:** Creating a world shows its progress and can be cancelled. The open project stays untouched until the new world is ready.

### Fixed
- **Simple Worlds at Fine Simulation Grids:** Worlds with a single simple continent no longer fail to simulate with an ocean "did not converge" error at `360×180` and finer. The ocean current step is also faster on every world.
- **Extreme Mountain Rainfall:** Windward slopes no longer count the same slope several times, which gave some ranges two to three times too much rain. Land gets slightly less rain overall, and results depend less on the simulation resolution.

## [0.4.0] - 2026-12-23

### Added
- **Lake–Climate Feedback:** Lakes and inland seas now moderate nearby summers and winters, freeze over in cold climates, and add rainfall around them.

### Changed
- **Fewer Oversized Lakes:** Overflowing lakes now cut down their outlets, so terrain pits that a river would have drained become river valleys instead of large lakes. Closed salt lakes and basins deeper than their surroundings remain. Your terrain is not modified.
- **Simulation Time:** Worlds with lakes take longer to simulate because of the two lake changes above: about 1.6–1.9× at the default resolution and 2.6–2.9× at `4096×2048` (still under 2 s on a modern laptop).

### Fixed
- **Temperature over Lakes:** Temperature and rainfall over a lake are now computed at its water surface instead of the submerged terrain.
- **Rivers Below Large Lakes:** Overflowing lakes now lose their full open-water evaporation at their outlets. Previously each lake cell could only evaporate the water routed through it, so rivers leaving large lakes ran too high.
- **Deep Lake Evaporation:** Lake evaporation now uses the temperature at the water surface instead of the (lower, warmer) lake bed, which overstated evaporation from deep basins.

## [0.3.0] - 2026-12-23

### Added
- **Preferences Dialog & Simplified Top Bar:** Consolidated editor settings into a tabbed **Preferences** dialog (`Ctrl+,` / `Cmd+,` and the native app/Edit menu) covering **General** (welcome screen on startup, remembering and resetting panel width), **Appearance** (theme, units), and **Rendering** (quality presets, adaptive quality, classification boundaries, and a collapsible *Graphics information* summary).
- **Adaptive Rendering Quality & Supersampling:** Added display-aware rendering quality presets (`Auto`, `Performance`, `Balanced`, `High`) and **Adaptive quality** to pause extra supersampling and simplify Cartographic smoothing during navigation, sculpting, and timeline playback.
- **Cartographic Classification Boundaries:** Added a **Scientific** vs **Cartographic** mode for biome and Köppen maps to smooth boundaries in the editor preview while keeping the inspector and exports on the original grid cells.

### Changed
- **Higher-Quality Map Rendering:** Traced and antialiased actual sea-level crossings in the shared WebGL2 shader, and filtered continuous map textures and hillshading at the visible pixel scale using float mipmaps (with a shader fallback when hardware float filtering is unavailable).
- **Faster Cartographic Navigation:** Added uniform-neighborhood detection, adaptive smoothing, and coalesced redraws for smoother panning and zooming on biome and Köppen maps.

## [0.2.0] - 2026-12-23

### Added
- **Hydraulic & Thermal Erosion:** Multi-threaded global erosion passes and interactive **Erode** sculpting brush (hydraulic, thermal, or combined mode with single-step undo, progress reporting, and custom UI icons) to carve realistic valleys, ridges, and talus slopes.
- **Idealized Synthetic Physics Benchmark Suite:** Added procedural zero-fixture tests (`crates/engine/tests/synthetic_physics.rs`) covering aqua-planet symmetry, flat-slab continental regimes, single-ridge rain shadows, resolution invariance, and closed-basin lake/runoff conservation, plus universal land/ocean precipitation reporting in `aether-cli validate`.
- **Documented Simulation Limits:** Added a plain-language *Current Simulation Limits* section to `README.md` and expanded `docs/ARCHITECTURE.md` scope boundaries.

### Changed
- **Stage 4 Moisture Physics Overhaul & Speedup:** Simplified synoptic moisture transport by removing redundant divergence-suppression, subpolar-cap, mid-latitude heuristic, dead coarse-lee, and Pass 2 soil-carryover passes, unifying overlapping latitude regimes, and introducing smooth fractional coastal land/ocean blending (`f_land ∈ [0, 1]`). Stage 4 moisture runs ~30% faster while sharpening subtropical deserts, Mediterranean regimes, and cold-interior aridity, with `< 0.5%` global precipitation drift between `180×90` and `360×180`.
- **Rust Workspace Maintainability:** Split large modules (`moisture/`, `erosion/`, `world_state/`), extracted shared `math` and `water_balance` modules, decomposed all oversized functions, and enabled `clippy::too_many_lines` workspace-wide in CI.
- **Release Pipeline & macOS Signing:** Gated GitHub Releases on full CI + installer verification, added workflow dry runs, ad-hoc signed macOS Apple Silicon builds (still unnotarized, so macOS prompts once in *Privacy & Security*), and clarified that Intel Macs are not officially supported.

### Fixed
- Fixed sim-grid elevation downsampling so mostly-land coastal and island cells (`>= 50%` land area) are no longer drowned into sea by adjacent deep bathymetry.
- Rebalanced high-latitude ocean SST equilibrium to sustain realistic seasonal sea-ice cover in both hemispheres.
- Eliminated calm-ITCZ wind-reversal cliffs and narrow-ridge discrete-ray echo stripes in Smith–Barstad edit-grid orographic downscaling, and fixed land/ocean recycling inflation across coastlines.

## [0.1.0] - 2026-12-22

Phase 2 (interactive desktop & web editor) is merged on `main`; Phase 3 (4K profiling, design tokens & light/dark themes, hardening, and cross-platform packaging) is next.

### Added
- **Tauri v2 desktop shell (`src-tauri/`) & React/WebGL2 frontend (`ui/`):**
  - Dual `EngineBridge` abstraction: `TauriBridge` for native desktop IPC and `HttpDevBridge` backed by `aether-cli serve-dev` for browser dev and Playwright visual tests.
  - Platform-native menus with accelerators and text-field Undo/Redo forwarding.
  - Welcome screen with recent projects and auto-simulated sample worlds.
- **WebGL2 rendering pipeline:**
  - Seamless-wrap 2D equirectangular canvas with pan/zoom, GPU hillshading, bathymetry tinting, `0 m` coastline contour, and LUT colorscale rendering.
  - Read-only 3D globe preview toggle sharing the same GPU textures.
  - Overlays for river polylines (log-discharge width), lakes, wind and ocean current streamlines, and elevation isolines.
- **Terrain creation & sculpting:**
  - New World modal (Blank Ocean, procedural FBM + ridged seed at selectable `1024×512` / `2048×1024` / `4096×2048`, and 8/16-bit PNG heightmap import with sea-level calibration).
  - 6 sculpting brushes (`Raise`, `Lower`, `Set Altitude`, `Flatten`, `Smooth`, `Mountain Ridge`) with radius/strength/falloff, land/ocean lock, dirty-rect texture updates, and Undo/Redo.
- **Simulation, inspection & layout:**
  - Async, cancellable simulation worker with stage progress reporting and selectable sim-grid resolution.
  - Floating studio layout with collapsible/resizable panels, Zen mode, variable switcher, 12-month timeline scrubber, 4 bounded planetary sliders, viewport bookmarks, hover telemetry, click-to-pin interactive climograph, and keyboard shortcuts (`?` guide).
- **Persistence & exports:**
  - `.aether` project save/load (compressed heightfield, parameters, bookmarks, engine metadata).
  - Shared Creator & Game-Dev Export Pack in `crates/engine` (exposed via both Export modal and `aether-cli export`): visual PNG renders, 16-bit heightmaps, categorical masks, and self-describing static + 12-month Game Data Bundles.
- **Engineering & CI infrastructure:**
  - Single-source engine palette (`crates/engine/src/palette.rs`) generating `ui/src/lib/palette.generated.ts` via `aether-cli palette-ts`.
  - Shared `WorldSession` across desktop and `serve-dev` shells.
  - Typed `{ code, message }` error contract across engine, shell, and UI boundaries.
  - Split CI jobs for engine/CLI (release tests + validation artifact upload), desktop shell, and UI.
  - `README.md` and `CHANGELOG.md`, plus expanded Phase 3 plan in `docs/ROADMAP.md`.

### Changed
- "Procedural Seed" and the Custom Generator now share one terrain pipeline, with new defaults (60% ocean, larger continents, gentler coastlines). A given seed produces different terrain than before; saved `.aether` projects are unaffected.
- Removed the sharp, stepped air-temperature edge along the sea-ice boundary: sea-ice cover is now gradual, and near-surface air mixes over the ocean instead of being pinned to the surface below it. Re-simulated worlds shift slightly near cold coasts.
- Eliminated high-res `±26°` / `±38°` precipitation banding using smooth transitions.
- Optimized WebGL2 rendering (uniform caching, `OES_texture_float_linear`, binary PNG IPC, zero-reflow reticle) and engine export/render parallelization.
- Reused streamed monthly downscales for layer caches and exports while bounding monthly LRU caches above `1024×512` to avoid 2K/4K memory explosions.

### Fixed
- Race conditions across parameters, brushes, and sessions; param-clobber and layer-size bugs.
- Text-field clipboard/undo handling on macOS desktop builds.
- Import and project bounds validation hardening.
- Unified sea-ice threshold and shader ocean tint generation from the engine palette.

## [phase-1-climate-frozen] - 2026-12-20

Milestone tag freezing the pure-Rust 2.5D climate, hydrology, and biome engine after passing the Phase 1 Macro-Plausibility Gate (PR #2).

### Added
- **Stage 1 — Ocean gyres & monthly SST:** Spherical barotropic vorticity solver, western boundary intensification, surface currents, and monthly steady-state SST advection-diffusion-restoring with sea-ice freezing floor.
- **Stage 2 — Seasonal surface pressure & winds:** Migrating zonal pressure belts, land-sea thermal anomalies, and algebraic Coriolis + Ekman wind balance.
- **Stage 3 — Seasonal surface temperature:** Radiative equilibrium land temperature, maritime advection-diffusion solve, and `-6.5 °C/km` lapse-rate downscaling.
- **Stage 4 — Moisture & orographic precipitation:** Clausius-Clapeyron evaporation, baroclinic storm-track eddy diffusivity, ITCZ uplift, subtropical suppression, land recycling, coarse elevation depletion, and high-res Smith–Barstad orographic downscaling.
- **Stage 5 — Hydrology, lakes & classification:** Monthly soil moisture bucket, Priority-Flood depression filling, spherical D8 flow routing, emergent endorheic lakes, river discharge, 30-class Köppen-Geiger, 14 simplified zones, and 14 ecological biomes.
- **Performance & validation:** Fused streaming edit-grid pass (`edit_products.rs`), per-stage timing reporting, Earth macro-landmark & SST checks, and 3 visually validated synthetic fantasy worlds (`supercontinent`, `archipelago`, `cordillera`).

## [Phase 0] - Foundation

Initial workspace skeleton and agent tooling foundation (PR #1).

### Added
- Cargo workspace with `crates/engine` (`aether-engine`) and `crates/cli` (`aether-cli`).
- Core universal row-major `Grid<T>`, `PlanetParams`, `WorldElevation`, deterministic procedural terrain generators, and 3 synthetic fantasy test worlds.
- Earth fixture loader (`fixtures/`) and 2×3 PNG/JSON visual atlas renderer with `aether-cli validate` and `aether-cli diff`.
