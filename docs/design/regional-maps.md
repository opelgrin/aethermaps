# Regional Maps

> **Status:** Accepted

Select part of the world and generate a detailed local map of it, at `100 m – 1 km` per cell.

## Goals

- **The world decides, the region adds detail.** Averaged back to world cells, a region matches the world's elevation, coasts, and climate. Main rivers enter and leave where they do on the world map, with the same discharge.
- **The result looks natural.** Neither world cells nor the edges of the frame are visible.
- **It is ready for settlements and realms**, which come next on the roadmap.

### Out of scope

- **Sculpting inside a region.** Its value seems limited, and it may never be added. Terrain is shaped on the world map; a region only offers ruggedness and variation. Nothing is built in to prepare for sculpting.
- **Endless zoom.** A river's size depends on its whole catchment, so detail cannot be generated piece by piece while zooming. A region is a separate map saved in the project.
- **Changes flowing back.** A region never changes the world's terrain or climate.
- **Street layouts** of towns.

## Starting point

- **Most detail is invented.** A default world cell (`1024×512`) is about `39 km` wide, so a `1000 km` region covers about `25×25` world cells. Finer worlds give a region more to work from.
- **A method for adding detail exists.** The plate builder doubles the grid, carves smaller valleys, and restores the coarse averages (`tectonics/relief/refine.rs`). It relies on plate data, works for one doubling only, and leaves cells on the shore alone. Regions must also work for imported, procedural, and sculpted worlds.
- **Speed looks fine.** On an Apple M5 Pro, routing rivers over `8M` cells takes about `0.6 s`, and a full plate world build with refinement to `4096×2048` about `7.6 s`. A region of `4M` cells is expected to take less than `10 s`; the prototype has to confirm this.
- **Rain has no detail finer than about `25 km`**, the smallest distance over which its slopes are measured (`MIN_SLOPE_STEP_M`).
- **River and erosion code assumes a whole globe.** Its grids wrap from east to west, and rivers end only in the sea or in a closed basin.

## Frame and projection

A region is a frame on the ground: a centre (latitude and longitude), a width, and a height in km. When it is made from a province or realm, it also stores that outline as latitude and longitude.

The grid uses a **Lambert azimuthal equal-area projection** centred on the frame:

- Every cell covers the same area, so averages and water budgets need no weights.
- Cells are square at the centre. At the corners of the largest frame (`2000 km`) they are stretched by about `1.2%`.
- The poles and the date line need no special handling.
- North points exactly up only along the central meridian, so the view needs a north arrow.

Regional rasters stay row-major with north at the top and west on the left, but they do not wrap. The grid rules in `AGENTS.md` and `ARCHITECTURE.md` need this exception once regions exist.

### Cell size

Cell size follows from a **working-cell budget** (the visible frame plus its hidden border), so build time and memory stay predictable across frame shapes and sizes instead of jumping sharply on small resizes or under-using elongated maps.

The user picks a **Detail** tier (`Standard` by default), anchored to the app's world-grid tiers and a typical viewport:

| Detail | Working-cell budget | Typical visible cells | Anchor |
|---|---|---|---|
| `Draft` | `1M` | `~0.5M` | Matches the default `1024×512` world grid for fast iteration |
| `Standard` (default) | `4M` | `~2M` | Matches the `2048×1024` detailed world grid and a `1080p` viewport (`~38 MB` finished RAM, `~10 MB` saved terrain uncompressed at `19 B` / `5 B` per cell) |
| `Detailed` | `16M` | `~8M` | Matches the `4096×2048` power-user world grid |

The engine picks the smallest cell size (at least `100 m`) that keeps:
- total working cells (frame plus `1.5` world cells of hidden border on each side, capped at `600` cells) within the selected budget, and
- each visible side within `4096` cells (matching baseline WebGL2 `MAX_TEXTURE_SIZE`).

It then rounds up to a clean step (`10 m` below `200 m`, `25 m` below `500 m`, `50 m` below `1 km`, `100 m` from `1 km`), so resizing never causes sudden multi-factor jumps.

## Generation

A region depends only on its settings and on a **snapshot** of the world data it needs. It requires an up-to-date simulation.

1. **Take the snapshot.** Copy the elevation, monthly climate, runoff, rivers, and lakes of the world cells under the frame and a hidden border around it. The border keeps edge effects out of view.
2. **Fix the main features.** Main rivers, lakes, and coasts come from the world. Their fine shape uses noise tied to positions on the globe, not to the frame. Rivers get a bed that always descends. Where the world cuts a lake outlet only in its routing surface, the region shows the gorge.
3. **Add relief.** Repeatedly double the resolution, roughen the ground in proportion to the surrounding relief, carve valleys, and restore the averages of the world cells.
4. **Add local lakes** and level out other hollows ([below](#local-lakes)).
5. **Route the water.** World rivers enter at the border with their discharge. Runoff inside comes from the world, so totals match. Rivers may leave through any edge.
6. **Apply the climate** and find the biomes ([below](#climate-and-biomes)).

River and erosion code gets one shared description of the grid's shape, with two kinds: the wrapping globe, and a flat map with open edges. The solvers themselves are not duplicated.

**Rivers have a width in metres**, not in cells. With a width of roughly `8 √Q` metres, a river of `10,000 m³/s` is about `800 m` wide: a line at `1 km` cells, but 8 cells across at `100 m`.

### Local lakes

The world map leaves out lakes below `8,000 km²`. Regions show smaller ones, down to about four cells: ponds of a few hectares on `100 m` cells, lakes of a few km² on `1 km` cells.

- **Ice dug hollows in cold land.** They are most common where it is cold and wet, deeper where the relief is strong, and lie in valleys rather than on ridges. This gives lake districts on plains and long lakes in mountain valleys. They keep away from main rivers, which would leave their beds.
- **Wind digs hollows in deserts,** on level ground. They are shallower and rarer.
- **Sediment fills hollows.** How much depends on the water that flows in, the size of the hollow, and its age. Land that was under ice is young and keeps shallow lakes. Elsewhere, only deep hollows survive.
- **Water decides what remains.** By the same balance as for the world's lakes, a hollow with enough inflow becomes a lake that spills over. With less, it becomes a smaller salt lake without an outlet, or a dry pan. A lake that would cover at least half of its hollow counts as full, because it spills over in wet years.
- **Filled hollows become plains** that fall gently and unevenly towards their outlet, so that streams wind across them. This happens at every cell size on the way to the final one. Otherwise streams cut straight trenches across hollows.

Local lakes belong to the region. They depend on its variation, do not appear on the world map, and do not change the world's climate or rivers. Main rivers still show the discharge of the world.

### Climate and biomes

- **Temperature** comes from the world for every month and follows the fine relief: `6.5 °C` colder per km of height.
- **Rain** comes from the world for every month, which already includes windward and dry sides of mountain ranges. Within a world cell, high ground gets more and valley floors get less, in proportion to their height above or below the average. The average stays that of the world. The sea takes its rain from the world in the same way, so dry sides of mountains continue over the sea beside them.
- **Köppen classes and biomes** follow from both by the same rules as for the world, so valleys, slopes, and summits differ. Their borders are ragged like coasts, and do not show the world's cells.
- **Rivers water dry land.** On the floodplain of a river, desert and scrub become savanna or grassland, and grassland and savanna become forest. The floodplain reaches farther beside larger rivers, up to about `8 km` for one like the Nile, and ends where the ground rises.
- **Marshes** form in wet climates, in hollows that filled up with sediment and on low ground beside lakes and rivers. They are a kind of ground, like lakes, and keep the biome around them.
- **The world's climate stays as it is.** Lakes and marshes of a region do not change rain, temperature, or runoff.

### Overlapping regions

Overlapping regions should agree on main rivers and coasts, because those do not depend on the frame. They will not agree on small valleys and local lakes. A kingdom is best made as one map.

## Using it

1. **Select.** A **New Regional Map** tool (`R`) lets the user drag a frame on the 2D map or the globe, then move it or resize it by its corners and sides. A click places a frame of `400 × 300 km`. The frame is drawn in its true shape on the ground, with a readout such as `820 × 610 km · 350 m cells`.
2. **Set up.** The right panel holds the name, size, detail (`Draft`, `Standard`, `Detailed`), ruggedness, and variation (seed), and shows the resulting cell dimensions and cell size. The tool is unavailable until a simulation has run; if the simulation is outdated, creation is disabled with a note pointing to the top bar's Simulate button. The variation starts at random, so that two maps of one place differ.
3. **Create.** Generation runs in the background with progress and can be cancelled.
4. **View.** The region takes the place of the world map ([below](#region-view)). A `World › Region name` breadcrumb leads back.
5. **Manage.** Saved regions appear as outlines on the world map and in a list, where they can be opened, renamed, updated, and deleted.
6. **Export.** PNG, heightmap, and Game Data Bundle, with the projection, centre, and cell size described in the bundle.

Bookmarks of the world map are called **Views**, to keep them apart from regions.

### Region view

- **Layers:** elevation, biomes, Köppen classes, temperature, rain, and river discharge. Temperature and rain have months. Layers of the whole world are left out: soil moisture, runoff, sea temperature, winds, and ocean currents.
- **Same colours as the world**, so that the two can be compared. Relief shading is stronger, because a small region may have a single biome.
- **Rivers are drawn as lines**, as wide as they are on the ground and never thinner than a hair. Zooming in reveals smaller ones. As on the world map, land that stays frozen all year has none.
- **2D only,** with a scale bar and a north arrow. The edges of the frame are the edges of the map.
- **The inspector** shows the climate of a single cell. Terrain tools, simulation, and undo are hidden.
- **Leaving and returning** keeps the region. The panel of the tool offers to open it again.

Until saving is built, the app holds one region at a time, and only while the project is open. The panel says so.

## Saving and world changes

A project stores each region's permanent ID, settings, snapshot, and finished terrain with its lakes and marshes. Rivers, climate, and biomes are recalculated from these when the region is opened. Storing the terrain makes the file larger, but keeps an app update from altering a map that is already in use.

When the world changes, a region stays as it is. It is marked **outdated** only if the world data in its snapshot has changed. **Update** takes a new snapshot and generates the region again, keeping its name and everything placed on it.

## Settlements and realms

These rules apply from the start, so that later work fits in:

- **Positions are latitude and longitude with a permanent ID.** Sizes are in physical units. Neither is ever stored in cells.
- **Everything has one owner.** Cities, main routes, borders, and realms belong to the world. Villages and minor roads belong to a region. A region may shift a city slightly to sit on its detailed river or coast, without moving it on the world map.
- **A border is stored once**, as a line on the globe, so neighbouring regions show the same one.
- **Selecting a province or realm** fits a frame around its outline plus a margin. Land outside the outline stays visible but dimmed.
- Code should keep political provinces apart from the crust provinces in `tectonics/provinces.rs`.

### Towns larger than a cell

A town is a point with a population and an area in `km²`. Its area is its population divided by a density, which depends on the setting: old walled cities held very roughly `10,000–50,000 people/km²`. Approximate historical sizes:

| Place | Area | `500 m` cells | `100 m` cells |
|---|---|---|---|
| Town of 5,000 | `0.4 km²` | 2 | 40 |
| Medieval Paris | `4.4 km²` | 18 | 440 |
| Imperial Rome | `14 km²` | 56 | 1,400 |
| Tang Chang'an | `84 km²` | 336 | 8,400 |

- **On the world map** a town is always a symbol. A cell there covers about `1,500 km²` at the equator, which only a modern megacity exceeds.
- **On a regional map** it becomes an outline once it is large enough on screen, and is a symbol below that. The outline spreads over gentle land and along rivers and coasts, and avoids water and steep slopes.
- **Spacing between settlements** accounts for their areas, so outlines do not overlap.

## Build order

1. **Prototype (CLI):** terrain and rivers, as atlas images. **Gate:** a user would be happy with the map. This is judged by eye on a fixed set of ordinary places, including plains and deserts (`aether-cli region-preview --gallery`): no visible world cells or frame edges, believable rivers and coasts, and overlapping regions that agree on both. Agreement with the world is measured to catch mistakes, not as a target of its own.
2. **Local lakes,** judged the same way.
3. **Climate and biomes.**
4. **Selection and region view** in the app.
5. **Saving, outdated regions, and export.**

### Prototype results

`aether-cli region-preview` builds regions and draws them beside the world (`--overlap` also compares two overlapping regions). Results over 12 worlds with 6 frames each:

- **Heights:** the average of `95%` of the land cells is within `17 m` of the world, even in the worst frame.
- **Coasts:** at most `2.4%` of a map is sea or land more than half a world cell from where the world has it (`1.1%` in the second worst). Land share differs by up to `5` percentage points in maps of 1000 km and more, and by up to `11` in small maps, which hold only a few world cells.
- **Discharge within `5%`:** `97%` of gauges on rivers from `600 m³/s`, the ones that the world map shows; `82%` from `100` to `600 m³/s`; `60%` from `20` to `100 m³/s`.
- **Overlap (4 worlds, 24 frames):** with another size, centre, and variation, coasts differ on at most `0.1%` of the cells and main rivers on at most `3.5%`.
- **Time (Apple M5 Pro), local lakes included:** about `2 s` on `1000 m` cells, `9 s` on `200 m` cells, and `17 s` on `100 m` cells. Local lakes make up about a quarter of it. Regions of `100 m` cells are the slowest, because the hidden border is as wide as the map.

Two things turned out differently from the plan. The world drains each cell into one neighbour, while ridges in a region split the same land. So the runoff between gauges on main rivers is scaled by up to `4×` until they show the discharge of the world. And rivers always cut through barriers in the world's terrain, however high, because any limit leaves flooded basins behind them.

Not built yet: rivers wider than one cell.

### Local lakes results

Judged by eye on 26 ordinary places in 4 worlds (`--gallery`):

- Cold plains become lake districts, and mountain valleys hold long lakes. Finland looks like Finland.
- Wet, warm plains have winding streams and almost no lakes.
- Deserts have dry pans on level ground, and some salt lakes where a little water arrives.
- Heights, coasts, and main rivers agree with the world as well as before, and overlapping regions still agree on coasts and main rivers.

Known limits: lakes keep away from main rivers, so none of these flows through a local lake. Some tributaries run beside a main river for a while before they join it.

### Climate and biomes results

Tried on the gallery of 26 places, judged by eye:

- Biomes follow the relief: forest, bare rock, and ice lie above each other on mountains, and valleys reach into the highlands. No borders follow the world's cells.
- Biomes cover nearly the same shares as in the world: the difference is at most about 5% of the land, except in the Alps (16%) and the Great Basin (13%). There, one world cell holds valleys and summits, which a region tells apart.
- Rain by height answers the question whether `25 km` is fine enough: no finer slopes are needed.
- The climate takes `0.1`–`0.2 s`, so it can be recalculated whenever a region is opened.

Known limits:

- Rain has no dry and wet sides on ridges within a world cell.
- A small region in the middle of one biome has a single colour. The view needs relief shading to stay readable.

### Selection and region view results

Tried in the app on mountains, a lake district, a desert coast, and open sea, in both themes:

- Frames can be drawn, moved, and resized on the map and on the globe, also across the date line. Around a pole, the frame spans the whole width of the world map, so the globe is the better place to draw it.
- Relief shading keeps maps readable, even with one biome all over. Slopes under the sea are shaded more gently, or continental slopes turn nearly black.
- Smaller rivers appear while zooming in, and marshes are drawn as rows of short dashes.

Known limits: the world map shows no hint that a region has become outdated, and regions are gone once the project is closed. Both come with the next step.

## Open questions

- **Smallest region.** Below a few world cells, almost nothing comes from the world.
