# AetherMaps

An interactive, physically grounded worldbuilding map editor for RPG campaigns, video games, and fiction.

Sculpt elevation and mountain chains directly on a seamless-wrap world map, tweak four bounded planetary knobs, and let a fast pure-Rust 2.5D physics engine derive **ocean currents, seasonal winds, monthly temperatures, precipitation, rivers, endorheic lakes, biomes, and Köppen-Geiger climates** in seconds.

## Status

- **Phase 0 & Phase 1 (complete, frozen at `phase-1-climate-frozen`):** Pure-Rust 2.5D climate, hydrology, lake equilibrium, and biome/Köppen engine with Earth fixture validation and synthetic fantasy world atlases.
- **Phase 2 (complete on `main`):** Tauri v2 + React + WebGL2 interactive editor with 2D seamless-wrap canvas, 3D globe preview, 6 sculpting brushes, async simulation, `.aether` save/load, Creator & Game-Dev Export Pack, and native menus.
- **Phase 3 (next):** `4096×2048` profiling & scale hardening, semantic design tokens with custom dark/light themes, unsaved-changes guards & CSP, and GitHub-downloadable cross-platform installers (macOS `.dmg`, Windows `.msi`/`.exe`, Linux `.AppImage`/`.deb`/`.rpm`).

See [`docs/ROADMAP.md`](docs/ROADMAP.md) for full milestones and post-MVP plans.

## Key Features

- **Fast 5-stage 2.5D climate & hydrology engine (`crates/engine`):**
  1. Wind-driven ocean gyres & monthly SST (Stommel barotropic vorticity + advection-diffusion-restoring)
  2. Seasonal surface pressure & Ekman-balanced winds
  3. Seasonal surface temperature & `-6.5 °C/km` lapse-rate downscaling
  4. Synoptic moisture transport (storm-track eddy diffusion) + high-res Smith–Barstad orographic precipitation
  5. Soil moisture bucket, Priority-Flood depression filling, emergent endorheic lakes, D8 river discharge, 30-class Köppen-Geiger, 14 simplified zones, and 14 biomes
- **Interactive sculpting & inspection (`ui/` + `src-tauri/`):**
  - Seamless-wrap 2D WebGL2 canvas with GPU hillshading, bathymetry, coastlines, and vector/streamline overlays, plus a read-only 3D globe preview sharing the same textures
  - Blank Ocean, procedural FBM/ridged world generator, or 8/16-bit PNG heightmap import
  - 6 sculpting brushes (`Raise`, `Lower`, `Set Altitude`, `Flatten`, `Smooth`, `Mountain Ridge`) with land/ocean lock and Undo/Redo
  - 12-month timeline scrubber, variable switcher, hover telemetry, click-to-pin annual climograph, viewport bookmarks, and keyboard shortcuts (`?`)
  - Bounded planetary parameters: global temp offset, axial tilt, sea-level offset, and moisture factor
- **Single-source palettes & binary IPC:** All color ramps live in `crates/engine/src/palette.rs` (generated to `ui/src/lib/palette.generated.ts`); map rasters always transfer as raw `f32`/`u8` bytes.
- **Project files & exports:** Compact `.aether` archives (heightfield + params + bookmarks) and a shared export pack (visual PNG renders, 16-bit heightmaps, categorical masks, and self-describing static + 12-month Game Data Bundles).

## Repository Layout

```text
aethermaps-next/
├── crates/
│   ├── engine/     # Pure Rust: grid math, terrain, 2.5D climate, hydrology, biomes, .aether & exports
│   └── cli/        # Headless CLI: validate, diff, export, serve-dev, palette-ts, PNG atlases
├── src-tauri/      # Thin Tauri v2 desktop shell (WorldSession, binary IPC, native menus)
├── ui/             # Vite + React + TypeScript + WebGL2 frontend + Playwright visual tests
├── fixtures/       # Compact Earth elevation, Köppen/zone references, and landmark definitions
└── docs/           # ARCHITECTURE.md, ROADMAP.md, TESTING.md
```

## Getting Started

### Prerequisites

- Rust stable toolchain (edition 2024)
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
just desktop-build      # release binary (bundles disabled until Phase 3)
```

### CLI Commands (`aether-cli`)

| Command | Description |
|---|---|
| `info` | Print default sim and edit grid dimensions |
| `validate --out <dir>` | Run Earth + 3 synthetic fantasy worlds; emit `report.json` and PNG atlases |
| `diff <dir_a> <dir_b>` | Compare two validation runs with timing deltas and side-by-side diff PNGs |
| `export` | Run headless Creator & Game-Dev Export Pack generation |
| `serve-dev` | Serve `WorldState` over localhost binary HTTP for browser dev & Playwright |
| `palette-ts` | Regenerate `ui/src/lib/palette.generated.ts` from `crates/engine/src/palette.rs` |

## Verification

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

## Documentation

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Design charter, coordinate invariants, 5-stage physics, performance targets, and IPC
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Phased milestones, freeze gates, and post-MVP horizon
- [`docs/TESTING.md`](docs/TESTING.md) — Testing philosophy, high-value invariants, and verification tiers
- [`CHANGELOG.md`](CHANGELOG.md) — Project history and notable changes
- [`AGENTS.md`](AGENTS.md) — Engineering rules and verification workflow for contributors and AI agents

## License

Released under the [MIT License](LICENSE).
