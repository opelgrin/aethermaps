# AGENTS.md — AetherMaps (`aethermaps`)

Essential rules for agents working in this repo. Detailed docs:
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — design, coordinate system, physics stages, performance targets, IPC.
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — planned features and scope boundaries.
- [`docs/TESTING.md`](docs/TESTING.md) — testing philosophy, high-value invariants, and verification tiers.
- [`docs/design/`](docs/design/README.md) — specs for planned features, one file each. Keep them out of the roadmap.

## Core Guardrails
- **Interactive editor, not a GCM lab.** Don't introduce multi-year primitive-equation solvers or chase marginal Earth/Köppen scores. Keep default mode responsive (`180×90` sim, `1024×512` edit) per [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#performance-targets); check relative regressions with `aether-cli diff`.
- **Keep `crates/engine` pure & deterministic.** Zero Tauri, UI, or browser dependencies; explicit seeds for all noise/RNG. Parameterize physics in physical units (`m`, `km`, `m²/s`, `deg`), never grid dimensions or cell counts.
- **Don't commit generated artifacts.** Put CLI reports, PNG atlases, Playwright screenshots, and scratch dumps under `target/agent-reports/` (gitignored). Keep `fixtures/` compact (`< 200 KB` total).
- **Stay in scope.** Don't pull in unrequested roadmap features or reopen settled physics unless fixing a real bug or visual regression.

## Grid & Data Invariants
- Row-major flat buffers (`y * width + x`), `f32` continuous / `u8` categorical; `y = 0` North → South, `x = 0` West → East wrapping modulo `width`; `effective_elevation_m = sculpted_elevation_m - sea_level_offset_m` (`>= 0.0` is land). Details: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#3-coordinate-system--two-grid-data-model).
- **Regional maps don't wrap:** flat rasters in metres with north at the top and open edges (`crates/engine/src/regional/`, [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#regional-maps)).
- **Binary IPC only.** Never serialize 2D map grids as JSON arrays; transfer raw `Float32Array` / `Uint8Array` bytes.

## Visual Inspection Workflow
Whenever you modify physics, hydrology, brushes, shaders, or UI, inspect the rendered output—don't rely on tests alone:
- **Engine / physics:** `cargo run --release -p aether-cli -- validate --out target/agent-reports/current` (and `diff <baseline> <current>`), read `report.json`, and open `earth_atlas.png` + `fantasy_*_atlas.png`.
- **UI / shaders:** run `pnpm --dir ui test:webgl` for WebGL2 shader checks (no Rust server needed). For visual UI changes, start `just serve-dev` and `just ui-dev`, then inspect only the changed flow directly—use an interactive browser tool if you have one, or a throwaway Playwright script saved under `target/agent-reports/` (gitignored)—instead of committing long full-app E2E screenshot tours.

## Physics & Calibration Discipline
- **Diagnose upstream before editing.** Isolate defects in a minimal synthetic test (aqua-planet, flat slab, step coast, single ridge) before touching full-planet behavior. Never mask an upstream artifact with a downstream clamp, latitude gate, or extra pass.
- **Separate bug fixes, refactors, and model changes** into distinct commits/PRs.
- **Keep a parameter budget.** Prefer subtractive or reformulative fixes over adding sigmoids, gates, or solver passes. Physical parameters belong in `*Config` structs or named `const`s with units and justification—no unnamed magic numbers or hidden Earth-latitude/temperature gates.
- **Verify synthetic worlds first, Earth second.** Test [`synthetic_physics.rs`](crates/engine/tests/synthetic_physics.rs) (see [`docs/TESTING.md`](docs/TESTING.md#extending-the-idealized-physics-suite-cratesenginetestssynthetic_physicsrs)), extreme `PlanetParams` corners, and all 3 fantasy atlases before checking Earth landmarks or Köppen scores.
- **Respect the 1-level 2.5D ceiling.** Deferred phenomena in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#known-1-level-25d-scope-boundaries) belong in a future 2.5D+ backend, not phenomenological gates inside Stage 4.

## Verification & Conventions
Run before finishing any implementation task (`just check-all` runs the full Rust + UI gate):
- **Rust:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- **UI:** `pnpm --dir ui typecheck`, `pnpm --dir ui lint`, `pnpm --dir ui test`.
- Use physical unit suffixes (`_c`, `_m`, `_mm`, `_mps`, `_pa`, `_rad`), `rayon` for parallel loops, and tests for physical invariants rather than brittle magic numbers.
- **Keep code cohesive.** Target `<= ~100` lines per function and split growing files into `module/{mod, ...}.rs`. Pass small borrowed structs instead of suppressing `clippy::too_many_arguments` (reserve suppressions for rare hot inner kernels with a reason). Keep dependencies one-way: extract shared primitives into leaf modules (Stages 1–4 emit `SimClimate` and must not import Stage 5 `hydrology`).
- **Generated UI definitions:** Colours (`palette.rs`), Köppen/biome display names (`classification.rs`), and `PlanetParams` (`params.rs`) / `CustomTerrainParams` (`terrain.rs`) defaults/bounds are defined only in Rust. After editing them, run `just palette-ts` (`cargo run -p aether-cli -- palette-ts`) to regenerate `ui/src/lib/palette.generated.ts` and `ui/src/lib/engine.generated.ts`; never edit those by hand (`cargo test --workspace` checks freshness).
- **Keyboard shortcuts:** defined only in `ui/src/lib/shortcuts.json`. Render them with `shortcutLabel(id)`—never hardcode `⌘` or `Ctrl+` in UI text.
