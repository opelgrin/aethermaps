# AGENTS.md — AetherMaps (`aethermaps`)

Essential rules for agents working in this repo. Read the detailed docs before making changes:
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — design, coordinate system, physics stages, performance targets, IPC.
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — active phase, milestones, and freeze gates.
- [`docs/TESTING.md`](docs/TESTING.md) — testing philosophy, high-value invariants, and verification tiers.
- [`docs/design/`](docs/design/README.md) — detailed specs and proposals for planned features, one file each. Keep them out of the roadmap.

## Core Guardrails
- **Interactive editor, not a GCM lab.** Don't introduce multi-year primitive-equation solvers or spend iterations chasing marginal Earth/Köppen scores. Earth fixtures (`fixtures/`) are a macro sanity check, not a fitting target.
- **Keep default mode responsive.** Target interactive iteration at default resolution (`180×90` sim, `1024×512` edit) per [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#performance-targets); check relative regressions with `aether-cli diff` instead of enforcing brittle machine-specific cutoffs.
- **Keep `crates/engine` pure & deterministic.** Zero Tauri, UI, or browser dependencies; explicit seeds for all noise/RNG. Parameterize physics in physical units (`m`, `km`, `m²/s`, `deg`), never hardcoded grid dimensions or cell counts.
- **Don't commit generated artifacts.** Put CLI reports, PNG atlases, Playwright screenshots, and scratch dumps under `target/agent-reports/` (gitignored). Keep `fixtures/` compact (`< 200 KB` total).

## Universal Grid & Data Invariants
Every 2D raster across Rust, fixtures, IPC, WebGL2 shaders, and exports obeys:
- Row-major flat buffer (`y * width + x`), `f32` continuous / `u8` categorical.
- `y = 0` North (`+90°`) → `y = height - 1` South (`-90°`); `x = 0` West (`-180°`) → `x = width - 1` East (`+180°`), wrapping seamlessly modulo `width`.
- `effective_elevation_m = sculpted_elevation_m - sea_level_offset_m`; `>= 0.0` is land, `< 0.0` is ocean.
- **Regional maps are the one exception to wrapping:** their rasters are flat maps in metres with north at the top and open edges (`crates/engine/src/regional/`, [`docs/design/regional-maps.md`](docs/design/regional-maps.md#frame-and-projection)).
- **Binary IPC only.** Never serialize 2D map grids as JSON arrays; transfer raw `Float32Array` / `Uint8Array` bytes.

## Visual Inspection Workflow
Whenever you modify physics, hydrology, brushes, shaders, or UI, inspect the rendered output—don't rely on tests alone:
- **Engine / physics:** run `cargo run --release -p aether-cli -- validate --out target/agent-reports/current` (and `diff <baseline> <current>` when comparing changes), read `report.json`, and open `earth_atlas.png` + `fantasy_*_atlas.png`.
- **UI / shaders (Phase 2+):** run `cargo run --release -p aether-cli -- serve-dev` and `pnpm --dir ui dev`, then `pnpm --dir ui test:visual` and inspect the captured screenshots.

## Physics & Calibration Discipline
- **Diagnose upstream before editing.** Identify which stage and equation cause a defect, and isolate it with a minimal synthetic test (aqua-planet, flat slab continent, step coastline, single ridge) before touching full-planet behavior. Never mask an upstream stage artifact with a downstream clamp, latitude gate, or extra pass (fix or explicitly scope Stage 2 pressure/wind limits in Stage 2 rather than adding caps in Stage 4).
- **Separate bug fixes, refactors, and model changes.** Do not bundle numerical/mask/discontinuity bug fixes with new physical parameterizations or structural refactors in the same commit or PR.
- **Keep a complexity & parameter budget.** Prefer subtractive or reformulative fixes over adding another sigmoid, gate, or solver pass. Every physical parameter belongs in the stage's `*Config` struct or a named `const` with units and physical justification—no unnamed magic numbers or hidden Earth-latitude/temperature gates inside solvers. Any new mechanism must justify why an existing term cannot be simplified or replaced instead.
- **Verify physics on idealized synthetic worlds first, Earth second.** Check and extend the procedural physics benchmark suite (`crates/engine/tests/synthetic_physics.rs`, see [`docs/TESTING.md`](docs/TESTING.md#extending-the-idealized-physics-suite-cratesenginetestssynthetic_physicsrs)), extreme `PlanetParams` corners (`axial_tilt_deg` `10°`/`35°`, `global_temp_offset_c` `±8 °C`, `180×90` vs. `360×180`), and all 3 fantasy atlases *before* checking Earth landmarks or Köppen agreement. Never add localized gates to nudge Earth scores.
- **Respect the 1-level 2.5D ceiling.** Known 1-level limitations (documented in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#known-1-level-25d-scope-boundaries)) are deferred to a future 2.5D+ backend—do not stack phenomenological gates to imitate a 3D GCM inside Stage 4.

## Verification & Code Conventions
Run before finishing any implementation task:
- **Rust:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- **UI (Phase 2+):** `pnpm --dir ui typecheck`, `pnpm --dir ui lint`, `pnpm --dir ui test`.
- Use physical unit suffixes (`_c`, `_m`, `_mm`, `_mps`, `_pa`, `_rad`), `rayon` for parallel loops, strict TypeScript (no untyped `any`), and tests for physical invariants (symmetry, periodicity, conservation, no NaNs, contrast sign) rather than brittle magic numbers.
- **Keep functions small and auditable.** Decompose stage solvers, export pipelines, and CLI commands into cohesive, named helpers (target `<= ~100` lines per function) instead of monolithic functions; LLVM inlines small private helpers in `--release`, so clarity costs zero runtime. Split growing files into subdirectories (`module/{mod, ...}.rs`) once they mix distinct responsibilities.
- **Group inputs into structs & keep dependencies one-way.** Pass small borrowed context/input structs rather than suppressing `clippy::too_many_arguments` with `#[expect(...)]` (reserve suppressions for rare hot inner kernels with an explicit reason). Extract shared math or water-balance primitives into leaf modules rather than duplicating helpers or letting earlier physics stages import later ones (Stages 1–4 emit `SimClimate` and must not depend on Stage 5 `hydrology`).

- **Colours:** `crates/engine/src/palette.rs` is the only definition of colour ramps/tables. After editing one, run `just palette-ts` (`cargo run -p aether-cli -- palette-ts`) to regenerate `ui/src/lib/palette.generated.ts`; never edit that file by hand. `cargo test --workspace` fails when it is stale.
- **Class names & parameters:** Köppen/biome display names (`classification.rs`) and `PlanetParams` (`params.rs`) / `CustomTerrainParams` (`terrain.rs`) defaults/bounds are defined only in Rust. The same `just palette-ts` writes them to `ui/src/lib/engine.generated.ts`.
- **Keyboard shortcuts:** modifier shortcuts are defined only in `ui/src/lib/shortcuts.json`, which feeds the native menu, key handling and labels. Show them with `shortcutLabel(id)`; never write `⌘` or `Ctrl+` in UI text (ESLint rejects it).

## Phase Discipline
Check [`docs/ROADMAP.md`](docs/ROADMAP.md) for the active phase and freeze gates. Don't jump ahead or reopen frozen physics unless fixing a real bug or visual regression.
