# AGENTS.md — Working Guidelines for AetherMaps (`aethermaps-next`)

Read [`ARCHITECTURE.md`](ARCHITECTURE.md) and [`ROADMAP.md`](ROADMAP.md) before making architectural or modeling changes.

---

## 1. Mission & Hard Guardrails (Read First)

AetherMaps is an **interactive worldbuilding map editor**, NOT an atmospheric-science research lab. The previous prototype stalled by chasing GCM/ERA5 precision while never shipping an editor. Do not repeat that mistake.

1. **Respect the runtime budget.**
   - Full 12-month climate simulation (`Stages 1–4` + classification) must complete in **`< 3.0s`** on a laptop CPU (`--release`).
   - Full high-res hydrology (`2048×1024`) must complete in **`< 7.0s`**.
   - Never introduce a solver or parameterization that breaks this budget.
2. **Earth is a macro sanity check, not a fitting target.**
   - Use `fixtures/earth_reference.json` and `fixtures/earth_koppen_180x90.png` to verify macro-plausibility (ocean gyres, Sahara/Atacama/Gobi, Amazon, Indian monsoon, Mediterranean, Europe vs. Siberia, sharp rain shadows, ~70–80% tolerant Köppen agreement).
   - **Never** start multi-iteration scalar tuning campaigns to squeeze out +1–2% Earth Köppen agreement or chase local ERA5 RMS offsets.
3. **Keep `crates/engine` pure.**
   - Zero Tauri, UI, or browser dependencies inside `crates/engine`.
   - All simulation and terrain operations must be deterministic (explicit seeds for any noise/RNG).
4. **Never commit large binaries or generated outputs.**
   - All CLI reports, PNG atlases, Playwright screenshots, and scratch dumps go under `target/agent-reports/` (gitignored).
   - Only compact fixtures (`< 200 KB` total) belong in `fixtures/`.

---

## 2. Universal Grid & Data Invariants

Every 2D raster across Rust, fixtures, IPC, WebGL2 shaders, and exports obeys these exact rules:
- **Layout:** Row-major flat buffer (`y * width + x`), `f32` for continuous fields, `u8` for categorical classes/masks.
- **Orientation:**
  - `y = 0` is **North (`+90°`)**; `y = height - 1` is **South (`-90°`)**.
  - `x = 0` is **West (`-180°`)**; `x = width - 1` is **East (`+180°`)**.
  - Longitude wraps seamlessly (`(x + width) % width`). Never introduce a seam at `±180°`.
- **Elevation:** Continuous `f32` in meters. `elevation >= 0.0` is **land**; `elevation < 0.0` is **ocean** (bathymetry).
- **Binary IPC:** Never serialize 2D map grids as JSON arrays across Tauri or HTTP. Always transfer raw `Float32Array` / `Uint8Array` bytes.

---

## 3. Agent-First Inspection Workflow

Whenever you modify physics, hydrology, brushes, shaders, or UI layout, **inspect the actual visual output**—do not rely on unit tests alone.

### Engine & Physics Changes
```bash
# Run unit tests + fast validation suite (outputs PNG atlases + JSON report)
cargo test --workspace
cargo run --release -p aether-cli -- validate --out target/agent-reports/current

# Compare against a saved baseline before/after a model change
cargo run --release -p aether-cli -- diff target/agent-reports/baseline target/agent-reports/current
```
- Read `target/agent-reports/current/report.json` to check timings, invariants, landmark values, and SST contrasts.
- **Visually inspect** `earth_atlas.png` and `fantasy_*_atlas.png` with your image-reading tool to verify coastlines, gyres, rain shadows, and biome patterns look physically believable.

### UI & Shader Changes
- The frontend talks to Rust through `EngineBridge` (`TauriBridge` in desktop, `HttpDevBridge` in browser dev).
- Start the local dev bridge (`cargo run --release -p aether-cli -- serve-dev`) and Vite (`pnpm --dir ui dev`), then run the Playwright visual test suite (`pnpm --dir ui test:visual`) and inspect the captured screenshots before finishing UI changes.

---

## 4. Code Quality & Verification Commands

Run these before concluding any implementation task:

### Rust (`crates/engine`, `crates/cli`, `src-tauri`)
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
- Prefer clear, idiomatic Rust with `rayon` for embarrassingly parallel per-month or per-row loops.
- Keep numerical kernels clean and documented with physical units in variable names or doc comments (`_c`, `_m`, `_mm`, `_mps`, `_pa`, `_rad`).
- Test **behavior and physical invariants** (symmetry, periodicity, conservation, no NaNs, expected physical sign of contrasts), not brittle internal magic numbers.

### Frontend (`ui/`, once Phase 2 begins)
```bash
pnpm --dir ui typecheck
pnpm --dir ui lint
pnpm --dir ui test
```
- Strict TypeScript (`noImplicitAny`, no untyped `any`).
- Keep WebGL2 shader code clean, well-commented, and free of hardcoded grid dimensions.

---

## 5. Phase Discipline

Check [`ROADMAP.md`](ROADMAP.md) to know which phase is active:
- **Phase 0:** Cargo workspace + CLI fixture loader + synthetic world generators.
- **Phase 1:** 5-stage 2.5D climate engine + hydrology + biomes + `cli validate` / `cli diff`. **Freeze once the Phase 1 gate passes.**
- **Phase 2:** Tauri shell + `EngineBridge` + React/WebGL2 terrain editor (brushes, import, hillshade, 2D wrap + 3D globe, climate visualization, climograph, `.aether` save/load, exports) + Playwright visual harness.
- **Phase 3:** Polish, performance profiling at `4096×2048`, packaging for macOS/Windows/Linux.

Do not jump ahead into premature polish or reopen frozen physics unless a real bug or visual regression appears.
