# AGENTS.md — AetherMaps (`aethermaps-next`)

Essential rules for agents working in this repo. Read the detailed docs before making changes:
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — design, coordinate system, physics stages, performance targets, IPC.
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — active phase, milestones, and freeze gates.
- [`docs/TESTING.md`](docs/TESTING.md) — testing philosophy, high-value invariants, and verification tiers.

## Core Guardrails
- **Interactive editor, not a GCM lab.** Don't introduce multi-year primitive-equation solvers or spend iterations chasing marginal ERA5/Köppen gains. Earth fixtures (`fixtures/`) are a macro sanity check, not a fitting target.
- **Keep default mode responsive.** Target interactive iteration at default resolution (`180×90` sim, `1024×512` edit) per [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#performance-targets); check relative regressions with `aether-cli diff` instead of enforcing brittle machine-specific cutoffs.
- **Keep `crates/engine` pure & deterministic.** Zero Tauri, UI, or browser dependencies; explicit seeds for all noise/RNG. Parameterize physics in physical units (`m`, `km`, `m²/s`, `deg`), never hardcoded grid dimensions or cell counts.
- **Don't commit generated artifacts.** Put CLI reports, PNG atlases, Playwright screenshots, and scratch dumps under `target/agent-reports/` (gitignored). Keep `fixtures/` compact (`< 200 KB` total, not counting the one-off `earth_era5_monthly_180x90.png`, ~410 KB). That exception covers this file only: don't add more large binaries, and don't regenerate it unless the reference itself must change, since every version stays in git history.

## Universal Grid & Data Invariants
Every 2D raster across Rust, fixtures, IPC, WebGL2 shaders, and exports obeys:
- Row-major flat buffer (`y * width + x`), `f32` continuous / `u8` categorical.
- `y = 0` North (`+90°`) → `y = height - 1` South (`-90°`); `x = 0` West (`-180°`) → `x = width - 1` East (`+180°`), wrapping seamlessly modulo `width`.
- `effective_elevation_m = sculpted_elevation_m - sea_level_offset_m`; `>= 0.0` is land, `< 0.0` is ocean.
- **Binary IPC only.** Never serialize 2D map grids as JSON arrays; transfer raw `Float32Array` / `Uint8Array` bytes.

## Visual Inspection Workflow
Whenever you modify physics, hydrology, brushes, shaders, or UI, inspect the rendered output—don't rely on tests alone:
- **Engine / physics:** run `cargo run --release -p aether-cli -- validate --out target/agent-reports/current` (and `diff <baseline> <current>` when comparing changes), read `report.json`, and open `earth_atlas.png` + `fantasy_*_atlas.png`.
- **UI / shaders (Phase 2+):** run `cargo run --release -p aether-cli -- serve-dev` and `pnpm --dir ui dev`, then `pnpm --dir ui test:visual` and inspect the captured screenshots.

## Verification & Code Conventions
Run before finishing any implementation task:
- **Rust:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- **UI (Phase 2+):** `pnpm --dir ui typecheck`, `pnpm --dir ui lint`, `pnpm --dir ui test`.
- Use physical unit suffixes (`_c`, `_m`, `_mm`, `_mps`, `_pa`, `_rad`), `rayon` for parallel loops, strict TypeScript (no untyped `any`), and tests for physical invariants (symmetry, periodicity, conservation, no NaNs, contrast sign) rather than brittle magic numbers.

- **Colours:** `crates/engine/src/palette.rs` is the only definition of colour ramps/tables. After editing one, run `just palette-ts` (`cargo run -p aether-cli -- palette-ts`) to regenerate `ui/src/lib/palette.generated.ts`; never edit that file by hand. `cargo test --workspace` fails when it is stale.
- **Class names & parameters:** Köppen/biome display names (`classification.rs`) and `PlanetParams` (`params.rs`) / `CustomTerrainParams` (`terrain.rs`) defaults/bounds are defined only in Rust. The same `just palette-ts` writes them to `ui/src/lib/engine.generated.ts`.

## Phase Discipline
Check [`docs/ROADMAP.md`](docs/ROADMAP.md) for the active phase and freeze gates. Don't jump ahead or reopen frozen physics unless fixing a real bug or visual regression.
