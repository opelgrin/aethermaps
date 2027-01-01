# Settlements and Realms

> **Status:** Built — Steps 1–2 complete. The [border brush](#editing) waits until later steps are done, and is only built if missed. [Settlements and Routes](settlements-and-routes.md) (draft) proposes a unified replacement for Sections 3 and 4. See [findings](#findings-of-the-prototype).

Place cities, routes, provinces, and realms where the simulated world makes them plausible, then let the user rename and change them.

## Goals

- **Explainable.** Every city, road, and border has a reason that can be seen on the map: a river mouth, a pass, a ridge.
- **The user has the last word.** Generating again never undoes what the user named, moved, or assigned.
- **A start, not an answer.** The result is a believable setting to build on. Earth is a rough check only.

### Scope

This spec covers the first two steps in full: a **prototype** in the CLI, and **viewing and editing** on the world map. For regional maps it only sets [ground rules](#rules-for-regional-maps).

Later, and not specified here:

- Towns, villages, and minor roads on regional maps (their own spec).
- Shipping lanes that follow winds and currents.
- Labels, borders, and routes in exports.
- Cultures with name styles of their own.

Last of all, and only if it is missed by then: the border brush, described under [Editing](#editing).

Out of scope altogether: simulated history, wars, and economies. Goods wait for the soil and resource layer.

### Changes from the roadmap

- **Sea travel comes first, in a simple form.** Without it, the archipelago world has no routes and ports mean nothing. Winds and currents still come later.
- **Generated names come with the map,** in one plain style. A map of "City 17" and "Realm 3" feels unfinished.
- **Edit resolutions need not agree on everything** ([why](#starting-point)).

## Starting point

- **World cells are coarse.** A default cell is about `39 km` wide, so a province of `100,000 km²` has only about 65 cells. Narrow straits and passes can be missing. States of `100 km` need a `4096×2048` world.
- **Rivers differ between edit resolutions,** so cities will too. Between `1024×512` and `2048×1024`, on the supercontinent and cordillera worlds, 72 of 81 river mouths from `600 m³/s` on the coarser map have one within `100 km` on the finer map, but only 54 have one with a similar discharge. From `2000 m³/s`, it is 35 and 26 of 36.
- **Monthly climate is cheap to go through again.** The full 12-month pass takes about `0.1 s` at `2048×1024` and `0.3 s` at `4096×2048`. Keeping all months would take `768 MB` at the largest size.
- **A grid for travel exists.** `D8Geometry` crosses the date line, merges the narrow cells near the poles, and also supports flat open-edge maps (`D8Geometry::planar`). It never steps across a pole, so the travel grid has to add cross-pole links.
- **Undo only knew terrain and plates** before this feature, and regional maps have none.

## How it works

Everything depends only on the simulated world, the settings, and the [user's edits](#editing). It requires an up-to-date simulation. The code lives in `crates/engine/src/realms/` and reads the climate, hydrology, and terrain; none of them know about it.

Habitability, travel cost, and settlement/route algorithms take physical inputs over a shared grid abstraction (wrapped globe or flat open-edge map), so regional maps can reuse the same model later.

The setting is **pre-industrial**: people live off the land around them, and goods move by foot, cart, and boat.

The numbers below are the ones the prototype settled on. The code in `crates/engine/src/realms/` has the rest.

### 1. Habitability

How many people the land can feed, in `people/km²`. It uses the continuous fields, never biome or Köppen classes, whose hard edges would show.

- **Farming** adds up the months in which crops grow. A month counts by its warmth (nothing below `5 °C`, full from `16 °C`, with heat stress above `25 °C`) times its water (actual over potential evaporation, from the soil moisture of the simulation; crops wither below `0.35` and lack nothing from `0.8`). At least ~`3`–`4.5` warm months are needed to ripen a grain crop; longer seasons feed more with diminishing returns. At most `40%` of level land is farmland.
- **Soils washed out** by sustained tropical heat (`16`–`23 °C+`) and heavy rain (`4`–`8` hot wet months) lose up to `85%` of their fertility, so perennial equatorial rainforest is not the most crowded land while cool-winter temperate plains and short monsoon seasons stay fertile.
- **Herding** supports up to about `0.6 people/km²` where farming fails but some grass grows.
- **Steep land** feeds fewer. Steepness is measured over a fixed distance on the ground, so that finer worlds are not steeper.
- **Rivers water their floodplain,** which feeds about `200 people/km²` where the growing season is long enough to ripen crops (`3`–`6.5` warm months, so Arctic snowmelt rivers do not form Nile-like strips). Its width follows the rule of regional maps (`150 √Q` metres to either side, about `8 km` for the Nile, `15 km` at most) and starts at rivers of `100`–`300 m³/s`, since every cell drains some water. Its area is that width times the length of the river, not whole cells. A river without enough water for its floodplain feeds less of it.
- **Lakes and coasts** add fishing along warm, ice-free shores (`5`–`12 °C` warmest month, scaled by open-water share), so polar ice sheets stay uninhabited.

This is a pass of its own over the 12 months, run only when a political map is made. It works like the pass of the simulation, one cell at a time, and keeps one finished grid. The simulation does not change, and users who never make realms pay nothing.

### 2. Travel time

One model of travel time, in **days**, serves settlements, routes, provinces, and realms.

| Way | Value |
|---|---|
| Level land | `30 km/day` |
| Hills and mountains | up to `6×` slower, by relief over a fixed distance |
| Desert, ice, dense wet forest | up to `3×` slower, by the climate fields |
| Main road | `1.5×` faster |
| River downstream / upstream | `80` / `30 km/day`, from about `300 m³/s` (physical navigability, independent of map river rendering); rapids where the river is steep |
| Crossing a river | up to `1 day`, by discharge |
| Lake and coastal sea | `100 km/day` |
| Open sea | up to `4×` slower, by distance from shore |
| Boarding or landing | `1 day`, less in a city |
| Sea under ice | slowed by the frozen share of the year; closed when frozen almost all year |

- **Travel direction matters on rivers.** Downstream is faster than upstream, so the graph is directed: settlements use inbound time (food moving to market, favouring river mouths and lower valleys), routes use round-trip time (keeping links symmetric until Step 4 adds winds and currents), and provinces use symmetric average time so they do not skew downstream.
- **Rivers both join and divide.** Fast boat travel along a navigable river knits valley provinces together (as on the Nile or Seine), while on foot, linked river-valley steps (`≥ 50 m³/s`) get a modest valley/towpath advantage (`1.2×`) and softened desert/forest drag so upland and desert roads naturally hug valleys—without weakening perpendicular crossing delays, which still let great rivers carry borders where competing centres sit back from the banks. Rivers are not forced to be borders everywhere on open plains.
- **Crossings must not leak.** A diagonal step can pass between two river cells that touch at a corner, and a sixteen-direction step can jump over a one-cell ridge, strait, or river. Every step checks its intermediate cells and pays for any barrier or crossing it passes over.
- **Paths need more than eight directions.** With eight, distances on open plains are up to 8% too long and borders turn into octagons. Sixteen directions reduce this to about 3%, with care at the latitude rows where polar cell merging doubles. A little noise at positions on the globe hides the rest.

### 3. Settlements

Cities are placed one after another, best site first.

1. **Score the land.** An initial score comes from a fast catchment approximation (such as smoothed habitability) so it stays cheap at `4096×2048`. River mouths, confluences, lake shores, the last navigable point of a river, mountain passes, and sheltered coasts add to it, and each city records its **site kind** for the inspector and for regional snapping.
2. **Take the best site** and run a local travel-time search to hand it the people around it and update nearby scores.
3. **Repeat** with the people who are left, spaced by terrain travel duration on land and rivers (`9 days` by default, using relief and river crossings without climate drag so dense forests do not over-pack cities; capped at the flat-plain distance `270 km`, with a `0.4×` physical floor; sea is not traversed during spacing so islands across a strait can each host a city), until no site has enough people (`65,000`, weighted by how near they are). Rugged hills and mountain valleys naturally get closer spacing than flat plains, while sparse lands space out through catchment depletion.

Early cities take the best land, so a few large cities and many small ones appear by themselves. Poor land gets fewer cities. About a tenth of the people a city draws on live in it; final rural and city populations come from Stage 5 so totals always add up.

Only cities are placed on the world map. Towns belong to regional maps.

### 4. Routes

> [Settlements and Routes](settlements-and-routes.md) (draft) proposes to replace Sections 3 and 4.

1. **Find neighbours.** One search outward from all cities at once gives each piece of land its nearest city (and exact pre-road province populations for Step 2). Two cities are neighbours where their land or waters meet, and the search also gives the fastest path between them. Paths to the same city merge on the way, because they belong to the same search.
2. **Share out the traffic.** Each pair of cities within `30` days trades by their populations and the round-trip travel time between them, along the fastest way through the network. Busy links then become faster, and the traffic is shared out once more, so it gathers on main roads.
3. **Keep what is used.** The maximum spanning forest is always kept so no connected group splits. Additional loop-closing links are kept only if they carry a meaningful share of their endpoints' local traffic and offer a real shortcut over already-kept routes. Kept links are re-traced directly on the cost grid to remove Voronoi meeting doglegs, gently smoothed on the unit sphere without crossing coastlines, and promoted to **main roads** against the traffic within each region's `30`-day trade horizon (above a small global floor), so every continent shows a clear trunk-and-feeder hierarchy rather than one dense region taking all main roads. Main roads are stamped onto the raster travel grid for Stage 5.
4. **Reward busy places.** Cities at ports, passes, straits, and junctions gain up to half their population. This happens once, not in a loop.

### 5. Provinces

First, each piece of land belongs to the city that is quickest to reach, now with the roads (`20`-day limit), giving every city its intact local catchment. Then neighbouring catchments are merged into administrative **provinces** around **provincial capitals (seats)**:

- **Provincial seats** are the largest cities, spaced apart on the city graph (`14` days / at least `240 km`, after user-fixed provincial and realm capitals).
- **Prosperous plains form multi-city provinces.** Remaining city catchments are absorbed into their easiest-to-reach adjacent provincial seat (favoured by trade and shared border compactness) up to `14` days, `6` cities, and `340,000 km²`, crossing only short sea straits (`≤ 4` days). Isolated mountain valleys, distant islands, and wide frontier marches naturally remain single-city provinces.
- **No city is split from its hinterland.** Because provinces are unions of whole city catchments, every city sits cleanly inside its province rather than having a border slice through its suburbs.
- **Land too far from any city** (`20` days by default) belongs to no province, except gaps of up to `150,000 km²` with ruled land or water all around, such as the middle of an island. The cities around a gap share it by travel time. Larger deserts and ice sheets, and land open to the wilderness or the high sea, stay empty.
- **Small islands** belong to the nearest city by sea, so a province can have several disconnected parts.
- **No port holds a strip of another city's coast.** Land of up to `150,000 km²` that is cut off from its own city, but joined to the land of others, goes to those others. Coasts that border on the wilderness stay with the port that reaches them.
- **Coastal waters belong to the city that rules the nearest shore,** whoever sails there first. The middle of a lake or bay farther than `60 km` from land is shared the same way if the open part is at most `150,000 km²`. Larger inland seas stay open, and lakes in the wilderness belong to nobody.
- **Borders on a river follow the river**, not the edge of the cells beside it. Because D8 rivers run through cell centres while raster boundaries run along cell edges, borders that run beside a navigable river for at least `100 km` snap onto the line that the app draws for it, and meet where rivers join. Smoothing moves the rest by about half a cell and keeps shared end points together. Where it would cross another border, a coast, or a city's cell, the line goes back towards the cell edges.
- **Provinces reach some way out to sea.** The coast on the map is where the terrain says it is, so a border still meets it after the sea level changes, and on regional maps, whose coasts are bent.

### 6. Realms

- **Capitals** are large provincial capitals, well apart from one another (default: one realm per `8` provinces).
- **Realms grow by whole provinces,** always taking the one that is easiest to reach from the capital through the province graph. Strong trade links make a province easier to take, larger capitals reach farther so realms differ in size, and a mild compactness preference favours provinces sharing more border with the realm to avoid spindly tendrils.
- **A province must touch its realm** by land or by a sea route.
- **Poorest provinces are taken last.** The wilderness setting controls the share of provinced land left unclaimed, on top of empty land beyond the `20`-day province limit. Small enclosed pockets (`≤ 3` provinces) completely surrounded by claimed realms and not touching outer wilderness are absorbed into neighbouring realms, unless the user explicitly left a province unclaimed.
- **Empires and vassals emerge naturally.** A dominant independent realm (`≥ 6` provinces and at least `2.5×` the population) can draw exposed neighbouring small realms (`≤ 4` provinces, sharing at least `25%` of their land perimeter or a close maritime link, with capitals within `35` days) into vassalage. Natural vassalage stays one level deep with no cycles, and user-fixed overlord or independence choices always win.

### Names

Cities, provinces, and realms get a name in one plain, pronounceable style, never the same one twice. Generated names count as the app's, not the user's, and may change when generating again.

## Data

These rules come from regional maps and apply here:

- **Positions are latitude and longitude with a permanent ID.** Sizes are in physical units. Nothing is stored in cells. An ID is never used again, even after its owner is gone.
- **The world owns** cities, main routes, borders, and realms.
- **A border is stored once,** as a line on the globe with the province on either side. Lines meet in shared end points (or form closed loops for islands and enclaves) and are smoothed between junctions, so neighbours never overlap or leave gaps. Fills and lookups come from the same lines, so colours end exactly at the border.
- **Settlements share one shape across scales.** `City` is the top tier; regional `Town` and `Village` records will later reuse the same fields and inspector layout, differing only in tier and owner.
- Political provinces are kept apart from the crust provinces in `tectonics/provinces.rs`.

| Item | Holds |
|---|---|
| City | position, population, province, name, site kind, whether a port, what the user fixed |
| Route | its two cities, line, kind, traffic, days of travel |
| Province | id, provincial capital city, name, realm if any, area, population |
| Realm | capital, name, colour, overlord if any, what the user fixed |
| Border | line (arc or closed loop), province or none on either side |

**Colours** come from `palette.rs` (a muted atlas set distinct from ocean blue). Graph colouring separates sovereign domains by land neighbours first, with sea neighbours as a soft preference, and vassals take a lighter tint of their overlord's colour; the user can choose another.

## Using it

A new optional **Realms** task swaps the tool rail and options bar, like plate editing does. It needs an up-to-date simulation.

1. **Generate.** The right panel holds the settings and a **Generate** button. Work runs in the background with progress and can be cancelled.

   | Setting | Meaning |
   |---|---|
   | Population | How many people the land feeds, relative to the default |
   | Travel between cities | Usual travel time between cities (`days`) |
   | Realms | Number of realms (by default one for every eight provinces) |
   | Wilderness | Share of the land that no realm claims |
   | Seed | Another variation of the same world |

2. **Look around.** Two new layers: **Realms** (realms in colour, province borders inside them) and **Population** (`people/km²`). Realm fills are rasterized from the smoothed vector borders into a finer `R8UI` realm-colour texture (up to `2×` edit size, capped at `4096×2048`) and drawn through the existing 2D and 3D surface shader—keeping hillshading, coastlines, lakes, and bathymetry for free—with smooth vector borders drawn on top. Clicks and hovers query the stored vector lines directly. Borders, cities, routes, and labels are overlays that work on any layer, on the 2D map and the globe.
3. **Select** a city, province, or realm. The right panel shows its facts and what can be changed. For a city, it also says why it is there, such as "River mouth, with food from about 1.2 million people nearby". The number weighs people by how near they are, so it names no distance.

   Below the facts comes a short **climate** section: the climograph of the current inspector, with the biome and climate class above it. It shows one place and names it, never an average, which would hide the differences within a large realm: the city itself, or the clicked point in a province or realm. A province or realm that was reached through a link shows its capital. The section needs a simulation, the rest of the panel does not.
4. **Edit**, as below.

**Labels and symbols** show the most important first. More cities appear while zooming in, and labels never overlap. Realm names sit at each realm's visual centre (pole of inaccessibility), not its bounding-box centre. The app draws no text on the map today beyond a few labels of regions, so this is new: names go on a canvas above the map, repeated across wrapped copies in 2D, and take a projection adapter backed by `mapView.ts` so regional maps can reuse the same overlay later.

### Editing

Edits are **input to the generator**. The saved map is changed first, and the project keeps a list of what the user fixed with it, which every run respects. Whatever is fixed keeps its current name too, so that it can be recognized on the next map.

| The user | Fixes |
|---|---|
| Names a city, province, or realm | the name, and the city (or provincial/realm capital) itself |
| Moves or adds a city | its position |
| Removes a city | removes it from the current layout (does not leave an invisible no-build zone on later **Generate** runs); removing a provincial or realm capital promotes its largest remaining city or dissolves the province/realm if it was the last |
| Promotes a city to provincial capital, or merges provinces | pins or drops that provincial capital |
| Creates or dissolves a realm | promotes a city into a fixed realm capital, or removes a realm and frees its provinces |
| Changes a capital | the capital of this province or realm |
| Hands a province to a realm, or to none | the realm of this province, and fixes its provincial capital so it is not orphaned on **Generate** |
| Chooses a colour or overlord (or independence) | that choice (rejecting overlord cycles) |
| Gives a city its own province, or joins provinces | the provincial capitals, and which of them the joined cities belong to |
| Locks a realm | all of the above, for all its cities and provinces |

A lock is a switch on the realm and not a copy of what it holds: cities founded in it later are kept too, and unlocking lets go of everything that was not fixed in other ways. **Generate** adds no cities or provinces to a locked realm. Its outer borders may still shift a little, because they follow from travel time and the cities beyond them change.

Some rules keep the map whole:

- The capital of a realm is always the capital of its province. A realm that loses its capital goes on from its largest remaining city, or ends if it has none.
- A new city joins the province of its land, or starts one that no realm claims where nobody rules. A provincial capital that moves takes its province along; other cities join the province they come to.
- When provinces join, the first keeps its name and capital, unless the capital of their realm comes with the other.
- Dissolving a realm leaves its provinces to nobody and its vassals independent.

Borders cannot be dragged. They follow from travel time, so the user moves them by handing over provinces, moving cities, or merging provinces, and they stay on ridges and rivers.

**A border brush (last, if missed)** would cover small corrections, such as a valley that belongs to the neighbour. The user selects a province and paints land into it, like continents in the plate editor.

- Painted land is one more fixed choice. It is saved as strokes on the globe (positions and a radius in `km`), never as cells, and fixes its province and the provincial capital.
- It is applied after provinces are found, and before their areas and populations are added up, realms grow, and borders are traced. Painted edges are then smoothed and meet in shared junctions like all others.
- Cities on painted land change province with it. The capital of another province cannot be painted over.
- Later strokes win over earlier ones, and painting for the neighbour takes land back.

There are two ways to run the generator:

- **Recompute (edits and terrain updates)** keeps the current cities, realms, and provinces with the cities in them, and redoes only what depends on the change. Names, colours, capitals, and who rules what change nothing else, so they take effect at once and need no simulation. Edits that move land between cities need an up-to-date one. Moving a city always re-runs the tiny city-level trade graph globally so routes stay consistent, and updates borders and populations (bounded locally only if `4096×2048` profiling needs it).
- **Generate** discards unfixed items and chooses everything again except what the user fixed. The panel says how much that is, such as "Keeps 4 cities and 1 realm".

Where fixed things conflict, the user wins over the rules: two fixed cities may be closer than the minimum distance, and a fixed province may lie apart from its realm. There may be more fixed realms than the number asked for.

**Undo** covers everything in this task, generating included. It has a history of its own, separate from terrain: leaving the task returns undo to terrain while keeping the realms history for the session, and undo in one task never takes back work in another. Like terrain, it is not saved.

### When the world changes

The political map stays as it is, and is marked **outdated** when the terrain, sea level, or climate settings differ from a compact hash of the inputs it was made with. Reloading a saved project or updating the app alone does not mark it.

- **Cities that are now in the sea or a lake** are flagged, never moved or deleted.
- **Update** runs a recompute on the new terrain: it keeps all cities, provinces, and realms, and redoes populations, routes, and borders.
- **Generate** works as always.

### Saving

The project stores the settings, the input hash, the user's edits, and the finished result, so that an app update never alters a map in use. Entries are `realms/index.json` for items and edits, and `realms/lines.bin.zst` for borders and routes. The population grid is not saved; it is calculated again when its layer is shown.

## Rules for regional maps

Nothing here is built in the first two steps, but their data has to allow for it.

- **Regions bend the world.** Coasts and rivers move by up to about one world cell to look natural. Borders, routes, and cities pass through the smooth invertible `bent` warp of `regional/warp.rs` (never `ragged`, which can fold over itself), then snap to detailed rivers and coasts. Because the warp depends only on position on the globe, overlapping regions agree.
- **World cities have a physical footprint.** A world city stores an anchor `(lat, lon)`, population, and site kind; at regional scale (`100–500 m` cells), a large city spans many cells and derives its urban footprint live on buildable terrain around its snapped core. An interior river city can straddle both banks; how a city interacts with a border river is settled in the regional spec.
- **Overlapping regions agree on world cities.** A world city's snapped anchor and derived footprint depend only on globe-anchored terrain/rivers and its world data—never on the region's frame or variation seed.
- **Political data is read live from the world.** It must not enter the region's snapshot: moving a border or city would otherwise mark the region as outdated and rebuild its terrain.
- **Towns, villages, and minor roads belong to a region.** They reuse the same habitability and travel model at finer spacing, reconcile their populations against the *portion* of each province inside the frame, and need not agree across overlapping regions (as with local lakes).
- **A frame made from a province or realm** sizes the rectangle to that feature and may reference its ID for live highlighting, without baking political geometry into `RegionSnapshot`.
- **Large realms do not fit.** A frame is at most `2000 km` wide. Larger realms are offered a map of one province or part instead.

## Build order

### Step 1: prototype (CLI)

`aether-cli realms-preview` draws all stages as atlas images: habitability, cities, routes, provinces, and realms, for Earth, the three fantasy worlds, and worlds built from plates, over several seeds.

**Travel time and provinces on plain test worlds come first,** because unconvincing borders are the largest risk.

All Step 1 acceptance criteria live here, in three tiers:

**1. Hard automated invariants** (`crates/engine/src/realms/tests.rs`):

- A lone city on a flat plain gets a nearly round province, also at a pole and across the date line.
- Every travel-grid step is mutual; diagonals and long steps cannot leak across ridges, straits, or rivers.
- A ridge between two cities carries their border; a great river divides a plain when cities stand back from its banks; boats carry a province along its river; river valleys ease foot travel along their banks without weakening perpendicular crossings.
- A large river through a desert has people along it, and the land beyond has none.
- Polar/frozen coasts feed nobody, short subarctic summers do not ripen floodplain crops, and leached equatorial rainforest feeds less than temperate farmland.
- Rugged hill terrain allows closer city spacing than flat open plains.
- Two islands within reach are connected by sea.
- Wilderness leaves no enclosed single-province hole inside settled realms.
- A port rules the middle of a small island, but not of a large one, and no strip of another city's coast or waters.
- Cities around a lake share its middle, but not that of an inland sea.
- Equal input gives equal output; different seeds vary; fixed cities, provinces, realms, names, and overlords survive any seed.
- Overlord links never form cycles, even when user edits request one.
- Prosperous plains merge neighbouring catchments into multi-city provinces; each piece of land has at most one province, and populations and areas add up.

**2. Hard engineering gates** (verified via `aether-cli realms-preview` across Earth, the three fantasy worlds, and plates):

- **Speed:** `~1 s` at `1024×512` and `≤ 10 s` at `4096×2048`.
- **Resolution stability:** `1024`, `2048`, and `4096` produce a similar overall picture (city/province/realm/network counts within a few percent, and most of the 30 largest cities matching the coarsest run within `150 km`).
- **Seamless globe:** Nothing anomalous shows at the date line or either pole.
- **Sea connectivity:** The archipelago is connected by sea routes and strait-spanning realms.

**3. Qualitative & diagnostic checks** (judged by eye across seeds, not rigid Earth quotas):

- **Explainable geography:** Cities, routes, and borders have visible geographic reasons (coasts, confluences, mouths, valleys, ridges, deserts).
- **Habitability sanity:** Earth is roughly pre-industrial order of magnitude (`~300`–`900 M` given the 2.5D climate's own land wetness), with Antarctica empty, Arctic/Siberia sparse, Sahara empty, Nile populated, and temperate/monsoon farming belts clearly outranking leached rainforest and tundra.
- **Regional route hierarchy:** Every settled continent/region shows clear main-road trunk corridors with feeder roads rather than triangulated meshes in dense belts and zero main roads elsewhere.
- **Frontier wilderness:** Unclaimed land sits primarily on harsh/outer frontiers rather than carving random holes inside settled cores.
- **River-border balance (diagnostic only):** `divided_shares` at a resolution-independent `±40 km` offset is tracked for awareness; rivers are expected to act primarily as unifying corridors where cities sit on them, and as borders where competing centres stand back from the banks.

#### Findings of the prototype

- **All hard automated invariants and engineering gates pass.** All 16 synthetic tests pass (`~0.5 s`). On `plates`, generation takes `0.85 s` at `1024×512`, `2.05 s` at `2048×1024`, and `8.05 s` at `4096×2048`; cities (`1297 / 1270 / 1276`), provinces (`665 / 651 / 650`, `2.0` cities/province, median `162k–181k km²`), and realms (`84 / 82 / 82`, `16–18` empires, `17–24` vassals) stay within 3% across `4×` resolution, with `53–83%` of the 30 largest cities matching the coarsest run.
- **Multi-city provinces and empires read cleanly at pre-industrial scale.** Removing climate drag from city spacing and merging neighbouring catchments produces `511` provinces on Earth (`939` cities, median `180k km²`, `1.8` cities/province, up to `5`) and `64` realms (`6` empires, `7` vassals), eliminating tiny-province confetti in wet tropical regions while keeping regional cities, provincial seats, and realm capitals distinct.
- **Habitability sanity passes.** Earth holds `~824 M` people (`Antarctica 0.0 M`, `Siberia 14.6 M`, `Sahara 4.2 M`, `Nile 8.6 M`, `Europe 27.4 M`, `China 36.0 M`, `India 19.9 M`, `Amazon 29.2 M`). The remaining tropical savanna share (sub-Saharan Africa, South America) largely reflects land area and the 2.5D climate's wetness rather than a habitability defect, and no longer starves temperate regions of cities or main roads.
- **Regional routes, river valleys, and frontier wilderness work cleanly.** Upland and desert roads hug river valleys without weakening crossings; tightened, coast-safe smoothed routes give every continent legible trunk corridors without triangulated meshes; interior wilderness holes are closed while outer frontiers stay unclaimed; `Pass` sites appear in mountain regions (`1–14` per world).
- **River-border diagnostic:** At a fixed `±40 km` offset, great rivers (`≥ 2000 m³/s`) divide provinces on `9–15%` of river cells vs. `20–24%` of all land (`11 / 11 / 13%` vs. `20 / 21 / 22%` across `1024 / 2048 / 4096` on `plates`). Because cities naturally favour river sites and rule both banks, this is accepted as normal behaviour rather than a gate failure.

### Step 2: view and edit

1. *Done:* Realms in the engine and the project — smooth river-following borders with `ProvinceFinder`, plus generate, update/recompute, save/load (`realms/index.json` + `realms/lines.bin.zst`), permanent IDs, input-hash outdated checks, flooded-city flagging, and on-demand population grid.
2. *Done:* Layers, borders, routes, cities, and labels, in 2D and on the globe — Realms and Population layers, overlays that go over any layer, colours that tell neighbours apart, and generated names for all cities, provinces, and realms.
3. *Done:* The Realms task (`K`), whose button in the tool rail is the only way in and shows a dot while the map is outdated; the layer list only chooses how the map is coloured — settings with progress and cancel, update of an outdated map, selection on the map and the globe, and the inspector with a climate section. The first click on land selects its realm, the next one the province, and a click on a city symbol the city.
4. *Done:* Editing, renaming, and undo. The task has a tool rail of its own: select (`V`), add a city (`A`), move a city (`M`), hand over provinces (`H`), and join provinces (`J`). Everything else, such as names, capitals, colours, overlords, and locks, is changed in the inspector.

#### Findings of the border lines

- **Lines are sound on every world tried.** On Earth, the three fantasy worlds, and `plates`, over three seeds, and at `2048` and `4096` columns, neighbouring lines agree on the province between them along every row of the raster, and every city lies inside its province. `realms-preview` reports both as `border_faults`, which must stay zero.
- **They cost little:** `20`–`50 ms` at `1024×512` and `90 ms` at `4096×2048`, with `7`–`17 thousand` points at `1024` and about `50 thousand` at `4096`.
- **Finer grids follow rivers less.** Borders lie on `4600 km` of river on `plates` at `1024` columns, `2100 km` at `2048`, and `1500 km` at `4096` (Earth: `5600 km` at `1024`, `900 km` at `4096`). Only borders in the cells right beside a river snap to it, and those cells are `39 km` wide at `1024` but `10 km` at `4096`.

#### Findings of the Realms task

- **Settings are bounded by time and sense:** population `0.25`–`4`, travel between cities `4`–`20` days, wilderness `0`–`0.8`, and at most `500` realms. On `plates` at `1024×512`, that spans `364` to `5527` cities and at most about `3.5 s`; the defaults take under a second.
- **Cancelling takes effect within about `0.05 s`** and leaves the saved map as it was. The world stays usable meanwhile; a map finished after the world changed is marked outdated.
- **Cities near the poles could stand in the sea.** Cells there merge several columns of the map, and the middle of a coastal one may be water. Such cities now stand on its closest dry column.

#### Findings of editing

- **An update of an unchanged world changes nothing,** down to the last border point. For this, a recompute also has to keep which province each city belongs to; before, it formed provinces anew around the same capitals.
- **Founding a city takes about `0.6 s`** on `plates` at `1024×512`, from the click to the new map. Changes that move no land show at once.
- **A locked realm keeps over `85%` of its land** on three other seeds of a small archipelago, next to all its cities, provinces, and names.

#### Findings of the map view

- **Fills are a raster, lines are vectors.** Realm classes come at twice the edit resolution (`4096` columns at most), with their edges smoothed like those of biomes. They meet the border lines closely up to the largest zoom at `1024×512`.
- **Lines have to lie on the ground.** Drawn on a shell above the globe, they drift away from the fills when seen from the side. Borders, routes, and rivers now use the position of the ground and only the depth of the shell.
- **Names are laid out for the whole flat map at once,** in quarter steps per doubling of the zoom, so they stay in place while the map moves. On the globe, they are laid out for every view.

**Gate:** a user can generate a world's realms, rename and rearrange a kingdom, generate again, and find that kingdom as they left it.

## Open questions

- **How close a border must run to a river to follow it:** now within one cell, which depends on the resolution. A distance in `km` would make rivers equally common borders at every resolution, but gives land between the border and the river to the neighbour.
- **Optional realm-level river friction:** Province borders naturally straddle river cities, which looks right locally; if Step 2 editing shows that *realm* borders rarely pause along great rivers between cities, a light crossing friction in Stage 6 (`growth.rs`) can be tested without touching city placement.
- **Border-river cities on regional maps** (for the Step 3 spec): whether a city sitting on a border river stays on its province's bank or lets the snapped regional border bow around its opposite-bank bridgehead.
