# AetherMaps

An interactive, physically grounded worldbuilding map editor for RPG campaigns, video games, and fiction.

Sculpt continents and mountain chains directly on a seamless-wrap world map, tweak four planetary knobs, and let a fast pure-Rust 2.5D physics engine derive **ocean currents, seasonal winds, monthly temperatures, precipitation, rivers, endorheic lakes, biomes, and Köppen-Geiger climates** in seconds.

![AetherMaps 2D editor showing simulated biomes, rivers, wind and ocean current streamlines, and a pinned annual climograph](docs/images/hero-biomes.png)

| 3D Globe Preview | Seasonal Temperature, Winds & Planetary Knobs |
|---|---|
| ![AetherMaps 3D globe preview with biomes, rivers, and streamlines](docs/images/3d-globe.png) | ![AetherMaps July temperature layer with wind and current overlays and planetary knob sliders](docs/images/temperature-winds.png) |

## Download

AetherMaps is an actively developed **pre-1.0** desktop app for macOS, Windows, and Linux.

Download the latest installer from [GitHub Releases](https://github.com/opelgrin/aethermaps-next/releases):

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
  - Start from a blank ocean, a procedural FBM/ridged world generator (`1024×512`, `2048×1024`, or `4096×2048`), or import an 8/16-bit PNG heightmap with sea-level calibration.
  - Shape terrain with 6 brushes (`Raise`, `Lower`, `Set Altitude`, `Flatten`, `Smooth`, `Mountain Ridge`), land/ocean lock, seamless horizontal wrapping, and Undo/Redo.
- **Simulate a living climate**
  - Adjust four bounded planetary knobs — global temperature offset, axial tilt, sea-level offset, and moisture factor — and re-simulate on a fast background worker thread with selectable simulation resolution.
  - Scrub through all 12 months to watch seasonal winds, temperatures, precipitation, soil moisture, runoff, and sea ice shift across your map.
- **Inspect & explore**
  - Switch between the seamless-wrap 2D canvas (with hillshading, bathymetry, coastlines, rivers, wind/current streamlines, and isolines) and a read-only 3D globe preview sharing the same textures.
  - Read live hover telemetry, pin an annual climograph anywhere on the globe, save viewport bookmarks, toggle dark/light themes, and press `?` for keyboard shortcuts.
- **Save & export anywhere**
  - Save compact `.aether` project files (heightfield, parameters, and bookmarks).
  - Export visual PNG renders (with optional 12-month sequences), 16-bit heightmaps, categorical masks (biome, Köppen, land/sea/lake, rivers), or self-describing static + 12-month **Game Data Bundles** for engines and GIS tools.

## How the Simulation Works

When you click **Simulate**, the Rust engine (`crates/engine`) runs a deterministic 5-stage 2.5D pipeline:

1. **Ocean circulation & SST:** Wind-driven gyres, surface currents, and monthly sea-surface temperatures with sea-ice bounds.
2. **Pressure & winds:** Seasonal zonal pressure belts and land–sea thermal contrasts producing trade winds, westerlies, and monsoons.
3. **Temperature:** Radiative equilibrium and maritime heat transport, downscaled onto your terrain elevation using a `-6.5 °C/km` lapse rate.
4. **Moisture & precipitation:** Evaporation from warm currents, storm-track moisture transport, and high-resolution orographic rain shadows across mountain ranges.
5. **Hydrology & biomes:** Monthly soil-moisture bucket, depression filling, emergent endorheic lakes, river discharge, 30-class Köppen-Geiger climates, 14 simplified zones, and 14 biomes.

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the mathematical details, coordinate invariants, and performance targets.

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
just desktop-dev        # dev with Vite hot-reload
just desktop-build      # release binary (--no-bundle)
```

## Development

### Repository Layout

```text
aethermaps-next/
├── crates/
│   ├── engine/     # Pure Rust: grid math, terrain, 2.5D climate, hydrology, biomes, .aether & exports
│   └── cli/        # Headless CLI: validate, diff, bench, export, serve-dev, palette-ts, PNG atlases
├── src-tauri/      # Thin Tauri v2 desktop shell (WorldSession, binary IPC, native menus)
├── ui/             # Vite + React + TypeScript + WebGL2 frontend + Playwright visual tests
├── fixtures/       # Compact Earth elevation, Köppen/zone and ERA5 references, and landmark definitions
└── docs/           # ARCHITECTURE.md, ROADMAP.md, TESTING.md
```

### CLI Commands (`aether-cli`)

| Command | Description |
|---|---|
| `info` | Print default sim and edit grid dimensions |
| `validate --out <dir>` | Run Earth + 3 synthetic fantasy worlds; emit `report.json` and PNG atlases |
| `diff <dir_a> <dir_b>` | Compare two validation runs with timing deltas and side-by-side diff PNGs |
| `bench` | Run repeatable 2K/4K timing and peak-RSS benchmarks |
| `export` | Run headless Creator & Game-Dev Export Pack generation |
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
- [`docs/RELEASING.md`](docs/RELEASING.md) — Dry runs, publishing a release, and recovering from a failed one
- [`CHANGELOG.md`](CHANGELOG.md) — Project history and notable changes
- [`AGENTS.md`](AGENTS.md) — Engineering rules and verification workflow for contributors and AI agents

## License

Released under the [MIT License](LICENSE).

`fixtures/earth_era5_monthly_180x90.png` contains modified Copernicus Climate Change Service information (ERA5). Neither the European Commission nor ECMWF is responsible for any use of it.
