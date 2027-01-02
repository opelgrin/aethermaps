# Regional Map & Realms Performance: Profiling Report and Optimization Plan

> **Status:** Complete (Quick wins + Passes 1–5 shipped on `perf/regional-realms-quick-wins`.)

## 1. Summary & Methodology

High-resolution regional map generation (`RegionDetail::Detailed`, `16M` working-cell budget, up to `4096×4096` visible cells) with political realms enabled (`generate_regional_realms`) was profiled on an **18-core Apple M5 Pro** (`--release`) using:

1. **Per-substage wall-clock instrumentation at `1` thread (`RAYON_NUM_THREADS=1`) vs `18` threads** to measure exact Amdahl parallel scaling (`T_1 / T_18`) per stage.
2. **macOS `/usr/bin/sample` (1 ms interval)** during both `build_region` and `generate_regional_realms` to inspect instruction-level self-time hotspots and worker-thread idle ratios.
3. **Four representative `Detailed` frames**:
   - **Earth Ukraine** (`49.0, 33.0`, `600×450 km`, `3158×2368` visible, `4608×3584 = 16.52M` working cells): 100% land, dense population (3 cities, 100 towns, 256 villages, 877 regional routes).
   - **Earth Alps** (`46.7, 9.0`, `400×300 km`, `3076×2308` visible, `16.52M` working cells): rugged high relief, alpine lakes, steep talus creep.
   - **Earth France** (`47.5, 2.0`, `800×600 km`, `3200×2400` visible, `15.60M` working cells): 76% land / 24% sea, coastal ports & boat routes (4 cities, 168 towns, 273 villages, 1050 routes).
   - **Plates Ocean** (`15.0, 10.0`, `800×600 km`, `1024×512` parent world, `3556×2666` visible, `13.11M` working cells): 5% land / 95% ocean coastal archipelago.

### Baseline Headline (`realms/integration`)

| Pipeline (Earth Ukraine, `16.52M` working cells) | `1` thread | `18` threads | Speedup | Parallel Efficiency |
|---|---:|---:|---:|---:|
| **`build_region` (Terrain + Hydrology + Biomes)** | `58.27 s` | **`24.60 s`** | `2.37×` | `13.2%` |
| **`generate_regional_realms` (Towns, Villages, Routes)** | `22.93 s` | **`7.73 s`** | `2.97×` | `16.5%` |
| **Combined Total** | `81.19 s` | **`32.33 s`** | **`2.51×`** | **`13.9%`** |

- Peak RSS: **`2.86 GB`** across back-to-back `Detailed` builds (`earth_frame1` + `earth_frame2`).
- In `/usr/bin/sample`, **`~89–91%` of worker-thread time was parked in `__psynch_cvwait`** because both pipelines were dominated by serial graph/heap algorithms.

---

## 2. Baseline Per-Stage Breakdown

### 2.1 Regional Terrain (`build_region` — Earth Ukraine, `16.52M` working cells)

| Substage | `1T` (ms) | `18T` (ms) | Speedup | Share of `18T` | Bottleneck |
|---|---:|---:|---:|---:|---|
| **`DrainageNetwork::priority_flood_order`** (10× at `16.5M` + coarse levels) | `13,350` | **`13,350`** | **1.00×** | **54.3%** | 100% serial Priority-Flood; random `row_of_cell` (`33 MB`) + `flood_rank` (`66 MB`) reads |
| **`plains::level_out` heap** (2× at `16.5M` + coarse levels) | `4,390` | **`4,380`** | **1.00×** | **17.8%** | 100% serial 2-ary `BinaryHeap<Reverse<(u64, u32)>>`; seeded **all** ocean cells (wasting `1.81 s` on Plates Ocean) |
| **`build_topological_order`** (10× at `16.5M` + coarse levels) | `1,350` | **`1,350`** | **1.00×** | **5.5%** | 100% serial Kahn BFS |
| **`raise_to_world`** (16×/level) | `2,678` | **`1,175`** | **2.28×** | **4.8%** | `WorldAverages::missing_heights` was 100% serial (`~800 ms`); `PatchLayout::index` did pole math on non-polar patches |
| **`Rivers::incise`** (8× at `16.5M` + coarse levels) | `1,150` | **`1,150`** | **1.00×** | **4.7%** | 100% serial downstream-to-upstream sweep |
| **`grid_sites`** (`Bends::ragged_source`) | `11,420` | **`854`** | `13.4×` | `3.5%` | Scales well; ~40–50 3D Perlin calls/cell (~700M `sample_3d` calls) |
| **`Talus::relax_with`** (32 passes at `16.5M`) | `5,780` | **`465`** | `12.4×` | `1.9%` | Scales well; `1,719` CPU samples in `for_each_neighbor` / `cell_area_m2` overhead |
| **`accumulate_drainage_area` + `downstream_sums`** | `500` | **`460`** | **1.09×** | **1.9%** | 100% serial sweeps along `flow.order` |
| **`assign_d8_receivers`** | `3,450` | **`225`** | `15.3×` | `0.9%` | Already well-parallelized |
| **`lakes::decide` (3 sweeps) + `find_hollows`** | `222` | **`211`** | **1.05×** | **0.9%** | Serial sweeps over `16.5M` cells |
| **`Waters::new`** | `1,470` | **`210`** | `7.0×` | `0.9%` | `close_lakes_at_edges` scanned all `16.5M` cells instead of perimeter |
| **`FlowWindow::gather_into`** | `1,500` | **`180`** | `8.3×` | `0.7%` | Recomputes static `land_area_m2` on every round |
| **`plains::climbs`** (2× at `16.5M`) | `2,047` | **`148`** | `13.8×` | `0.6%` | Scales well |
| **`riverside::wetness`** | `141` | **`142`** | **0.99×** | **0.6%** | 100% serial sweep |
| **`lakes::dig`** | `1,568` | **`135`** | `11.6×` | `0.5%` | Scales well |
| **`finish_region`** (`climate_at`, `rivers.lines`, grids) | `1,387` | **`128`** | `10.9×` | `0.5%` | `climate_at` scales `16×`; `rivers.lines` is serial (`40 ms`) |
| **Coarse levels 0–3 Rayon overhead** | `185` | **`153`** | `1.2×` | `0.6%` | Level 0 (`36×28`) was `4.6 ms` at `1T` vs `22.3 ms` at `18T` |

### 2.2 Regional Realms (`generate_regional_realms` — Earth Ukraine, `789×592` travel grid)

| Substage | `1T` (ms) | `18T` (ms) | Speedup | Share of `18T` | Bottleneck |
|---|---:|---:|---:|---:|---|
| **Town `place_with_config` greedy `loop`** (`1,024` pops, `914` requeues) | `2,751` | **`2,767`** | **0.99×** | **35.8%** | 100% serial lazy-heap requeues (`89%` of pops did not settle) |
| **Village `place_with_config` greedy `loop`** (`10,063` pops, `7,124` requeues) | `2,459` | **`2,591`** | **0.95×** | **33.5%** | 100% serial lazy-heap requeues (`97.5%` of pops did not settle) |
| **Village `assess_all`** (`35,977` Dijkstra calls) | `8,158` | **`602`** | `13.5×` | `7.8%` | Dominated by `Travel::step_days` |
| **Town `assess_all`** (`2,047` Dijkstra calls) | `5,011` | **`394`** | `12.7×` | `5.1%` | Dominated by `Travel::step_days` |
| **`connect_towns` + `connect_villages`** | `1,548` | **`400`** | `3.87×` | `5.2%` | `neighbor_links` (`267 ms`, 2-way land/boat join) + `tighten` (`129 ms`) |
| **`missing_ports`** (Town + Village `exploratory_pass`) | `1,105` | **`385`** | `2.87×` | `5.0%` | Serial multi-source Dijkstra, even when no water/navigable channels exist |
| **Village `apply_pre_seeded` (`mark_blocked`)** | `279` | **`281`** | **0.99×** | **3.6%** | `O(anchors × grid_cells)` scan calling `Projection::to_globe` (`461 ms` on France!) |
| **`project_world`** (`routes`, `names`, `world_cells`, `borders`) | `1,078` | **`204`** | `5.28×` | `2.6%` | Serial `project_routes` (`100–127 ms`), serial `farthest_from_edges` (`35 ms`) |
| **`RegionalSurface::build` + features + records + footprints** | `370` | **`105`** | `3.5×` | `1.4%` | Already fast |

- **CPU Sample Finding (`sample_realms.txt`):** `Travel::step_days` accounted for **`~50%` of all active CPU samples** (`3,604` self samples vs `1,608` in `Search::explore` and `537` in `FloodQueue::pop`), recomputing 16-neighbor travel costs from ~10 scattered arrays on every relaxation across ~40,000 Dijkstra searches.

---

## 3. Quick Wins Implemented (`perf/regional-realms-quick-wins`)

All changes below preserve deterministic, exact simulation output (`report.json` metrics excluding `build_ms` and settlement/route counts match baseline 100% identically across all four frames; all 449 workspace tests pass).

### 3.1 Regional Realms Quick Wins
1. **Precomputed 16-direction planar edge cache (`Travel::planar_edges`)** in `crates/engine/src/realms/travel/{mod.rs,steps.rs}` and `grid.rs`:
   - Stores `[f32; 16]` per travel cell (`≤ 32 MB`, one cache line per cell) for `WITH_CLIMATE == true` on planar regional grids.
   - Encodes cardinal shore transitions as negative finite `-(km * ends)` so `harbour[cell]` stays dynamic without invalidating the cache.
   - Incremental `5×5` cell refresh on `mark_road_masks`, `mark_main_road_step`, and `mark_regional_road_steps` guarantees consistency (verified by unit test `planar_edge_cache_matches_uncached_steps_across_roads_and_harbours`).
2. **Parallel batch reassessment in `place_with_config`** in `crates/engine/src/realms/settlements.rs`:
   - Reuses a single per-worker `Vec<Search>` pool across `assess_all` and the greedy loop (eliminating redundant `~72 MB` allocations).
   - When the top of the heap is `stale`, drains up to `num_threads` consecutive unblocked `stale` entries, evaluates `people_near` in parallel against the read-only `remaining` slice, and re-inserts viable candidates with `stale = false`. `remaining` never increases, so every queued score is an upper bound on a site's current worth, and refreshing some of them early cannot change the result *as long as the top site is compared with its queued score again right before it settles*.
   - **Correction:** the first version skipped that comparison for sites not marked `stale`. The flag only covers sites within `influence_km`, but along a fast river two catchments can overlap beyond it. A site refreshed early could then settle on an outdated score, so placements could depend on the thread count. `keeps_rank` now checks every site before it settles; `placement_does_not_depend_on_the_number_of_threads` covers this. The flag only decides what is refreshed early. This moves a few villages and routes in some frames compared with the counts measured for this report, which also used outdated scores with one thread.
3. **Planar bounding-box `mark_blocked` & fast squared-distance checks** in `crates/engine/src/realms/{settlements.rs,grid.rs}`:
   - Replaces the `O(anchors × grid_cells)` scan and `Projection::to_globe` calls on planar grids with a local `[cx ± r, cy ± r]` bounding box (`~100` cells instead of `~480k`).
   - Replaces `libm::hypot` in planar `distance_km` with `(dx * dx + dy * dy).sqrt()` and adds a squared-distance early-out in `distance_within_km`.
4. **Early exit in `missing_ports`** in `crates/engine/src/realms/regional/placement/sites.rs`:
   - Skips `exploratory_pass_with_config` when the travel grid has neither open water nor navigable rivers.

### 3.2 Regional Terrain Quick Wins
1. **Coastal-only sea seeding, 4-ary `LevelQueue`, L2 bitset, and planar interior fast path in `plains::level_out`** (`crates/engine/src/regional/plains.rs`):
   - Marks all `Cover::Sea` cells in parallel word-by-word and only pushes coastal sea cells touching non-sea neighbors (eliminating the `12.4M` interior-ocean heap churn on ocean-heavy maps).
   - Replaces `BinaryHeap<Reverse<(u64, u32)>>` with a 4-ary min-heap keeping full `f64` bits precision (required for `1.5e-7 m/m` main-river slopes at high altitude) and direct planar 8-neighbor offsets.
2. **Parallel `WorldAverages::missing_heights` & non-polar `PatchLayout::index` fast path** (`crates/engine/src/regional/{terrain.rs,patch.rs}`):
   - Precomputes `group_of_cell` and `target_sum_m` once in `WorldAverages::new`, then sums `height_m` per group in deterministic `par_chunks(65_536)` slices.
   - Adds an `#[inline]` non-polar fast path to `PatchLayout::index` (`self.w != self.world_w`), removing `rem_euclid` / pole-reflection branches from `~1B` calls per build.
3. **Planar fast path with compact `1 bit / cell` visited mask in `DrainageNetwork::priority_flood_order`** (`crates/engine/src/erosion/drainage.rs`; since removed, as Pass 1 replaced it on large grids):
   - Checked an L2-resident `2 MB` bitset before touching `flood_rank`/`eff_m`/`filled_elev` and avoided `row_of_cell` lookups on interior cells.
4. **Planar fast path in `Talus::pass`** (`crates/engine/src/erosion/thermal.rs`):
   - Exploits uniform cell areas and constant cardinal/diagonal distances on planar grids, processing rows in parallel without `for_each_neighbor` / `cell_area_m2` lookups.
5. **Perimeter-only `Waters::close_lakes_at_edges`** (`crates/engine/src/regional/water.rs`):
   - Iterates only over the outer border instead of all `16.5M` cells.

### 3.3 Measured Before vs After (`18` threads, Apple M5 Pro, `--release`)

| Frame (`Detailed`, ~16M working cells) | Terrain Before | Terrain After | Terrain Speedup | Realms Before | Realms After | Realms Speedup | Combined Before → After |
|---|---:|---:|---:|---:|---:|---:|---:|
| **Earth Ukraine** (`600×450`, 3c / 100t / 256v) | `24.8 s` | **`18.8 s`** | **1.32× (-24%)** | `7,529 ms` | **`1,805 ms`** | **4.17× (-76%)** | **`32.3 s → 20.6 s` (1.57×)** |
| **Earth Alps** (`400×300`, 0c / 16t / 27v) | `26.3 s` | **`19.8 s`** | **1.33× (-25%)** | `739 ms` | **`438 ms`** | **1.69× (-41%)** | **`27.0 s → 20.2 s` (1.34×)** |
| **Earth France** (`800×600`, 4c / 168t / 273v, coastal) | `18.0 s` | **`13.3 s`** | **1.35× (-26%)** | `3,898 ms` | **`1,302 ms`** | **2.99× (-67%)** | **`21.9 s → 14.6 s` (1.50×)** |
| **Plates Ocean** (`800×600`, 5% land, `1024×512`) | `5.3 s` | **`2.5 s`** | **2.12× (-53%)** | `259 ms` | **`167 ms`** | **1.55× (-36%)** | **`5.6 s → 2.7 s` (2.07×)** |

- Combined wall clock for `Ukraine + Alps`: **`61.33 s → 42.82 s`** (`1.43×` faster), instructions retired down `20%` (`3.10T → 2.48T`), peak RSS unchanged (`2.86 GB → 2.87 GB`).
- All three `report.json` files matched baseline identically (excluding `build_ms`).

---

## 4. Remaining High-Reward Opportunities (Dedicated Future Sessions)

After the quick wins, **~80–85% of the remaining ~19–20 s build time** sits in four serial algorithms. Implementing them cleanly can bring a `Detailed` regional map + dense realms from **`~20.6 s` down to `~6–8 s` (~4–5× faster than baseline)**. Each should be implemented in its own focused session with dedicated determinism and equivalence tests.

### Pass 1: Parallel Tiled Priority-Flood for Planar & Spherical Grids (Barnes 2016) — **Shipped**
- **Target:** `crates/engine/src/d8/tiled_flood.rs` (shared by `crates/engine/src/erosion/drainage/mod.rs` and `crates/engine/src/hydrology/routing.rs`)
- **Implementation:**
  1. Unified `TiledTopology` supporting planar grids (`wraps = false`, open edges), unmerged spherical edit grids (`wraps = true`, antimeridian wrap), and polar-merged spherical `D8Geometry::from_grid` (`wraps = true`, uniform-merge latitude bands). Dispatches for grids `>= 65,536` cells (`>= 64` rows) with L2-sized tiles (`192` / `256` / `384`).
  2. **Stage 1 (parallel per tile, `~41 ms` at `16.5M`):** Barnes (2014) local Priority-Flood seeded from global outlets (`label = 0`) and perimeter cells (`1..=P`), deduplicating cross-watershed saddle edges in a compact open-addressed `EdgeMap`.
  3. **Stage 2 (serial CSR minimax Dijkstra, `~12.5 ms` at `16.5M`):** Solves exact global spill elevations on the compressed perimeter graph (including 8-connected diagonal 4-tile corners, antimeridian wrap seams, and polar band-transition seams).
  4. **Stage 3 (parallel band row write, `~1.4 ms` at `16.5M`):** Applies `filled[u] = max(local_filled[u], global_dist[label[u]])` (bit-for-bit identical to serial Priority-Flood) and drops tile-local buffers immediately.
  5. **Stage 4 (parallel flat-hop rank, `~8.5 ms` at `16.5M`):** Computes exact unweighted BFS hop distance on equal-`filled_elev` plateaus via `AtomicU32` per-tile BFS + seam relaxation, guaranteeing strictly acyclic D8 routing that is bit-for-bit invariant across tile sizes and thread counts (`1T` vs `18T`).
- **Measured Results (`18` threads, Apple M5 Pro, `--release`):**
  - **Regional maps (`16.5M` cells):** Priority-Flood per call dropped from **`~1,000 ms` (baseline) → `~63 ms`** (**~16× speedup**, `~0.64 s` across all 10 finest-level calls):
    - **Earth Ukraine:** terrain `24.8 s → 18.8 s → 10.5 s` (`2.36×` vs baseline; combined `32.3 s → 12.3 s`, `2.63×`).
    - **Earth Alps:** terrain `26.3 s → 19.8 s → 11.0 s` (`2.39×` vs baseline; combined `27.0 s → 11.4 s`, `2.37×`).
    - **Earth France:** terrain `18.0 s → 13.3 s → 8.0 s` (`2.25×` vs baseline; combined `21.9 s → 9.2 s`, `2.37×`).
    - **Plates Ocean:** terrain `5.3 s → 2.5 s → 2.3 s` (`2.30×` vs baseline).
    - Combined `Ukraine + Alps` wall clock: `61.33 s → 42.82 s → 25.60 s` (`2.40×` vs baseline), peak memory footprint unchanged at **`2.86 GB`**.
  - **Global Erosion (`erode-preview`, `2048×1024` work grid):** `1T` vs `18T` scaling **`3.06–3.71×`** with bit-identical erosion stats (`cordillera_mature`: `2,575 → 730 ms`, `cordillera_ancient`: `5,381 → 1,452 ms`, `procedural_ancient`: `6,915 → 2,263 ms`).
  - **Stage 5 World Hydrology (`4096×2048`, `8.4M` cells):** `route_hydrology` `973 ms (1T) → 339 ms (18T)` (**2.87×** across the full hydrology pass including serial lake basins & Kahn accumulation).
  - Verified bit-for-bit `filled_elev` equivalence vs serial, zero cycles, and tile-size invariance across planar, antimeridian, polar-band, all-land, and hydrology tests (`drainage/tests.rs`, `hydrology/routing.rs`).

### Pass 2: Parallel Tiled `plains::level_out` — **Shipped**
- **Target:** `crates/engine/src/regional/plains.rs` (`level_out_tiled`)
- **Implementation:**
  - Partitions planar grids into `~576×598` tiles (`8×6 = 48` tiles at `16.5M` cells; small grids are one tile) and solves the exact global `f64` shortest-path fixed point $H^*(v) = \max(h_0(v), \min_{u \in N(v)} (H^*(u) + \text{climb}(v) \cdot d(u, v)))$ using zero-`unsafe` `bytemuck` + `AtomicU64` over a shared `dist` buffer:
    1. **Round 0 (parallel per tile):** Tiles containing global outlets (coastal sea, open edges, or sinks) run monotone 4-ary `LevelQueue` Dijkstra strictly inside each tile.
    2. **Rounds `1..K` (parallel boundary relaxation):** Tiles adjacent to any changed tile scan only their perimeter cells for strictly lower cross-seam paths and re-relax locally until no perimeter cell improves anywhere.
    3. Converges to the unique mathematical `f64` fixed point — bit-for-bit invariant across tile sizes and thread counts (`1T` vs `18T`), preserving full 53-bit `f64` precision for `1.5e-7 m/m` main rivers and `climb == 0` lakes.
- **Measured Results (`18` threads, Apple M5 Pro, `--release`):**
  - **Earth Ukraine (`600×450`, `16.5M` cells):** terrain `24.8 s → 18.8 s → 10.5 s → 7.7 s →` **`5.2 s`** (`-2.5 s` vs Pass 3, **`4.77×`** vs baseline; combined `32.3 s → 7.0 s`, **`4.61×`**).
  - **Earth Alps (`400×300`, `16.5M` cells):** terrain `26.3 s → 19.8 s → 11.0 s → 8.0 s →` **`5.2 s`** (`-2.8 s` vs Pass 3, **`5.06×`** vs baseline; combined `27.0 s → 5.6 s`, **`4.82×`**).
  - **Earth France (`800×600`, `15.6M` cells):** terrain `18.0 s → 13.3 s → 8.0 s → 6.0 s →` **`4.5 s`** (`-1.5 s` vs Pass 3, **`4.00×`** vs baseline; combined `21.9 s → 5.8 s`, **`3.78×`**).
  - **Plates Ocean (`800×600`, `13.1M` cells, 5% land):** terrain `5.3 s →` **`2.2 s`** (`2.41×` vs baseline).
  - Combined `Ukraine + Alps` wall clock: **`61.33 s → 42.82 s → 25.60 s → 19.96 s → 14.73 s`** (**`4.16×`** faster overall); peak memory footprint **`2.90 GB`**.
  - `Standard` detail (`1T → 18T`): Ukraine **`11.8 s → 1.50 s`** (`7.86×`), France **`10.8 s → 1.47 s`** (`7.37×`) with bit-for-bit identical `earth_report.json`.
  - Verified bit-for-bit equivalence vs serial exact Dijkstra across tile sizes on multi-tile basins, flat lakes, high-altitude main rivers, 4-tile diagonal corridors, and random ocean/sink terrains (`regional::plains::tests`).

### Pass 3: Parallel Basin DAG Passes (`topo`, `incise`, `accumulate`, `discharge`, `lakes::decide`, `wetness`) — **Shipped**
- **Target:** `crates/engine/src/erosion/drainage/waves.rs`, `crates/engine/src/erosion/rivers/mod.rs`, `crates/engine/src/regional/{discharge.rs,lakes.rs,riverside.rs}`
- **Implementation:**
  1. **Zero-atomic parallel donor adjacency (`DonorGraph`):** Compact `1 byte/cell` D8 bitmasks on planar grids (branchless, zero bounds checks, replacing `donor_count: Vec<u8>` with zero net memory increase) and flat CSR `(offsets, donors)` on spherical grids.
  2. **Wavefront budgeted parallel DFS (`BasinWaves`):** Batches independent subtrees per wave (`<= 128` batches, dynamic `2,048 → 65,536` node budget) so tiny edge rivulets coalesce while giant single-trunk basins (such as the Dnieper or a single-outlet funnel) fan out within 1–2 waves across all cores. Waves pack directly into `flow.order` (Wave `W-1` down to Wave `0`, each chunk reversed to upstream → downstream) so sequential callers retain a valid global topological order with zero extra `order` buffer.
  3. **Parallel wave passes (zero `unsafe`, `bytemuck` + `AtomicU32`/`AtomicU64`):**
     - `accumulate_drainage_area_parallel` & `DrainageNetwork::sum_downstream`: upstream → downstream waves gathering donors in fixed D8 direction order (`0..8`) for bit-exact `1T` vs `18T` determinism.
     - `Rivers::incise`, `discharge::match_gauges::below`, and `riverside::wetness` (storing controlling river cell index directly in `near` with a chunk-local `NearWater` cache): downstream → upstream waves.
     - `lakes::decide` (at most 3 rounds): upstream → downstream gather waves + parallel `hollow.inflow_m3ps` exit summation.
     - `Rivers::settle` (`settling > 0`, global erosion only): keeps a headwaters-first Kahn BFS order so neighboring valleys sharing a bank settle symmetrically across longitudes.
- **Measured Results (`18` threads, Apple M5 Pro, `--release`):**
  - **Earth Ukraine (`600×450`, `16.5M` cells):** terrain `24.8 s → 18.8 s → 10.5 s →` **`7.7 s`** (`-2.8 s` vs Pass 1, **`3.22×`** vs baseline; combined `32.3 s → 9.5 s`, **`3.40×`**).
  - **Earth Alps (`400×300`, `16.5M` cells):** terrain `26.3 s → 19.8 s → 11.0 s →` **`8.0 s`** (`-3.0 s` vs Pass 1, **`3.29×`** vs baseline; combined `27.0 s → 8.4 s`, **`3.21×`**).
  - **Earth France (`800×600`, `15.6M` cells):** terrain `18.0 s → 13.3 s → 8.0 s →` **`6.0 s`** (`-2.0 s` vs Pass 1, **`3.00×`** vs baseline; combined `21.9 s → 7.3 s`, **`3.00×`**).
  - **Plates Ocean (`800×600`, `13.1M` cells, 5% land):** terrain `2.3 s` (`2.30×` vs baseline).
  - Combined `Ukraine + Alps` wall clock: **`61.33 s → 42.82 s → 25.60 s → 19.96 s`** (**`3.07×`** faster overall); peak memory footprint **`2.89 GB`**.
  - Verified bit-for-bit equivalence on a `256×256` single-outlet funnel + spherical globe (`drainage/tests.rs`) and bit-exact `1T` vs `18T` `earth_report.json` determinism.

### Pass 4: Remaining Regional Realms Parallelism — **Shipped**
- **Targets:** `crates/engine/src/realms/{display.rs,settlements.rs,travel/{mod.rs,steps.rs,search.rs},regional/{names.rs,trace.rs,project/{gates.rs,routes.rs},placement/graph.rs}}`
- **Implementation:**
  1. **Parallel `project_routes`:** Replaced temporary `travel.harbour` mutations with a non-mutating 2-slot `extra_harbours: [usize; 2]` override on `Trip` / `Travel`, added a generation-stamped reusable `CorridorBuf` (eliminating per-run `467 KB` `Vec<bool>` allocations and `.hypot()` calls), and traced all clipped world-route runs in parallel with per-worker reusable `Search` buffers.
  2. **Parallel 2-pass exact planar EDT (`farthest_from_edges_planar`):** Replaced full-grid serial `FloodQueue` Dijkstra in `regional::names::place_names` with a parallel Felzenszwalb & Huttenlocher (2012) multi-label Euclidean distance transform (parallel row runs + parallel column parabola lower envelopes) + parallel label-raster construction.
  3. **Settlement placement & `Search` micro-optimizations:**
     - Added `TRACK_PARENT: bool` const generic on `Search::explore` so `people_near` and `Spacing::around` skip `parent` writes across `43,000+` Dijkstra calls.
     - Overlapped `people_near` and `Spacing::around` via `rayon::join` whenever a non-stale candidate settles.
     - Extended `pop_stale_batch` to look ahead past non-stale entries (restoring them immediately after `reassess_batch`) so stale reassessment batches saturate all cores.
     - Used planar squared-distance bounds in `Spacing::around` and `apply_blocking`, and batched `Travel::mark_regional_road_steps` in `connect_towns`.
- **Measured Results (`18` threads, Apple M5 Pro, `--release`):**
  - **Earth Ukraine realms:** `7,529 ms (base) → 1,805 ms (QW) →` **`1,533 ms`** (`p: 180 → 105 ms`, `pl: 1,568 → 1,389 ms`; **`4.91×`** vs baseline; combined w/ terrain **`32.3 s → 6.7 s`**, **`4.82×`**).
  - **Earth France realms:** `3,898 ms (base) → 1,302 ms (QW) →` **`1,069 ms`** (`p: 198 → 108 ms`, `pl: 1,069 → 922 ms`; **`3.65×`** vs baseline; combined w/ terrain **`21.9 s → 5.6 s`**, **`3.91×`**).
  - **Earth Alps realms:** `739 ms (base) → 438 ms (QW) →` **`377 ms`** (`p: 128 → 95 ms`; **`1.96×`** vs baseline; combined w/ terrain **`27.0 s → 5.8 s`**, **`4.66×`**).
  - **Plates Ocean realms:** `259 ms (base) → 167 ms (QW) →` **`170 ms`** (`1.52×` vs baseline).
  - Exact settlement, footprint, route, fallback, and dry-boat counts preserved 100% identically across all four frames; peak memory footprint **`2.85 GB`**; verified exact planar EDT against brute-force Euclidean reference (`realms::display::tests`).

### Pass 5: Memory-Bandwidth, Peak RSS & Coarse-Level Polish — **Shipped**
- **Targets:** `crates/engine/src/erosion/{drainage/mod.rs,flow_width.rs,thermal.rs,rivers/mod.rs}`, `crates/engine/src/regional/{terrain.rs,water.rs,plains.rs,riverside.rs}`
- **Implementation (100% bit-exact, keeping `ROUNDS = 8` untouched):**
  1. **Peak RSS & buffer elimination (`~474 MB` trimmed at `16.5M` cells):**
     - `Builder::level` takes `coarse: Option<Surface>` by value, drops `base_m` early, applies `add_bumps` directly in place on `height_m` (no `132 MB` `bumps` or re-collected `height_m` allocations), and drops `coarse` (`~144 MB`) before `carve()`.
     - Added `Rivers::carve_in_place` so `regional/terrain.rs` (`settling == 0.0`) avoids allocating and atomically writing `132 MB` `lost_m` on every carving round (`1.06 GB` of wasted writes across 8 rounds).
     - Removed redundant `TalusScratch::before` (`66 MB`), recomputing `to_f32(*e - sea_level_m)` directly when applying the delta (saves `1.58 GB` of memory traffic across 8 rounds).
     - Omitted `D8Geometry::row_of_cell` (`33 MB × 2 = 66 MB`) on planar grids (`y = cell / w`) with a branchless L1-hot planar interior neighbor fast path.
     - Omitted `FlowWindow::gathered_raster_m2` (`66 MB`) on planar grids (`merged == 1`), gathering directly into `out` without an intermediate copy.
     - Dropped `Waters::level_m` (`132 MB`) via `release_levels()` once `terrain::build` finishes, and replaced `riverside::add_marshes`'s `132 MB` `Vec<f64>` copy with a compact `2 MB` `silted` bitset (zero alloc when empty).
  2. **Cached `FlowWindow::land_area_m2`:** Tracks a `1 bit/cell` (`2 MB`) `land_mask: Vec<u64>` updated in parallel and skips recomputing `land_area_m2`'s `sum_window` whenever no cell flipped between land and sea (`7/8` of regional carving rounds + unchanged global/tectonic rounds), with unit test `flow_window_land_area_cache_reuses_and_invalidates_on_single_cell_flip`.
  3. **Coarse-level Rayon threshold (`PAR_MIN_CELLS = 16_384`):** Added `.with_min_len(...)` / serial threshold across `drainage`, `flow_width`, `thermal`, `rivers`, `terrain`, `water`, and `plains` so tiny coarse levels (`0–2`) stay inline on the calling thread with zero thread-pool wakeup overhead.
- **Measured Results (`18` threads, Apple M5 Pro, `--release`):**
  - **Peak memory footprint (`Ukraine + Alps`):** **`2.85 GB → 2.48 GB`** (`maximum resident set size` `2.61 GB`, **`-370 MB` peak memory footprint**, page reclaims down sharply).
  - **Earth Ukraine (`Detailed`):** terrain **`5.0 s`** (`4.96×` vs `24.8 s`), realms **`1,493 ms`** (`5.04×` vs `7,529 ms`), combined **`6.5 s`** (**`4.97×`** vs `32.3 s`).
  - **Earth Alps (`Detailed`):** terrain **`5.1 s`** (`5.16×` vs `26.3 s`), realms **`391 ms`** (`1.89×` vs `739 ms`), combined **`5.5 s`** (**`4.91×`** vs `27.0 s`).
  - **Earth France (`Detailed`):** terrain **`4.3 s`** (`4.19×` vs `18.0 s`), realms **`1,055 ms`** (`3.69×` vs `3,898 ms`), combined **`5.4 s`** (**`4.06×`** vs `21.9 s`).
  - **Plates Ocean (`Detailed`):** terrain **`2.1 s`** (`2.52×` vs `5.3 s`), realms **`167 ms`** (`1.55×` vs `259 ms`), combined **`2.3 s`** (**`2.43×`** vs `5.6 s`).
  - **Combined `Ukraine + Alps` wall clock:** **`61.33 s → 14.21 s`** (**`4.32×`** faster end-to-end).
  - Verified bit-exact `earth_report.json` / `plates_report.json` match across all four frames and exact settlement/route counts.

---

## 5. Reproducible Benchmark Commands

```bash
cargo build --release -p aether-cli

# Dense inland plain (Ukraine) + rugged mountains (Alps)
/usr/bin/time -l target/release/aether-cli region-preview \
  --world earth --detail detailed --realms \
  --frame 49.0,33.0,600,450 --frame 46.7,9.0,400,300 \
  --out target/agent-reports/bench-earth

# Coastal + dense European realms (France)
target/release/aether-cli region-preview \
  --world earth --detail detailed --realms \
  --frame 47.5,2.0,800,600 \
  --out target/agent-reports/bench-france

# Ocean-heavy coastal frame on 1024x512 Plates world
target/release/aether-cli region-preview \
  --world plates --detail detailed --realms \
  --frame 15.0,10.0,800,600 \
  --out target/agent-reports/bench-plates
```
