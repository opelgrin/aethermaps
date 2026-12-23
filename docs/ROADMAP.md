# Roadmap (tentative)

**Up next:**
- **Plate-Tectonic World Generation (experimental first):** Generate coherent planets from plates instead of noise, so mountain belts, island arcs, rifts, and shelves have a cause the editor can explain. Users set plate motion; mantle dynamics and plate forces are out of scope.
  - *Model:* Rigid plates rotating on the sphere, continental crust defined separately from plate outlines, and a few past epochs for old ranges and rifted margins. Boundaries drive an uplift-rate field that stream-power erosion carves as it rises; noise only adds detail and irregularity.
  - *Step 1, CLI prototype:* Seeded plates, crust, one past epoch, and uplift with erosion. Compare about 12 seeds with the noise generator, as terrain and after climate simulation. **Gate:** continue only if the plate worlds are clearly better.
  - *Step 2, experimental generator:* Offer it in New Project beside the noise generator, with Supercontinent, Archipelago, and Cordillera as plate layouts.
  - *Step 3, plate editing:* An optional **Edit plates** task for generated worlds (not a permanent editor mode): drag plate motion, split or merge plates, and paint continents with a live rough preview and plain-language boundary explanations. **Build terrain** replaces the sculpted terrain, with a warning and undo. Geological history editing comes later.
  - *Step 4, replace noise generation:* Once plates win across all layouts, remove the noise generator from the UI and reduce New Project to Generate, Import, or Blank, with seed and resolutions under Advanced and climate presets in the Planet panel. Painting and import stay as they are.
- **Edit-Grid Lake-Effect Plume:** Fast upwind plume for lake-effect precipitation and shore thermal moderation narrower than a sim cell, on top of the sim-grid lake feedback. Only worth adding if the coupled atlases show shores that need it.
- **Glaciation & Paleoclimate Coupling:** Dynamic continental ice sheets (updating effective elevation and surface albedo), degree-day seasonal snowpack (feeding spring snowmelt carryover into Stage 4 evapotranspiration and winter snow-albedo cooling into Stage 3), and meltwater-driven spring flood pulses in hydrology.
- **2.5D Climate Refinements (In-Engine Extensions):** Modular extensions that keep the current steady-state 2.5D PDE architecture and sub-second runtime intact: anisotropic storm-track diffusivity (`K_x` vs. `K_y` on the existing 5-point spherical stencil) and an optional geometry-driven ocean overturning heat-transport proxy in Stage 1 for stronger poleward basin warmth.
- **Regional Zoom-In Maps (Multi-Scale Worldbuilding):** Select a kingdom-sized crop on the globe and generate a high-resolution local map (`~100 m – 1 km/pixel`) inheriting boundary winds, climate, and incoming river discharge from the global simulation.
- **Game Engine & GIS Export Presets:** Building on the Phase 2.4 engine-agnostic Game Data Bundle, add turnkey 3D terrain presets (tiled heightmaps, channel-packed biome splatmaps, and river flowmaps/splines for **Unreal, Unity, and Godot**) plus **GeoTIFF / GeoJSON / SVG** for QGIS, Illustrator, and Wonderdraft.

### Mid-Term Horizon (Expanded Genesis, Exotic Physics & Artistic Control)
- **Terrain Genesis & Geology:**
  - *Soil, Bedrock & Resource Hints:* Derive soil fertility, volcanic/sedimentary geology, and natural resource zones from elevation, tectonics, rivers, and climate.
- **Exotic Worlds & Alternative Physics Backends:**
  - *Next-Gen 2.5D+ Climate Backend:* Plug a deeper intermediate-complexity backend behind `SimClimate` (possibly paired with `wgpu` acceleration?) addressing structural limits of the 1-level monthly solver: (a) a 2-level baroclinic atmosphere with stationary planetary waves to split subtropical highs into oceanic cells (feeding humid subtropical east coasts) and separate shallow desert summer heat lows from deep moist monsoons, (b) 2-layer QTCM-style moisture & saturation-threshold convection, and (c) coupled surface energy balance with cloud albedo and evaporative cooling.
  - *Exoplanet / Alien World Engine:* Plug an alternative backend behind the `SimClimate` contract supporting custom planetary radius, gravity, rotation rate, **retrograde spin**, high obliquity (`> 45°`), and **tidally locked ("eyeball") worlds**.
- **Worldbuilding & Artistic Control:**
  - *Artistic Climate & Biome Override Layers:* Non-destructive paintable bias/override masks (e.g., magical deserts, eternal winter, custom rain belts) layered cleanly over the pure-physics baseline.
  - *A/B Planetary Preset Comparison Split-View:* Side-by-side or wipe comparison between two climate parameter sets or simulation snapshots inside the editor canvas.
  - *Cartographic & Natural-Color Rendering Modes:* Orbital satellite view (animated seasonal greening, snowline, sea ice), parchment/fantasy inked coastlines, relief hatching, and topographic contours.

### Long-Term Horizon (Mature Ecosystem & Emergent World Layers)
- **Emergent "Living World" Overlays:**
  - *Wind- & Current-Assisted Maritime Trade Routes:* A* pathfinding weighted by simulated seasonal surface winds and ocean currents to reveal realistic Age-of-Sail shipping lanes, choked straits, and natural harbors.
  - *Weather Hazards & Suitability Maps:* Tropical cyclone genesis/track corridors (from SST, Coriolis, and trade winds), agricultural suitability, floodplains, and wildfire-prone belts.
  - *Lightweight Lore & Annotation Layer:* Pins, region/river labels, borders, and travel-time calculators (foot, horse, sail) driven by elevation, biomes, and winds.
