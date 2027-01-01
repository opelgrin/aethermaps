<div align="center">

<img src="src-tauri/icons/icon.svg" alt="AetherMaps logo" width="128" height="128">

# AetherMaps

**An interactive, physically grounded worldbuilding map editor for RPG campaigns, video games, and fiction.**

[![Latest release](https://img.shields.io/github/v/release/opelgrin/aethermaps)](https://github.com/opelgrin/aethermaps/releases/latest)
[![CI](https://github.com/opelgrin/aethermaps/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/opelgrin/aethermaps/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

[Download](#download) · [Docs](#documentation--roadmap) · [Changelog](CHANGELOG.md)

</div>

Sculpt continents and mountain chains directly on a seamless-wrap world map, tweak four planetary knobs, and let a fast pure-Rust 2.5D physics engine derive **ocean currents, seasonal winds, monthly temperatures, precipitation, rivers, endorheic lakes, biomes, and Köppen-Geiger climates** in seconds.

![AetherMaps 2D editor showing simulated biomes, rivers, wind and ocean current streamlines, and a pinned annual climograph](docs/images/hero-biomes.webp)

| 3D Globe Preview | Seasonal Temperature, Winds & Planetary Knobs |
|---|---|
| ![AetherMaps 3D globe preview with biomes, rivers, and streamlines](docs/images/3d-globe.webp) | ![AetherMaps July temperature layer with wind and current overlays and planetary knob sliders](docs/images/temperature-winds.webp) |

## Download

AetherMaps is an actively developed **pre-1.0** desktop app for macOS, Windows, and Linux.

Download the latest installer from [GitHub Releases](https://github.com/opelgrin/aethermaps/releases):

| Platform | Installer Formats |
|---|---|
| **macOS** (Apple Silicon) | `.dmg` |
| **Windows** (x64) | `.msi`, `.exe` (NSIS) |
| **Linux** (x86_64) | `.AppImage`, `.deb`, `.rpm` |

> **Intel Macs** are not officially supported or tested, but you can try [building from source](#building-from-source).

> **First launch:** Pre-1.0 installers are not signed with a verified developer certificate, so your system may block them once.
> - **macOS:** Try to open the app, then go to *System Settings → Privacy & Security* and click **Open Anyway**.
> - **Windows:** If SmartScreen warns, click **More info → Run anyway**.

If no release is posted yet for your platform, see [Building from Source](#building-from-source) below.

## What You Can Do

- **Sculpt & generate worlds**
  - Start from a blank ocean, a plate-tectonic world (beta), a procedural FBM/ridged world generator (`1024×512`, `2048×1024`, or `4096×2048`), or import an 8/16-bit PNG heightmap with sea-level calibration.
  - Edit the plates of a plate-tectonic world, or lay out your own on a blank ocean, on the map or the globe: steer them, paint, move, or remove continents, split or join plates, add ocean plates, and rebuild the terrain from them (beta).
  - Shape terrain on the map or the globe with 6 brushes (`Raise`, `Lower`, `Set Altitude`, `Flatten`, `Smooth`, `Mountain Ridge`), land/ocean lock, seamless horizontal wrapping, and Undo/Redo.
- **Simulate a living climate**
  - Adjust four bounded planetary knobs — global temperature offset, axial tilt, sea-level offset, and moisture factor — and re-simulate on a fast background worker thread with selectable simulation resolution.
  - Scrub through all 12 months to watch seasonal winds, temperatures, precipitation, soil moisture, runoff, and sea ice shift across your map.
- **Zoom into regional maps**
  - Select any part of a simulated world with **New Regional Map** (`R`) to generate a detailed local map (`100 m – 1 km` per cell) with local relief, rivers, lakes, marshes, dry pans, climate, and biomes that agree with the world map.
  - Choose a detail tier (`Draft`, `Standard`, or `Detailed`), keep multiple saved regions per project, and get notified when a region's world area changes.
- **Inspect & explore**
  - Switch between the seamless-wrap 2D canvas (with hillshading, bathymetry, coastlines, rivers, wind/current streamlines, and isolines) and a 3D globe sharing the same textures.
  - Read live hover telemetry, pin an annual climograph anywhere on the globe, save viewport views, and press `?` for keyboard shortcuts.
  - Open **Preferences** from the AetherMaps menu (`Ctrl+,` or `Cmd+,`) to choose units and theme, manage startup and panel width, or adjust rendering quality.
    - **Auto** accounts for display density, map size and GPU support. **Adaptive quality** pauses extra sampling and uses lighter Cartographic smoothing during navigation, sculpting and timeline playback.
    - Under **Classification boundaries**, choose **Scientific** for original grid cells or **Cartographic** for smoother biome and Köppen boundaries. These settings affect the editor preview only.
- **Save & export anywhere**
  - Save compact `.aether` project files (heightfield, plates, parameters, views, and regional maps).
  - Export visual PNG renders (with optional 12-month sequences), 16-bit heightmaps, categorical masks (biome, Köppen, land/sea/lake, rivers), or self-describing static + 12-month **Game Data Bundles** for engines and GIS tools — including open regional maps with projection, center, and cell-size metadata.

## How the Simulation Works

When you click **Simulate**, the Rust engine (`crates/engine`) runs a deterministic 5-stage 2.5D pipeline:

1. **Ocean circulation & SST:** Wind-driven gyres, surface currents, and monthly sea-surface temperatures with sea-ice bounds.
2. **Pressure & winds:** Seasonal zonal pressure belts and land–sea thermal contrasts producing trade winds, westerlies, and monsoons.
3. **Temperature:** Radiative equilibrium and maritime heat transport, downscaled onto your terrain elevation using a `-6.5 °C/km` lapse rate.
4. **Moisture & precipitation:** Evaporation from warm currents, storm-track moisture transport, and high-resolution orographic rain shadows across mountain ranges.
5. **Hydrology & biomes:** Monthly soil-moisture bucket, depression filling, lakes that cut down their outlets, emergent endorheic lakes, river discharge, 30-class Köppen-Geiger climates, 14 simplified zones, and 14 biomes. Lakes then feed back into temperature and rainfall.

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the mathematical details, coordinate invariants, and performance targets.

### Current Simulation Limits

AetherMaps prioritizes interactive speed (a full world simulation runs in ~0.1–0.5 s at default resolution) using a steady-state 1-level 2.5D model rather than a multi-year 3D climate model. That brings a few known physical trade-offs:

- **Earth-like planet assumptions:** Circulation belts shift with axial tilt, but their baseline latitudes assume an Earth-like rotation rate and gravity (no retrograde spin or tidally locked worlds yet).
- **Drier subtropical east coasts:** Because the 1-level atmosphere lacks stationary planetary waves that split subtropical highs into separate oceanic cells, humid subtropical east coasts (like the US Southeast or East Asia) tend to run drier than on Earth.
- **Simplified lakes:** Lakes and inland seas moderate temperatures and add rainfall around them, but do not create lake breezes, and salt lakes freeze like fresh water. Lake-effect rain on shores narrower than a simulation cell (about 2° by default) is not resolved. Rivers can drain a lake held above its surroundings by a thin rim; to keep one, make its basin deeper than the land around it.
- **No dynamic glaciation or snowpack albedo yet:** Sea ice is modeled, but continental ice sheets and seasonal snowpack/snowmelt feedback are not yet coupled into temperature and runoff *(planned)*.
- **Slightly wet deep boreal interiors:** Broad mid-latitude storm-track mixing can leave very deep subarctic continental interiors somewhat wetter than Earth's driest subarctic basins.

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#known-1-level-25d-scope-boundaries) for technical scope boundaries and [`docs/ROADMAP.md`](docs/ROADMAP.md) for planned extensions.

## Building from Source

### Prerequisites

- Rust via [`rustup`](https://rustup.rs) (the version pinned in `rust-toolchain.toml` is used automatically)
- Node.js & `pnpm` (for `ui/`)
- [`just`](https://github.com/casey/just) (optional, recommended for workflow recipes)
- Tauri v2 OS dependencies if building the desktop shell (on Linux: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `pkg-config`)

### Install UI dependencies

```sh
pnpm --dir ui install
```

### Run the Editor

**Browser dev mode (real Rust engine over local binary HTTP):**

```sh
# Terminal 1
just serve-dev          # or: cargo run --release -p aether-cli -- serve-dev --world cordillera --port 41731

# Terminal 2
just ui-dev             # or: pnpm --dir ui dev
```

**Native Tauri v2 desktop app:**

```sh
just desktop-dev            # debug build with Vite hot-reload
just desktop-dev --release  # same, with optimised Rust (full simulation speed)
just desktop-build          # release binary with embedded UI (target/release/aether-desktop)
```

## Development

### Repository Layout

```text
aethermaps/
├── crates/
│   ├── engine/     # Pure Rust: grid math, terrain, 2.5D climate, hydrology, biomes, .aether & exports
│   └── cli/        # Headless CLI: validate, diff, bench, export, serve-dev, palette-ts, PNG atlases
├── src-tauri/      # Thin Tauri v2 desktop shell (WorldSession, binary IPC, native menus)
├── ui/             # Vite + React + TypeScript + WebGL2 frontend + Playwright visual tests
├── fixtures/       # Compact Earth elevation, Köppen/zone references, and landmark definitions
└── docs/           # ARCHITECTURE.md, ROADMAP.md, TESTING.md, RELEASING.md, and design/
```

### CLI Commands (`aether-cli`)

| Command | Description |
|---|---|
| `info` | Print default sim and edit grid dimensions |
| `validate --out <dir>` | Run Earth + 3 synthetic fantasy worlds; emit `report.json` and PNG atlases |
| `diff <dir_a> <dir_b>` | Compare two validation runs with timing deltas and side-by-side diff PNGs |
| `bench` | Run repeatable 2K/4K timing and peak-RSS benchmarks |
| `export` | Run headless Creator & Game-Dev Export Pack generation |
| `region-preview` | Generate regional maps beside their parent world (`--gallery`, `--overlap`) |
| `realms-preview` | Draw habitability, cities, routes, provinces, and realms of a world (`--world`, `--seeds`, `--view`) |
| `serve-dev` | Serve `WorldState` over localhost binary HTTP for browser dev & Playwright |
| `palette-ts` | Regenerate TypeScript palette, class name, and parameter modules from `crates/engine` |

### Verification

```sh
# Rust formatting, clippy, and tests
just check              # cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace

# UI typecheck, lint, unit tests, and build
just ui-check

# Both Rust and UI gates
just check-all

# Headless Playwright visual verification (with serve-dev running)
just ui-visual

# Release physics/atlas validation
just validate
```

After editing any color ramp in `crates/engine/src/palette.rs`, class display names, or planet or custom-terrain parameter defaults/bounds, regenerate the TypeScript modules with `just palette-ts`.

## Documentation & Roadmap

- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Current milestones and post-MVP plans
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Design charter, coordinate invariants, 5-stage physics, performance targets, and IPC
- [`docs/TESTING.md`](docs/TESTING.md) — Testing philosophy, high-value invariants, and verification tiers
- [`docs/design/`](docs/design/README.md) — Detailed specs and proposals for planned features
- [`docs/RELEASING.md`](docs/RELEASING.md) — Dry runs, publishing a release, and recovering from a failed one
- [`CHANGELOG.md`](CHANGELOG.md) — Project history and notable changes
- [`AGENTS.md`](AGENTS.md) — Engineering rules and verification workflow for contributors and AI agents

## License

Released under the [MIT License](LICENSE).
