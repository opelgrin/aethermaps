# Settlements and Routes

> **Status:** Draft — for review. Once accepted, it replaces [Settlements](settlements-and-realms.md#3-settlements) and [Routes](settlements-and-realms.md#4-routes) in Settlements and Realms, and unifies regional settlement placement and routing with the world model.

One coherent model for where people settle and how goods travel between them, shared across every scale: the cities of the world, the towns of a region, and its villages.

## Goals

- **Local sustenance and trade together.** Settlements live off local food and fishing, trade passing through them, or both. A busy entrepôt or pass station can thrive even where farmland is poor.
- **Every stretch leads from one place to another.** Goods change between cart and boat in a port, never on an empty beach.
- **One system across scales.** World cities, regional towns, and regional villages follow the same placement, trade, and routing rules—differing only in physical spacing and minimum size.
- **Resolution-independent physics.** Every distance, radius, and width is in physical units (`m`, `km`, `days`, `m³/s`, `people`). Where fine terrain exists, coarse travel grids decide topology while fine geometry places settlements and draws lines.
- **Traffic decides what a route is.** Route hierarchy comes from traffic on one common scale, not from which kind of place a route joins.
- **The world leads.** A regional map adds to the world's cities and routes and never alters them.

Out of scope here: winds, currents, and seasons (Roadmap Step 4); resources and trade goods (later Resource layer, which will plug cleanly into the same sustenance model as a third term alongside food and trade); and routes drawn by hand.

## Why a unified redesign

Today's settlements and routes were built across several steps and show four structural cracks:

1. **Settlements only see local food.** Placement requires local rural carrying capacity (`people_near >= 65,000`), and trade growth is strictly multiplicative (`1.0–1.5×`). A barren coast, strait, isthmus, or desert oasis (`0 × 1.5 = 0`) can never sustain a city no matter how much trade wants to cross it.
2. **Routes mix land and water and guess their kind afterwards.** Boats can land on any beach for `1 day`, and `describe` names the whole route after whichever mode has the most kilometres. Inland cities get "sea routes" that start with `30–150+ km` walks over dry land, and regional maps inherit those hidden walks or force boats over land with `PORTAGE_DRAG`.
3. **Four separate routing systems.** World cities and regional towns use `connect_with_config`, villages use a traffic-free tree (`connect_spurs`), and regional projection maintains separate `trace_road` and `trace_waterway` tracers. Every route is smoothed and drawn independently, producing parallel double-lines and disconnected valley villages.
4. **Coarse cells hide sub-cell geography.** Regional coarse travel cells (`300–1,200 m`) treat a cell containing both a `400 m` river and `700 m` of dry bank as one binary state, while the `8 √Q m` river width exists only in the shader—placing cities, towns, footprints, and roads directly inside wide rivers.

## Core principles

### 1. Physical units and coarse-vs-fine separation

- **No cell-count rules.** Spacing, market radii, trade horizons, clustering radii, river widths, and corridor widths are expressed in `days`, `km`, or `m`. Any radius used at world scale must be large enough to work cleanly on the default `1024×512` grid (`~39 km` equatorial cells) as well as `4096×2048` (`~10 km`).
- **Topology on the travel grid, placement on fine terrain.** On regional maps (and merged polar world cells), a single coarse travel cell can hold both water and dry bank, or both a river channel and a road corridor. `Ground` carries sub-cell metadata where fine terrain exists:
  - wetted river channel mask (from `8 √Q m`) distinct from dry buildable riverbanks;
  - fine coastline / land-fraction cues so coastal routes do not clip headlands;
  - fine river centerlines for snapping riverboat routes.
- **Extensible sustenance.** A settlement's sustainable population is the sum of independent physical sources:
  $$P(i) = P_{\text{local}}(i) + P_{\text{trade}}(i)$$
  (Later, resource towns such as mines, quarries, and salt works simply add $+ P_{\text{resource}}(i)$ with no change to placement or routing.)

### 2. Travel and waterways

One `Travel` graph serves catchments, settlements, and routes across globe and planar maps, with five cleanups:

- **Ports-only mode switching for routes.** Boarding and landing happen only in ports (`is_port`). Catchments (`Division` for provinces) keep free landing so small islands and fishing coasts still belong to their nearest city.
- **Consistent port adjacency.** Both `is_port` and coastal boarding/landing use 4-way cardinal (`StepKind::Side`) water adjacency—never diagonal corner jumps—plus navigable rivers (`≥ 300 m³/s`, or dry banks directly bordering a wetted navigable river channel on fine regional grids).
- **Separate land and water searches.** Route neighbour discovery and leg tracing run strictly **land-only** (never entering open water or river-boat nodes) or **water-only** (starting and ending at ports, traversing only open water and navigable rivers). A leg is therefore pure-mode by construction and can never sneak ashore at an intermediate port.
- **Realistic port turnaround (`boarding_days`).** Pre-industrial seagoing vessels need roughly half a day at each end to load, clear, and wait on tide (`~0.55 days` at sea/lake ports; `~0.25 days` at river wharves, where barges tie up directly). With `30 km/day` land and `100 km/day` coastal sailing, this single physical constant naturally produces the right mode split across every scale without parallel-edge clutter:
  - Flat regional coasts (`10–45 km` between towns/villages): **road** beats boat (`~0.3–1.5 d` vs `~1.2–1.55 d`), giving continuous coastal roads.
  - Steep fjords, rugged headlands, bays, and straits: **boat** beats the detour or cliff climb, giving ferry and coastal boat legs.
  - World inter-city coasts (`200–300 km`): **shipping lanes** (`~3.1–4.1 d`) beat land (`~7–10 d`), while regional maps fill in the minor coastal road between towns when zoomed in.
  - Great rivers: world cities (`150–300 km`) ship by **riverboat**, while regional towns (`35 km`) use **riverside roads**.
- **Roads and river valleys in `Travel`:**
  - Road speed bonuses (`1.5×` main, `1.3×` common/regional) apply to `StepKind::Long` (16-direction) steps as well as cardinal/diagonal steps (stamping intermediate `via` cells or edge flags), so new roads actually merge onto existing highways instead of running parallel beside them.
  - The river-valley foot bonus (`1.2×` speed, softened climate drag) applies to dry **bank** steps alongside a river, never pulling regional roads into wide river channels.

## Settlements: local sustenance and trade

### What sustains a settlement

Every settlement—world city, regional town, or regional village—draws population from two sources:

1. **Local sustenance ($P_{\text{local}}$):** the tier's urban share of the rural people in its catchment (`0.10` for world cities, `0.08` for regional towns, `0.22` for regional villages), fed by local farming, floodplains, herding, and fishing.
2. **Trade sustenance ($P_{\text{trade}}$):** urban residents supported by imported food paid for by trade passing through or transshipping at the settlement:
   $$P_{\text{trade}}(i) = k_{\text{trade}} \cdot \frac{T_{\text{eff}}(i)^{\beta}}{1 + (T_{\text{eff}}(i) / T_{\text{sat}})^{\beta}}$$
   where:
   - $T_{\text{eff}}(i)$ is the settlement's effective trade activity on the unified traffic scale. Goods **changing mode** at a port (land ↔ water) carry full transshipment weight (`2×`—warehouses, docks, shipwrights, merchants); transit trade through junctions (degree `≥ 3`), passes, river crossings, border crossings, and oases carries `1×`; simple dead-end or pass-through plain stops carry a smaller share (`0.25×`).
   - $\beta \approx 0.55$–$0.65$ gives sub-linear scaling across four orders of magnitude—from a `50`-person fishing cove to a `300,000`-person maritime capital—using **one** formula across all tiers, with a high saturation ceiling ($T_{\text{sat}}$) so mega-hubs stay at pre-industrial scale.
   - $k_{\text{trade}}$ is proportional to the tier's `spacing_days` (calibrated at the world default of `9 days`). The same cargo passes more places on its way where they stand closer together, so each lives off a smaller part of the trip.

### Population conservation

- **World map:** Local rural carrying capacity `people[cell]` feeds the countryside and each city's $P_{\text{local}}$. Each city's $P_{\text{trade}}$ represents urban population fed by grain/food imported across the trade network. A province's population is therefore its non-city rural population plus its cities' full populations (`rural_outside_cities + sum(P_local + P_trade)`), guaranteeing `sum(city.population) <= province.population` even for a barren-coast entrepôt (like Aden or Hormuz) whose surrounding desert feeds nobody.
- **Regional map:** Reconciled rural habitability matches the in-frame world land capacity as today. An in-frame world city deducts only its **$P_{\text{local}}$** from the surrounding countryside's rural budget; its **$P_{\text{trade}}$** lives inside its urban footprint without artificially emptying nearby farmland of towns and villages. In every province inside the frame:
  $$\underbrace{\sum (P_{\text{local}} + P_{\text{trade}})}_{\text{world cities}} + \sum \text{towns} + \sum \text{villages} + \text{dispersed rural} = \text{in-frame land capacity} + \sum P_{\text{trade}}(\text{world cities})$$
  On a barren desert coast, a `20,000`-person trade port gets its full `20,000`-person urban footprint and `0` surrounding rural villages; in a fertile delta, a trading metropolis still has thriving market towns and villages in its hinterland.

### Two-step placement at every tier

Each tier (World Cities, Regional Towns, Regional Villages) runs the exact same two-step rhythm:

#### Step A: Land-sustained placement

Greedy catchment depletion, best site first, as today:
- Uses terrain travel spacing (`spacing_days`), physical floor (`closest_share`), minimum local catchment (`fewest_people`, corresponding to `P_min(tier) = tier_share × fewest_people`), and physical site bonuses (`RiverMouth`, `Confluence`, `HeadOfNavigation`, `ShelteredCoast`, `LakeShore`, `Pass`, `River`, `Coast`, plus on regions `RiverCrossing`, `Crossroads`, `BorderCrossing`, `Waystation`, `Roadside`, `LakeOutlet`, `FishingCove`, `Oasis`, `MarshEdge`, `ValleyMouth`, `Pasture`).
- User-fixed settlements come first; locked realms, unbuildable terrain (`Sea`, `Lake`, `Pan`, `Marsh`, cliffs, wetted river channels), urban footprints, and frame margins are closed.
- Regional towns keep the border-river twin-town rule (world-city exclusion does not cross a province/realm border river onto the opposite bridgehead bank).

#### Step B: Trade-sustained placement (solving bottlenecks)

After Step A, run one exploratory trade pass over the current places (with free landing allowed on shores and barren corridors open) and tighten mixed/long links. This reveals two kinds of trade bottlenecks:

1. **Port bottlenecks (land ↔ water transfers):**
   - Wherever a kept exploratory route changes between land and water (sea, lake, or navigable river) outside an existing port, its traffic counts for that shore.
   - **Clustering:** Shores within `cluster_days` (`~0.3 × spacing_days`, e.g. `~2.5 days` / `75 km` world, `~0.45 days` towns, `~0.15 days` villages) **both by land and by water** count together, busiest first.
     - Points along the same bay merge into one candidate.
     - Opposite sides of a narrow **isthmus** are far apart by water, so they stay separate → one port on each sea with a road between them.
     - Opposite sides of a narrow **strait** are far apart by land, so they stay separate → ferry ports on both shores.
2. **Barren-corridor bottlenecks (oases & mountain passes):**
   - Wherever a kept exploratory land route runs across unsettled ground for longer than `1.5 × spacing_days` without an intermediate settlement (e.g. a desert caravan track or trans-mountain pass), divide the corridor into `floor(days / spacing_days)` middle bands and record its traffic for the best buildable land site in each band (`Oasis`, `Pass`, `River`, `RiverCrossing`, `LakeShore`, `ValleyMouth`, or plain waystation).
   - Corridor candidates within `cluster_days` by land merge, busiest first.

**Viability rule (unified for both kinds):**
Found a normal settlement of the current tier at a candidate bottleneck if either:
1. **Trade sustains it:** $P_{\text{local}} + P_{\text{trade}} \ge P_{\min}(\text{tier})$ (the exact same minimum settlement size as Step A—no arbitrary port-traffic quantile and no fixed `2,000`-person floor); **or**
2. **Maritime connectivity (ports only):** without it, a group of settlements would be cut off from settlements they can reach by water in the exploratory pass. Resolved greedily (Kruskal-style): compute connected components on the **ports-only** graph (including trade-viable ports already accepted), then walk remaining exploratory routes in descending traffic order and found the unbuilt shore(s) on any route whose endpoints are still in different components. (This cleanly handles multi-shore islands—founding one port, not three—and pairs of portless islands that need both shores together.)

**Site choice and spacing:**
- Pick the best buildable, open (non-locked, outside footprints/margins) cell within `cluster_days` of the bottleneck using the tier's normal physical site scorer (so a port naturally chooses a nearby `RiverMouth` or `ShelteredCoast` over an open beach, and a corridor stop chooses an `Oasis` or `Pass`).
- **No `SiteKind::Harbour`:** the new settlement keeps its real physical `SiteKind` (`ShelteredCoast`, `RiverMouth`, `Coast`, `LakeShore`, `River`, `Oasis`, `Pass`, `Waystation`, etc.). A port is simply a settlement with `is_port = true`.
- **Spacing:**
  - A new **port** keeps away from other ports that are within `closest_share × spacing_days` **both by land and by water** (so inland cities like Rome do not block nearby Ostia, and ports on opposite sides of a narrow isthmus or strait do not block each other).
  - A new **corridor hub** keeps away from all existing settlements by the normal `spacing_days` land spacing.
- After the final ports-only route pass, any newly founded trade-born settlement whose final kept routes give it zero boat legs (for a port) or zero transit legs (for a corridor hub) and $P_{\text{local}} < P_{\min}$ is pruned.

**Editing rules:**
- A trade-born settlement is an ordinary city, town, or village—it has a name, can be renamed, moved, promoted, or removed.
- **Update** (recompute) at both world and regional scale never runs Step B; it keeps the existing settlements and recomputes routes and $P_{\text{local}} + P_{\text{trade}}$. A removed port or waystation returns only on **Generate**.
- **Locked realms** never receive new Step B settlements.

## Routes: one network across every scale

### Places, legs, and journeys

- A **place** is a world city, regional town, or regional village. A place on the sea, a lake, or a navigable river is a **port**.
- A **leg** joins two places and travels either **by road** (`Way::Road`) or **by boat** (`Way::Boat`). A boat leg joins two ports and never enters dry land except at its two port endpoints. A road leg never enters water (ferries and fords across rivers belong to the road and pay crossing time, as today).
- A **journey** is a chain of legs (e.g. cart from inland city to port, ship to another port, cart onward).
- **River mouths and lakes are not mode changes.** One boat leg can sail continuously across `river → sea`, `river → sea → river`, or `river → lake → river`. The leg records a compact list of water-kind spans (`River` vs `OpenWater` for sea and lakes) along its polyline so rendering switches style cleanly at every mouth or lake entry.
- **Junctions are not places.** A track or branch that joins an existing road still ends logically at the next place; [Shared stretches](#shared-stretches) ensures only the new spur is drawn separately.

### Joining places (`connect`)

The same pipeline runs once for each tier:

| Pass | New places | Pre-existing (locked in) | Step B spawns |
|---|---|---|---|
| World | cities | – | cities |
| Region, first | towns | world cities, gates, world legs | towns |
| Region, second | villages | all of the above | villages |

Towns are placed and joined before villages are placed, so villages see both world and town roads when choosing sites.

1. **Neighbours (land-only + water-only):**
   - Run one multi-source land-only search from all places (new and old) and one water-only search from all ports (new and old).
   - For each pair of places `(a, b)` that meets within `trade_days`, keep the faster candidate leg (avoiding parallel road+boat clutter on the same pair; realistic port turnaround ensures flat coastal towns connect by road while bays, fjords, and world coasts connect by boat).
   - Pre-existing legs from higher tiers are always included unchanged.
2. **Gates (regional passes):**
   - A world leg that crosses the regional frame edge ends in a **gate** on that edge.
   - Each gate inherits its world leg's `Way` (`Road` or `Boat`) and snaps along the frame edge (within the corridor) to the nearest land cell (for a road gate) or water/navigable-river cell (for a boat gate), so detailed coastline bends never strand a gate on the wrong surface.
   - In the traffic graph, each external world city beyond the frame is represented as **one virtual node** (with that city's population) connected to each of its frame-edge gates by a virtual edge carrying the remaining travel days outside the frame. This prevents double-counting when two roads exit toward the same outside city.
   - Regional `trade_days` is wide enough (`~18–25 days` for towns; tuned shorter for villages only if profiling needs it) that external world cities beyond gates contribute real traffic to regional highways.
   - Any regional leg ending at a gate records the external `WorldCity(id)` as its logical endpoint.
3. **Traffic (one scale, loop-friendly):**
   - Every pair `(u, v)` within `trade_days` trades along the fastest chain of legs in one unified unit (`REFERENCE_POP = 100_000`, `TRADE_SCALE_DAYS = 6.0`):
     $$\text{trade}(u, v) = \frac{(P_u / P_{\text{ref}})^{\alpha} \cdot (P_v / P_{\text{ref}})^{\alpha}}{(1 + t_{uv} / t_{\text{scale}})^2}$$
   - Using mild population dampening ($\alpha \approx 0.75$–$0.85$ instead of `1.0`) prevents a `200,000`-person capital from dwarfing `400`-person villages by `500×`—so tangential village-to-village and town-to-town loop shortcuts are not crushed below `LOCAL_KEEP_SHARE` into purely radial star trees.
   - Busy land links get their road speed boost (`1.5×`), and traffic is shared out once more.
4. **Selection:**
   - Pre-existing legs always stay.
   - Of the new legs, keep the maximum spanning forest (so no reachable component splits, fixing today's disconnected valley villages), then keep loop-closing legs that carry at least `LOCAL_KEEP_SHARE` (`0.25`) of their quieter endpoint's busiest link and beat existing routes by at least `DETOUR_RATIO` (`1.55×`).
5. **Trace (`trace_leg`):**
   - One tracer handles world tightening, regional legs, and re-tracing world legs on regional terrain.
   - Always strictly land-only (`Way::Road`) or water-only (`Way::Boat`), preferring existing roads and bridges (including `StepKind::Long`).
   - For world legs re-traced on a regional map: searches inside a physical corridor (`60 km` roads, `40 km` boats) between snapped ports/gates, relaxes the corridor if detailed terrain blocks it, preserves steep-gorge navigable-river continuity (and allows a modest regional discharge margin, e.g. `0.5 × navigable_m3ps`, when re-tracing an existing world river leg), and counts any hard fallback in preview reports (target: `0`).
   - **River centerlines:** along navigable rivers on a regional map, boat legs snap onto the fine-grid river polyline (with a short clean approach to bank-side ports) rather than zigzagging across `300–1,200 m` coarse travel cells.
   - **Coast-safe smoothing:** smoothing guards both endpoints and segment midpoints against fine coastlines on regional maps (and raster water on the world map) so sea legs never clip capes and roads never dip into bays.
6. **Levels:**
   - Traffic lies on one common scale everywhere:

     | Level | By road | By boat (river) | By boat (sea / lake) | Comes from |
     |---|---|---|---|---|
     | `Main` | main road | main river route | shipping lane | world |
     | `Common` | road | river route | boat route | world, region |
     | `Minor` | track | local river | local boats | region |

   - **World pass (`Main` vs `Common`):** top `28%` within each city's `30`-day trade horizon (above a global median floor), comparing roads with roads and boats with boats.
   - **Regional passes (`Common` vs `Minor`):** assigned once, after the village pass, for all regional town and village legs together (until then, town legs count as `Common` roads so villages settle along them).
   - Instead of a pure frame-local `28%` quantile—which demotes `70%` of town highways to invisible tracks on a `2000 km` region (`243` towns, `64` villages) and promotes tiny footpaths in a hamlet-only wilderness—regional `Common` promotion uses a **world-anchored traffic floor** (e.g. a fraction of the world's median `Common` road/boat traffic, combined with local prominence). Busy town roads stay `Common` at `2000 km`, busy village-to-city feeders can rise to `Common`, and quiet tracks stay `Minor` everywhere.

### Shared stretches

Legs frequently share cells—for instance roads converging on a city or mountain pass, village spurs meeting a highway, or sea lanes leaving a harbour.

- After `trace_leg` produces cell paths for all legs (separately for `Way::Road` and `Way::Boat`), build a merged undirected edge graph, splitting chains at places, gates, junctions (degree `≠ 2`), level changes, and river↔open-water transitions.
- Smooth each unique **stretch** once with its endpoints fixed (just like `borders/net.rs` does for province borders).
- Each logical `Route` keeps its full endpoints, `way`, `level`, `days`, `traffic`, and full polyline (assembled from its smoothed stretches, so inspectors and world→region projection always have complete routes).
- For rendering, each unique stretch is emitted **once** at the highest `Level` of the legs using it—eliminating parallel double-lines, alpha darkening from overdraw, and mismatched dashes on tracks and sea routes.

## Regional geometry and wide rivers

The drawn width of a river ($w = 8\sqrt{Q}\text{ m}$, half-width $4\sqrt{Q}\text{ m}$, so `800 m` wide at `10,000 m³/s`) is moved into Rust and generated for the WebGL shader and CLI renderer, like palette colours.

On regional maps, `RegionalSurface` derives a fine-grid **wetted channel** mask around fine river centerlines (for rivers whose drawn half-width exceeds half a fine cell, or `≥ ~100 m` wide):

- **Settlements on dry banks:** World-city snapping and regional town/village snapping treat wetted river cells as non-buildable water, placing settlements cleanly on the dry bank just outside $4\sqrt{Q}\text{ m}$.
- **Bank-aware river ports:** Because a bank-side settlement sits off the 1-cell D8 discharge centerline, `is_regional_port`, `snap_world_cities` (checking `city.is_port` directly), and river `SiteKind` scoring recognize dry cells immediately bordering a wetted navigable river channel as river ports.
- **Urban footprints leave the river free:** Footprint flood-fill never claims wetted river cells (removing brown urban fill from inside wide rivers); on interior rivers (same province on both banks) it can still bridge across to the opposite bank with a bridge cost so cities organically straddle both banks with clear water between them.
- **Single-bank roads and clean bridges:**
  - `Travel` moves the foot valley bonus onto dry bank cells beside the river rather than river-channel cells.
  - Because medium/large regions (`coarse_cell_m = 600–1,200 m`) can fit a `400 m` river inside a single coarse cell, `trace_leg` resolves river-adjacent road polylines on the fine grid with **bank-side tracking**: a road stays outside $4\sqrt{Q}\text{ m}$ on one consistent bank (chosen by its endpoints) and crosses perpendicular to the river centerline only once when start and end lie on opposite banks.

## Data, UI, and persistence

| Item | Now | New |
|---|---|---|
| World & regional route | `RouteKind` (4) + `RegionalRouteKind` (4) | One record: `way: RouteWay` (`Road` \| `Boat`), `level: RouteLevel` (`Main` \| `Common` \| `Minor`), `water_spans` (for `Boat`) |
| Regional route endpoints | `WorldCity`, `Regional`, `RoadJunction` | `WorldCity(u32)` or `Regional(u32)` (gates map to their external `WorldCity`) |
| Settlement population | `population` | `population` + `trade_population` (so `P_local = population - trade_population` is exact for regional conservation and inspector breakdown) |
| Site kind | `SiteKind` | Unchanged (no `SiteKind::Harbour`; trade-born cities keep their real geography) |
| Drawn geometry | Each `Route` drawn directly | Deduplicated smoothed stretches emitted at max `Level` (roads and boats) |

### On the map and in the inspector

- **Line styling:**
  - **Road:** `Main` = thick dark solid; `Common` = medium solid; `Minor` = thin dashed (fades in on regional zoom).
  - **Boat on river:** solid river-blue, width by `Main / Common / Minor` (`Minor` fades in on regional zoom).
  - **Boat on sea / lake:** dashed sea-blue with edge, width by `Main / Common / Minor` (`Minor` fades in on regional zoom).
- **Legend key:** Main road, Road, Track, River route, Sea route (*Regional road* and *Village track* are retired).
- **Inspector:** Shows physical `SiteKind` plus what sustains the place—e.g. *"Sheltered coast · 18,400 people (mostly trade, linked to Benor)"* or *"River confluence · 124,000 people (farmland & trade)"*—deriving the primary trade partner dynamically from current routes so renames and deletions never go stale.
- **Provinces and realms:** Ask whether a boat leg has any `OpenWater` (sea or lake) span instead of `kind == RouteKind::Sea`, so river-into-strait legs properly connect provinces and realms across water.

### Persistence schema

Because realms and regional realms have not merged to `main` yet, both `realms/index.json` (`REALMS_SCHEMA_VERSION`) and `regions/<id>/realms.json` (`REGIONAL_REALMS_SCHEMA_VERSION`) evolve in place at version `1` with no v1→v2 archive migration. Existing `.aether` projects from `main` omit these optional entries and load unchanged.

### Code impact

| Stays | Changes | Goes |
|---|---|---|
| `TravelGrid`, `Search`, `habitability` | `Travel`: ports-only route mode, `Side`-only boarding, `StepKind::Long` road bonus, bank valley bonus | `describe` majority rule |
| catchments, provinces, realms, borders | `settlements.rs` + new `bottlenecks.rs`: unified `P_local + P_trade` & Step B placement | `connect_spurs` |
| coast-safe smoothing (upgraded with midpoint/fine-coast guard) | `routes.rs`: unified `connect`, virtual-city gates, `trace_leg`, shared stretches, world-anchored levels | `trace_road`, `trace_waterway`, `PORTAGE_DRAG` |
| `UrbanFootprint`, `Namer`, editing/undo | `regional/surface.rs` & `project.rs`: `8 √Q m` wetted channel, bank-aware ports, single-bank roads | `RegionalRouteKind`, `RoadJunction` |

## Build order

Each phase is its own PR, verified with synthetic tests, `just check-all`, and visual inspection of `realms-preview` and `region-preview --realms`.

1. **World settlements & routes:** `RouteWay`/`RouteLevel`/multi-span `Boat`, `Side`-only ports, land-only + water-only searches, `P_local + P_trade` sustenance, Step B trade-born placement (ports + barren corridors), shared stretches, updated archive schema (in place at v1 for world + regional), and updated map/inspector UI. (Regional maps temporarily keep their existing road/track generator emitting the new record.)
2. **Regional unified routing:** run towns and villages through `connect` + Step B, external-city virtual gates with edge snapping, population-dampened trade for loops, world-anchored `Common`/`Minor` levels, unified `trace_leg` with fine river centerlines and fine-coast guards, and shared stretches across world + regional legs.
3. **Wide rivers & bank geometry:** Rust river-width (`8 √Q m`) generated for shaders and CLI, wetted-channel mask on regional maps, bank-side placement & footprints, bank-aware river ports, and single-bank roads with clean perpendicular bridges.

## Verification

### Synthetic tests

- **Pure modes:** A road leg never enters water; a boat leg never enters land except at its two port endpoints (even when an intermediate port lies along the way). Every leg ends in a place (or external world city via a gate), and every boat leg ends in two ports.
- **Port bottlenecks:**
  - A rich inland city behind an empty coast, across from an island, spawns a coastal port (`Coast`/`ShelteredCoast`/`RiverMouth`, `is_port = true`) sustained by `P_trade`, joined by one road leg and one boat leg.
  - A quiet inland city that can reach an existing port by road spawns no new port.
  - A portless island (and a pair of portless islands) gets the minimum port(s) needed for connectivity, not redundant ports on every beach.
  - A narrow isthmus (`< 100 km` wide) with heavy cross-sea trade gets one port on each sea and a road between them; with light trade, ships sail around.
  - A narrow strait (`< 100 km` wide) allows ports on both opposing shores.
- **Barren-corridor bottlenecks:** Two rich cities separated by a wide desert with an oasis (or a mountain range with a pass) spawn a trade-sustained oasis/pass hub when traffic supports `P_min`, and none when traffic is weak.
- **Waterway continuity:** A boat leg runs `river → sea → river` (and `river → lake → river`) without needing a port at either mouth, recording all water-kind spans.
- **Loops near capitals:** Villages in a ring around a hill—even right beside a large world city—form loops rather than collapsing into a radial tree.
- **Regional coastal balance:** Flat coastal regional towns connect by coastal road; fjord/bay towns connect by boat; world cities along the same coast keep their offshore shipping lane.
- **Scale & edits:** Identical places on globe and flat maps yield the same network; `Update` on an unchanged world changes nothing; removed trade-born cities stay away until `Generate`; locked realms gain no new cities; `P_local + P_trade` conservation holds in every province on both world and regional maps.
- **Wide rivers:** Zero settlements or urban footprints overlap wetted river channels (`≥ 200 m` wide), bank-side river cities remain ports, and roads along a wide river stay on one bank and cross straight once.

### Engineering and visual gates

- **Zero dry-land boat legs & zero trace fallbacks:** Reported automatically by `realms-preview` and `region-preview --realms` across Earth, the three fantasy worlds, and `plates`.
- **City count & stability:** At most `~8–10%` more world cities than today; the largest 30 cities stay stable across `1024 / 2048 / 4096` edit resolutions.
- **Speed:** `~1 s` at `1024×512` and `≤ 10 s` at `4096×2048` (tightening only mixed/long links in the exploratory pass to stay within budget); `≤ 1.5 s` for a `Standard` region.
- **By eye:** Inspect `realms-preview` and `region-preview --realms` across coasts, wide rivers, archipelagos, narrow isthmuses, desert corridors, `200 km` valleys, and `2000 km` regions (verifying no double parallel lines, legible town roads at `2000 km`, clean village loops, and bank-aligned wide rivers).

## Open calibration questions

- **Trade-population curve ($k_{\text{trade}}, \beta, T_{\text{sat}}$):** Calibrate on Earth, `plates`, and the three fantasy worlds so existing fertile hubs keep roughly today's `+10–50%` trade boost, major empty-coast/isthmus/oasis bottlenecks naturally cross `P_min` (`~6,500`), and desert entrepôts land at plausible pre-industrial sizes (`10k–40k`).
- **Population dampening ($\alpha \approx 0.75$–$0.85$):** Tune against both world trunk-road hierarchy and regional village loops next to capitals so loops form cleanly without turning dense plains into triangulated meshes.
- **Regional `Common` traffic anchor:** Calibrate the world-anchored floor between `200 km` and `2000 km` regions so town networks stay visible on large maps while quiet back-lanes remain tracks.
