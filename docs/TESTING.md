# Testing Guidelines — AetherMaps

Keep the test suite **fast, deterministic, and high-signal**. Every test should catch a real bug class (wrong coordinates, NaNs, broken wrap-around, non-determinism, broken conservation, invalid I/O) rather than locking in arbitrary implementation details.

---

## What to Test (High-Value Targets)

1. **Coordinate & Grid Invariants**
   - Universal orientation: `y = 0` is North (`+90°`), `y = height - 1` is South (`-90°`), `x = 0` is West (`-180°`), `x = width - 1` is East (`+180°`).
   - Exact longitude periodicity: `wrap_x` and sampling across `±180°` have zero seam or discontinuity.
   - Spherical metric sanity: `cos(lat)` is strictly positive at all cell centers and symmetric between North and South hemispheres.
   - Safe boundary handling at poles (no out-of-bounds panics or NaNs).

2. **Numerical & Physical Invariants**
   - Zero `NaN` or `Inf` values across all outputs, including extreme parameter bounds (`PlanetParams` min/max corners) and non-default sim resolutions (`180×90` vs. `360×180`).
   - Non-negativity where physically required (precipitation, discharge, cell area, runoff).
   - Conservation & monotonicity: e.g., area-weighted downsampling preserves constant fields; raising `sea_level_offset_m` monotonically reduces land fraction; raising `global_temp_offset_c` raises mean temperature.
   - Directional / qualitative signs: e.g., cross-ocean SST contrast signs, rain shadow drier on leeward side than windward side, summer monsoon wetter than winter.
   - **Minimal synthetic reproductions for physics changes:** when fixing a climate/hydrology bug or adding a physical mechanism, isolate it in a minimal synthetic setup (aqua-planet, flat slab continent, step coastline, single ridge) rather than testing only on Earth geography.

3. **Determinism**
   - Same inputs + explicit seed produce bit-identical results across repeated runs (including parallel `rayon` loops—never let thread scheduling affect reduction order or RNG streams).

4. **Contract & Error Paths**
   - Invalid dimensions (`0` width/height), mismatched buffer lengths, out-of-range planetary parameters, and malformed fixture/PNG files return typed `Result::Err` values rather than panicking.

---

## Extending the Idealized Physics Suite (`crates/engine/tests/synthetic_physics.rs`)

`crates/engine/tests/synthetic_physics.rs` is a living benchmark suite meant to grow alongside the physics engine:

- **When to add a test:** Whenever you fix a cross-stage physics defect or add a physical mechanism (e.g., lake–climate feedback, glaciation, anisotropic storm tracks, orographic refinements), add a synthetic regression test that fails before the change and passes after. Keep narrow single-function math checks as unit tests inside their own module; put end-to-end physical regime checks here.
- **Reuse existing worlds first:** Prefer adding an assertion or `PlanetParams` variant to an existing canonical world (`aqua_planet`, `flat_slab_continent`, `single_ridge_continent`, `closed_basin_continent`) when it already isolates the mechanism. Introduce a new procedural world only for a genuinely distinct geometry (e.g., narrow strait, archipelago, high plateau, continental ice sheet).
- **Test physical laws, not snapshots:** Assert symmetries, contrast signs, qualitative ratios, conservation, and monotonicity—never exact cell values that break on routine tuning.
- **Keep it zero-binary and fast:** Construct worlds procedurally in Rust (no new binary fixtures in `fixtures/`) and use compact simulation grids (`90×45` by default; `180×90` only for resolution-invariance tests) so the full integration suite completes in a few seconds in debug `cargo test`.
- **Share expensive worlds:** Building a tectonic world or running a `360×180` simulation costs seconds of CPU time. When several tests look at the same one, build it once behind a `OnceLock` (see `equatorial_slab_climates` here, and `default_world` / `seeded_world` in `tectonics/tests.rs`), and sample only the cells a check needs instead of rasterizing the whole globe.

---

## What to Avoid (Noisy or Flaky Tests)

- **Brittle magic numbers / exact-cell snapshots:** Do not assert `temp[42 * 180 + 91] == 14.37281` on physics outputs. Tuning a physical constant shouldn't break dozens of unrelated unit tests.
- **Mirroring the implementation:** Avoid tests that re-implement the exact same formula and assert equality against itself; test properties that hold independently of how the algorithm is written.
- **Wall-clock timing assertions in `cargo test`:** Machine load and debug vs. release builds make fixed millisecond cutoffs flaky. Track performance regressions via `aether-cli validate` + `aether-cli diff` in `--release`.
- **Pixel-exact PNG hashes:** Small font, palette, or antialiasing tweaks break image hashes without catching real bugs. Assert structural properties (dimensions, valid PNG, non-empty contrast) in tests and inspect rendered atlases visually.
- **Redundant coverage of trivial boilerplate:** Don't test derived `Clone`/`Debug`/`Default` unless there is meaningful domain logic (such as clamping or invariant validation).

---

## Test Tiers & When to Run Them

| Tier | Command | Purpose |
|---|---|---|
| **Fast unit & invariant tests** | `cargo test --workspace` | Runs in well under a minute on every change (the test profile optimises `aether-engine`, with debug assertions on); covers grid math, noise, params, hydrology/physics invariants, and CLI parsing/I/O. |
| **Static checks** | `cargo fmt --all -- --check` & `cargo clippy --workspace --all-targets -- -D warnings` | Enforces formatting, safety (`deny(unsafe_code)`), and lint rules. |
| **Macro & visual validation** | `cargo run --release -p aether-cli -- validate --out target/agent-reports/current` | Validates Earth fixtures + 3 synthetic worlds, writes `report.json` + PNG atlases for human/agent visual review. |
| **Regression comparison** | `cargo run --release -p aether-cli -- diff <baseline> <current>` | Compares timings, invariants, and side-by-side PNG diffs against a known baseline. |
| **UI & WebGL2 tests** | `pnpm --dir ui test` & `pnpm --dir ui test:webgl` | Fast Vitest unit tests plus parallel headless WebGL2 shader specs (no Rust server required; set `AETHER_CAPTURE=1` to save diagnostic PNGs). |
