# Changelog

All notable changes to AetherMaps are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Cities and Realms:** Generate cities, roads, river and sea routes, provinces, and realms for a simulated world with the **Realms** tool (`K`), all with names. Choose population, travel time between cities, wilderness, number of realms, and seed, and cancel or update a map at any time. Click a city, province, or realm to see its facts, neighbours, and climate. New **Realms** and **Population** layers, plus **Borders**, **Routes**, **Cities**, and **Names** overlays that go over any layer, on the 2D map and the 3D globe. The map is saved with the project and marked outdated when the world changes.
- **Regional Maps:** Turn any part of a simulated world into a detailed local map with **New Regional Map** (`R`), featuring local relief, rivers, lakes, marshes, dry pans, climate, and biomes. Choose a detail tier (`Draft`, `Standard`, or `Detailed`) and keep multiple saved regions per project, marked outdated when their underlying world area changes.
- **Regional Map Exports:** Export an open regional map as a visual PNG (or 12-month sequence), 16-bit heightmap, categorical masks, or game data bundle with projection, center, and cell-size metadata.
- **Regions in Project Files:** `.aether` files now save regional maps alongside their world. Earlier projects still open normally, and older versions skip the new region entries.

### Changed
- **Views:** Map bookmarks are now called views.
- **Rivers in Frozen Land:** Rivers now start where the land thaws. They are no longer shown where even the warmest month is below freezing, on maps and in exports.
- **World-Map River Width:** Widest rivers on the world map are drawn narrower for cleaner proportions.

### Fixed
- **Rivers on the Globe:** Rivers no longer drift away from the terrain when seen from the side.
- **Rain at Coasts behind Mountains:** Rain shadows now continue over the sea instead of ending abruptly at the coast, slightly shifting nearby coastal rainfall.

## [0.6.0] - 2026-12-30

### Added
- **Plate Editor (Beta):** Edit plate-built worlds on the 2D map or 3D globe with **Edit Plates** (`T`). Adjust plate motion, edit ocean plates, split (`S`) or join (`J`) plates, paint or remove continents (`C`, with terrain types), inspect boundaries, and rebuild terrain in one undoable step.
- **Plates from Scratch (Beta):** **Blank Ocean** worlds now start as a single ocean plate you can split, populate, and rebuild in **Edit Plates**, or sculpt with brushes as before.
- **Brushes on the Globe:** All terrain brushes now work on the 3D globe, including across the poles and date line. Turn the globe with right-drag, `Space`, or dragging outside it; the brush outline now shows true ground size, including near the poles in 2D.
- **Plates in Project Files:** `.aether` files now store plate data. Older projects still open, but their plates cannot be edited.

### Changed
- **Brush Bar & Controls:** Brush size now displays diameter instead of radius, without changing brush behavior. Clicking an active tool or pressing its key again deselects it, and narrow windows wrap or compact the bar instead of clipping controls.
- **Volcanic Islands:** Each volcano now depends only on its own boundary segment, so editing one plate leaves other plates' islands unchanged. Existing seeds produce slightly different islands than in v0.5.0.

### Fixed
- **Gaps in Quick Strokes:** Fast brush strokes stay continuous with consistent strength regardless of drawing speed.
- **Keyboard Shortcuts on Linux & Windows:** Menus, tooltips, and the shortcuts window now show `Ctrl` instead of `⌘`, including `Ctrl+Y` for redo on Windows.

## [0.5.0] - 2026-12-26

### Added
- **Plate Tectonic Worlds (Beta):** New Project can generate worlds from moving plates with selectable tectonic stages (Earth-like, Assembled, Breaking Up, Dispersed, Colliding, or Oceanic), adjustable parameters, and a live preview. Continents remain consistent across resolutions.
- **Progress & Cancel for New Worlds:** World creation now shows progress and can be cancelled without affecting the open project.

### Fixed
- **Simple Worlds at Fine Grids:** Worlds with a single simple continent no longer fail with an ocean convergence error at `360×180` and finer. The ocean current step is also faster on all worlds.
- **Extreme Mountain Rainfall:** Fixed windward slopes being counted multiple times, which caused 2–3× too much rain. Land now receives slightly less rain overall and varies less with simulation resolution.

## [0.4.0] - 2026-12-23

### Added
- **Lake–Climate Feedback:** Lakes and inland seas now moderate nearby seasonal temperatures, freeze in cold climates, and add surrounding rainfall.

### Changed
- **Fewer Oversized Lakes:** Overflowing lakes now carve down their outlets, turning shallow pits into river valleys while keeping closed salt lakes and deep basins. Your sculpted terrain is unchanged.
- **Simulation Time:** Worlds with lakes take longer to simulate (~1.6–1.9× at default resolution; ~2.6–2.9× at `4096×2048`, still under 2 s on a modern laptop).

### Fixed
- **Temperature over Lakes:** Temperature and rainfall over lakes now use the water-surface elevation instead of the submerged bed.
- **Rivers Below Large Lakes:** Overflowing lakes now lose their full open-water evaporation before draining, fixing inflated downstream river flow.
- **Deep Lake Evaporation:** Lake evaporation now uses water-surface temperature instead of the warmer lake bed.

## [0.3.0] - 2026-12-23

### Added
- **Preferences Dialog:** Consolidated editor settings into a tabbed **Preferences** dialog (`Ctrl+,` / `Cmd+,`) covering General, Appearance (theme, units), and Rendering (including a graphics info summary).
- **Adaptive Quality & Supersampling:** Added display-aware quality presets (`Auto`, `Performance`, `Balanced`, `High`) and an adaptive mode that lowers rendering cost during panning, sculpting, and playback.
- **Cartographic Map Boundaries:** Added a **Cartographic** mode alongside **Scientific** to smooth biome and Köppen boundaries in the viewport without changing inspector readings or exports.

### Changed
- **Sharper Map Rendering:** Coastlines now antialias at the actual sea-level crossing, and continuous maps and hillshading filter at the visible pixel scale using float mipmaps (with a shader fallback).
- **Faster Cartographic Navigation:** Smoother panning and zooming on biome and Köppen maps via reduced redundant smoothing and coalesced redraws.

## [0.2.0] - 2026-12-23

### Added
- **Hydraulic & Thermal Erosion:** Multi-threaded global erosion and an **Erode** sculpting brush (hydraulic, thermal, or combined) with single-step undo and progress reporting.
- **Synthetic Physics Benchmarks:** Added procedural test worlds (`crates/engine/tests/synthetic_physics.rs`) covering symmetry, continents, rain shadows, resolution invariance, and lake conservation, plus land/ocean precipitation metrics in `aether-cli validate`.
- **Documented Simulation Limits:** Added a plain-language *Current Simulation Limits* section to `README.md` and expanded scope boundaries in `docs/ARCHITECTURE.md`.

### Changed
- **Moisture Physics & Speedup:** Simplified synoptic moisture transport with smoother coastal land/ocean blending. Runs ~30% faster with sharper subtropical deserts, Mediterranean zones, and cold-interior aridity, and `< 0.5%` global precipitation drift between `180×90` and `360×180`.
- **Release Pipeline & macOS Builds:** GitHub Releases now require full CI and installer checks, with dry-run support. macOS Apple Silicon builds are ad-hoc signed (still unnotarized, requiring one-time approval in *Privacy & Security*); Intel Macs are not officially supported.

### Fixed
- **Coastal Downsampling:** Mostly-land coastal and island cells (`>= 50%` land) are no longer drowned when downsampling to the simulation grid.
- **Seasonal Sea Ice:** Rebalanced high-latitude ocean temperatures to sustain seasonal sea ice in both hemispheres.
- **Orographic Rainfall Artifacts:** Fixed calm-ITCZ wind-reversal cliffs, narrow-ridge striping in high-res orographic downscaling, and inflated coastal moisture recycling.

## [0.1.0] - 2026-12-22

First release of the interactive desktop editor.

### Added
- **Desktop App & WebGL2 Map:** Tauri v2 desktop editor with native menus, welcome screen, recent projects, and sample worlds. Features a seamless-wrap 2D map with hillshading, bathymetry, coastlines, a read-only 3D globe preview, and overlays for rivers, lakes, wind/current streamlines, and isolines.
- **World Creation & Sculpting:** Create blank oceans, procedural worlds (`1024×512` to `4096×2048`), or import 8/16-bit PNG heightmaps. Includes six sculpting brushes (`Raise`, `Lower`, `Set Altitude`, `Flatten`, `Smooth`, `Mountain Ridge`) with falloff, land/ocean lock, and undo/redo.
- **Simulation & Studio UI:** Async, cancellable simulation with stage progress and selectable resolution. Includes collapsible panels, Zen mode, variable switcher, 12-month timeline, four planetary sliders, viewport bookmarks, hover readouts, pinned climograph, and a shortcuts guide (`?`).
- **Projects & Exports:** Save and load `.aether` projects. Export visual PNGs, 16-bit heightmaps, categorical masks, and static or 12-month data bundles from the Export modal or `aether-cli export`.

### Changed
- **Unified Procedural Terrain:** **Procedural Seed** and the Custom Generator now share one pipeline with new defaults (60% ocean, larger continents, gentler coastlines). Existing seeds produce different terrain; saved `.aether` projects are unaffected.
- **Smoother Sea-Ice Edges:** Sea-ice cover is now gradual rather than stepped, slightly shifting re-simulated temperatures near cold coasts.
- **Precipitation Transitions:** Removed high-res `±26°` and `±38°` precipitation banding.
- **Performance & Memory:** Faster WebGL2 rendering and parallel exports, plus bounded monthly caches above `1024×512`.

### Fixed
- **Editor Stability:** Fixed parameter, brush, and session race conditions, layer-size bugs, and missing import/project bounds checks.
- **macOS Text Editing:** Fixed clipboard and undo/redo handling inside text fields.
- **Consistent Ocean Colors:** Unified the sea-ice threshold and shader ocean tint with the engine palette.

## [phase-1-climate-frozen] - 2026-12-20

Milestone tag freezing the pure-Rust 2.5D climate, hydrology, and biome engine (PR #2).

### Added
- **Ocean Gyres & SST (Stage 1):** Spherical barotropic circulation, western boundary currents, and monthly SST with sea-ice freezing floor.
- **Pressure & Winds (Stage 2):** Seasonal zonal pressure belts, land–sea thermal anomalies, and Coriolis + Ekman surface winds.
- **Surface Temperature (Stage 3):** Radiative land equilibrium, maritime advection–diffusion, and `-6.5 °C/km` lapse-rate downscaling.
- **Moisture & Precipitation (Stage 4):** Evaporation, storm-track transport, ITCZ uplift, subtropical suppression, land recycling, and high-res orographic downscaling.
- **Hydrology & Classification (Stage 5):** Monthly soil-moisture bucket, depression filling, spherical D8 flow routing, emergent lakes, rivers, 30-class Köppen–Geiger, 14 climate zones, and 14 biomes.
- **Validation & Performance:** Fused edit-grid output pass, per-stage timing, Earth macro checks, and three synthetic fantasy worlds (`supercontinent`, `archipelago`, `cordillera`).

## [Phase 0] - Foundation

Initial workspace skeleton and agent tooling (PR #1).

### Added
- **Workspace & Core Types:** `crates/engine` and `crates/cli` with row-major `Grid<T>`, `PlanetParams`, `WorldElevation`, procedural terrain generators, and three synthetic fantasy worlds.
- **Validation Tooling:** Earth fixture loader (`fixtures/`) and 2×3 PNG/JSON atlas renderer via `aether-cli validate` and `aether-cli diff`.
