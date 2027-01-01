import {
  CONTINENT_GEOLOGIES,
  CUSTOM_TERRAIN_LIMITS,
  DEFAULT_CUSTOM_TERRAIN_PARAMS as ENGINE_TERRAIN_DEFAULTS,
  DEFAULT_EROSION_PARAMS as ENGINE_EROSION_DEFAULTS,
  DEFAULT_PLANET_PARAMS as ENGINE_PLANET_DEFAULTS,
  EROSION_PARAM_LIMITS,
  EROSION_PRESETS as ENGINE_EROSION_PRESETS,
  PLANET_PARAM_LIMITS,
  PLATE_EDIT_LIMITS,
  REALMS_LIMITS,
  REGION_DETAIL_TIERS,
  REGION_LAYERS,
  REGION_LIMITS,
  TECTONIC_ARCHETYPES as ENGINE_TECTONIC_ARCHETYPES,
  TECTONIC_LIMITS,
} from "../lib/engine.generated";

export type LayerId =
  | "elevation"
  | "biome"
  | "koppen"
  | "zone"
  | "temperature"
  | "precipitation"
  | "soil_moisture"
  | "runoff"
  | "discharge"
  | "lake_mask"
  | "sst"
  | "ocean_current_u"
  | "ocean_current_v"
  | "wind_u"
  | "wind_v"
  | "pressure"
  | "realms"
  | "population";

export type LayerDtype = "f32" | "u8";
export type LayerGridKind = "edit" | "sim";

export interface LayerSpec {
  id: LayerId;
  label: string;
  dtype: LayerDtype;
  grid: LayerGridKind;
  unit: string;
  supportsMonth: boolean;
  requiresSimulation: boolean;
  /** Whether it needs a political map; missing where it does not. */
  requiresRealms?: true;
}

export const LAYER_SPECS: Record<LayerId, LayerSpec> = {
  elevation: {
    id: "elevation",
    label: "Elevation",
    dtype: "f32",
    grid: "edit",
    unit: "m",
    supportsMonth: false,
    requiresSimulation: false,
  },
  biome: {
    id: "biome",
    label: "Biomes",
    dtype: "u8",
    grid: "edit",
    unit: "class",
    supportsMonth: false,
    requiresSimulation: true,
  },
  koppen: {
    id: "koppen",
    label: "Köppen-Geiger",
    dtype: "u8",
    grid: "edit",
    unit: "class",
    supportsMonth: false,
    requiresSimulation: true,
  },
  zone: {
    id: "zone",
    label: "Climate Zones",
    dtype: "u8",
    grid: "edit",
    unit: "class",
    supportsMonth: false,
    requiresSimulation: true,
  },
  temperature: {
    id: "temperature",
    label: "Temperature",
    dtype: "f32",
    grid: "edit",
    unit: "°C",
    supportsMonth: true,
    requiresSimulation: true,
  },
  precipitation: {
    id: "precipitation",
    label: "Precipitation",
    dtype: "f32",
    grid: "edit",
    unit: "mm",
    supportsMonth: true,
    requiresSimulation: true,
  },
  soil_moisture: {
    id: "soil_moisture",
    label: "Soil Moisture",
    dtype: "f32",
    grid: "edit",
    unit: "frac",
    supportsMonth: false,
    requiresSimulation: true,
  },
  runoff: {
    id: "runoff",
    label: "Runoff",
    dtype: "f32",
    grid: "edit",
    unit: "mm/yr",
    supportsMonth: false,
    requiresSimulation: true,
  },
  discharge: {
    id: "discharge",
    label: "River Discharge",
    dtype: "f32",
    grid: "edit",
    unit: "m³/s",
    supportsMonth: false,
    requiresSimulation: true,
  },
  lake_mask: {
    id: "lake_mask",
    label: "Lakes",
    dtype: "u8",
    grid: "edit",
    unit: "mask",
    supportsMonth: false,
    requiresSimulation: true,
  },
  sst: {
    id: "sst",
    label: "Ocean SST",
    dtype: "f32",
    grid: "sim",
    unit: "°C",
    supportsMonth: true,
    requiresSimulation: true,
  },
  ocean_current_u: {
    id: "ocean_current_u",
    label: "Ocean Current U",
    dtype: "f32",
    grid: "sim",
    unit: "m/s",
    supportsMonth: false,
    requiresSimulation: true,
  },
  ocean_current_v: {
    id: "ocean_current_v",
    label: "Ocean Current V",
    dtype: "f32",
    grid: "sim",
    unit: "m/s",
    supportsMonth: false,
    requiresSimulation: true,
  },
  wind_u: {
    id: "wind_u",
    label: "Wind U",
    dtype: "f32",
    grid: "sim",
    unit: "m/s",
    supportsMonth: true,
    requiresSimulation: true,
  },
  wind_v: {
    id: "wind_v",
    label: "Wind V",
    dtype: "f32",
    grid: "sim",
    unit: "m/s",
    supportsMonth: true,
    requiresSimulation: true,
  },
  pressure: {
    id: "pressure",
    label: "Surface Pressure",
    dtype: "f32",
    grid: "sim",
    unit: "Pa",
    supportsMonth: true,
    requiresSimulation: true,
  },
  realms: {
    id: "realms",
    label: "Realms",
    dtype: "u8",
    grid: "edit",
    unit: "class",
    supportsMonth: false,
    requiresSimulation: false,
    requiresRealms: true,
  },
  population: {
    id: "population",
    label: "Population",
    dtype: "f32",
    grid: "edit",
    unit: "people/km²",
    supportsMonth: false,
    requiresSimulation: true,
  },
};

/** User-selectable map layers, grouped as the layer switcher shows them. */
export const LAYER_GROUPS: readonly { label: string; layers: readonly LayerSpec[] }[] = [
  { label: "Terrain", layers: [LAYER_SPECS.elevation] },
  {
    label: "Climate",
    layers: [
      LAYER_SPECS.biome,
      LAYER_SPECS.koppen,
      LAYER_SPECS.temperature,
      LAYER_SPECS.precipitation,
    ],
  },
  {
    label: "Hydrology",
    layers: [LAYER_SPECS.soil_moisture, LAYER_SPECS.runoff, LAYER_SPECS.discharge],
  },
  { label: "Ocean", layers: [LAYER_SPECS.sst] },
];

/** Layers of cities and realms, which the layer switcher shows below the others. */
export const POLITICAL_LAYERS: readonly LayerSpec[] = [LAYER_SPECS.realms, LAYER_SPECS.population];

export function isRegionLayer(layer: LayerId): boolean {
  return (
    (REGION_LAYERS as readonly LayerId[]).includes(layer) ||
    layer === "realms" ||
    layer === "population"
  );
}

export const REGION_LAYER_GROUPS = LAYER_GROUPS.map((group) => ({
  ...group,
  layers: group.layers.filter((layer) => isRegionLayer(layer.id)),
})).filter((group) => group.layers.length > 0);

/** Layers that can be exported as pictures. */
export const DISPLAY_LAYERS: readonly LayerSpec[] = LAYER_GROUPS.flatMap((group) => group.layers);

export interface PlanetParams {
  global_temp_offset_c: number;
  axial_tilt_deg: number;
  sea_level_offset_m: number;
  moisture_factor: number;
}

export const DEFAULT_PLANET_PARAMS: PlanetParams = ENGINE_PLANET_DEFAULTS;

/** Engine-enforced limits plus the slider step each control uses. */
export const PLANET_PARAM_BOUNDS = {
  global_temp_offset_c: { ...PLANET_PARAM_LIMITS.global_temp_offset_c, step: 0.5 },
  axial_tilt_deg: { ...PLANET_PARAM_LIMITS.axial_tilt_deg, step: 0.5 },
  sea_level_offset_m: { ...PLANET_PARAM_LIMITS.sea_level_offset_m, step: 25 },
  moisture_factor: { ...PLANET_PARAM_LIMITS.moisture_factor, step: 0.05 },
} as const;

export function slugifyFilename(name: string, fallback = "world"): string {
  const slug = name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "");
  return slug || fallback;
}

export interface GeoCropBounds {
  lat_min_deg: number;
  lat_max_deg: number;
  lon_min_deg: number;
  lon_max_deg: number;
}

export interface ViewportBookmark {
  id: string;
  name: string;
  center_lat_deg: number;
  center_lon_deg: number;
  zoom: number;
  crop_bounds: GeoCropBounds | null;
}

export interface SimGridPreset {
  id: string;
  width: number;
  height: number;
}

export const SIM_GRID_PRESETS: readonly SimGridPreset[] = [
  { id: "fast", width: 180, height: 90 },
  { id: "detailed", width: 360, height: 180 },
  { id: "ultra", width: 540, height: 270 },
  { id: "extreme", width: 720, height: 360 },
];

export interface WorldMeta {
  name: string;
  engine_id: string;
  engine_version: string;
  edit_width: number;
  edit_height: number;
  sim_width: number;
  sim_height: number;
  params: PlanetParams;
  has_simulation: boolean;
  simulation_stale: boolean;
  terrain_revision: number;
  /** Whether the world has plates to edit: it was built from them, or began as a blank ocean. */
  has_plates: boolean;
  min_elevation_m: number;
  max_elevation_m: number;
  land_fraction: number;
  undo_depth: number;
  redo_depth: number;
  /** Steps that `undoRealms` and `redoRealms` can take, apart from those of the terrain. */
  realms_undo_depth: number;
  realms_redo_depth: number;
  bookmarks: ViewportBookmark[];
  /** The regional map currently open from this world. */
  region: RegionMeta | null;
  /** All regional maps saved with this world, in creation order. */
  regions: RegionMeta[];
  /** Summary of the political map, if the world has one. */
  realms: RealmsMeta | null;
}

/** What the user chooses before cities and realms are made; mirrors `RealmSettings` in Rust. */
export interface RealmSettings {
  /** How many people the land feeds, relative to the default. */
  population: number;
  /** Usual travel time between neighbouring cities on land (`days`). */
  city_spacing_days: number;
  /** Number of realms, or `null` for as many as the provinces suggest. */
  realms: number | null;
  /** Share of the land in provinces that no realm claims. */
  wilderness: number;
  seed: number;
}

/** Engine-enforced limits plus the slider step each control uses. */
export const REALMS_BOUNDS = {
  population: { ...REALMS_LIMITS.population, step: 0.05 },
  city_spacing_days: { ...REALMS_LIMITS.city_spacing_days, step: 1 },
  wilderness: { ...REALMS_LIMITS.wilderness, step: 0.05 },
} as const;

export interface RealmsProgress {
  fraction: number;
}

export type RealmsProgressCb = (progress: RealmsProgress) => void;

export interface RealmsMeta {
  settings: RealmSettings;
  /** Whether terrain, sea level, or climate changed since the map was made. */
  outdated: boolean;
  /** Counts the times that this world's political map was made or updated. */
  revision: number;
  city_count: number;
  flooded_city_count: number;
  province_count: number;
  realm_count: number;
  /** Ids that the next city, province, and realm of the user get. */
  next_ids: { city: number; province: number; realm: number };
  /** What the next generated map keeps, with everything that locked realms hold. */
  fixed_city_count: number;
  fixed_province_count: number;
  fixed_realm_count: number;
}

/** One change to the political map; mirrors `RealmEdit` in Rust. */
export type RealmEdit =
  | { kind: "rename_city" | "rename_province" | "rename_realm"; id: number; name: string }
  | { kind: "add_city"; lat_deg: number; lon_deg: number }
  | { kind: "move_city"; id: number; lat_deg: number; lon_deg: number }
  | { kind: "remove_city" | "dissolve_realm"; id: number }
  | {
      kind: "split_province" | "set_province_capital" | "set_realm_capital" | "create_realm";
      city: number;
    }
  | { kind: "merge_provinces"; from: number; into: number }
  | { kind: "assign_province"; id: number; realm: number | null }
  | { kind: "set_color"; realm: number; color: number }
  | { kind: "set_overlord"; realm: number; overlord: number | null }
  | { kind: "set_locked"; realm: number; locked: boolean };

/** Why a city stands where it does. */
export type SiteKind =
  | "plain"
  | "pass"
  | "coast"
  | "sheltered_coast"
  | "lake_shore"
  | "river"
  | "head_of_navigation"
  | "confluence"
  | "river_mouth"
  | "river_crossing"
  | "crossroads"
  | "border_crossing"
  | "waystation"
  | "roadside"
  | "lake_outlet"
  | "fishing_cove"
  | "oasis"
  | "marsh_edge"
  | "valley_mouth"
  | "pasture";

export interface City {
  id: number;
  lat_deg: number;
  lon_deg: number;
  name: string;
  population: number;
  /** Urban population sustained by trade (`P_local = population - trade_population`). */
  trade_population: number;
  province: number;
  site: SiteKind;
  /** People close enough to bring it food, weighted by how near they are. */
  people_nearby: number;
  /** Whether ships can land. */
  is_port: boolean;
  /** Whether the next generated map keeps it. */
  is_fixed: boolean;
  /** Whether the sea or a lake covers it now. */
  is_flooded: boolean;
}

/** The place in a land that lies farthest from its edges, which suits its name best. */
export interface NameAnchor {
  lat_deg: number;
  lon_deg: number;
  /** Distance to the closest edge or shore. */
  radius_km: number;
}

export interface Province {
  id: number;
  /** Id of the city that governs it. */
  capital: number;
  name: string;
  realm: number | null;
  area_km2: number;
  population: number;
  /** Missing where no land is left above the sea. */
  anchor: NameAnchor | null;
}

export interface Realm {
  id: number;
  capital: number;
  name: string;
  /** Id of the realm that it is a vassal of. */
  overlord: number | null;
  /** Number of its colour; see `realmRgb`. */
  color: number;
  anchor: NameAnchor | null;
}

export type RouteWay = "road" | "boat";
export type RouteLevel = "minor" | "common" | "main";
export type WaterSpanKind = "river" | "open_water";

export interface WaterSpan {
  kind: WaterSpanKind;
  /** Index of the first vertex belonging to this span. */
  start: number;
}

/** Latitudes and longitudes (`deg`) of the points along a line, in turn. */
export type LatLonLine = Float32Array;

export interface Route {
  cities: [number, number];
  way: RouteWay;
  level: RouteLevel;
  /** Travel time, as the mean of both ways (`days`). */
  days: number;
  water_spans?: WaterSpan[];
  line: LatLonLine;
}

export interface Border {
  /** Ids of the provinces to the left and right of the line; `null` where nobody rules. */
  provinces: [number | null, number | null];
  line: LatLonLine;
}

/** Cities, routes, provinces, and realms of a world. */
export interface PoliticalMap {
  revision: number;
  cities: City[];
  provinces: Province[];
  realms: Realm[];
  borders: Border[];
  routes: Route[];
  /** Ids of the lands that the next generated map keeps, and of the realms that are locked. */
  kept: { provinces: number[]; realms: number[]; locked: number[] };
}

/** Part of the world that a regional map covers: a rectangle in its own map projection. */
export interface RegionFrame {
  center_lat_deg: number;
  center_lon_deg: number;
  width_km: number;
  height_km: number;
}

/** Working-cell budget that determines a regional map's cell size. */
export type RegionDetail = keyof typeof REGION_DETAIL_TIERS;

/** Optional world province or realm a regional map was framed around (live highlight only). */
export type RegionFocus =
  | { kind: "province"; id: number }
  | { kind: "realm"; id: number };

export type SettlementTier = "town" | "village";

export interface RegionalSettlement {
  id: number;
  tier: SettlementTier;
  lat_deg: number;
  lon_deg: number;
  name: string;
  population: number;
  trade_population?: number;
  province: number | null;
  site: SiteKind;
  people_nearby: number;
  is_port: boolean;
  is_fixed: boolean;
}

export interface UrbanFootprint {
  area_km2: number;
  cell_count: number;
  /** Closed smoothed outer polygon rings in planar map metres (`[east_m, north_m]`). */
  rings_m: [number, number][][];
}

export interface RegionalSettlementView extends RegionalSettlement {
  east_m: number;
  north_m: number;
  footprint: UrbanFootprint | null;
}

export type RegionalEndpoint =
  | { kind: "world_city"; id: number }
  | { kind: "regional"; id: number };

export interface RegionalRouteView {
  endpoints: [RegionalEndpoint, RegionalEndpoint];
  way: RouteWay;
  level: RouteLevel;
  days: number;
  traffic: number;
  water_spans?: WaterSpan[];
  line_m: [number, number][];
}

export interface ProjectedWorldCity {
  city_id: number;
  snapped_lat_deg: number;
  snapped_lon_deg: number;
  east_m: number;
  north_m: number;
  province: number;
  footprint: UrbanFootprint | null;
}

export interface ProjectedBorder {
  provinces: [number | null, number | null];
  line_m: [number, number][];
}

export interface ProjectedWorldRoute {
  cities: [number, number];
  way: RouteWay;
  level: RouteLevel;
  days: number;
  traffic: number;
  water_spans?: WaterSpan[];
  line_m: [number, number][];
}

/** Where the name of a province or realm fits on the part of it that a regional map shows. */
export interface ProjectedName {
  id: number;
  anchor: NameAnchor;
}

export interface ProjectedWorldPolitical {
  cities: ProjectedWorldCity[];
  borders: ProjectedBorder[];
  routes: ProjectedWorldRoute[];
  province_names: ProjectedName[];
  realm_names: ProjectedName[];
}

export interface RegionalRealmSettings {
  town_density: number;
  village_density: number;
  seed: number;
}

export type RegionalEdit =
  | { kind: "rename"; settlement: number; name: string }
  | { kind: "add"; tier: SettlementTier; lat_deg: number; lon_deg: number; name?: string | null }
  | { kind: "move"; settlement: number; lat_deg: number; lon_deg: number }
  | { kind: "remove"; settlement: number }
  | { kind: "set_tier"; settlement: number; tier: SettlementTier };

export interface RegionalRealmsMeta {
  settings: RegionalRealmSettings;
  outdated: boolean;
  revision: number;
  town_count: number;
  village_count: number;
  route_count: number;
  fixed_count: number;
  next_id: number;
  can_undo: boolean;
  can_redo: boolean;
}

export interface RegionRealmsView {
  projected: ProjectedWorldPolitical;
  settlements: RegionalSettlementView[];
  routes: RegionalRouteView[];
  settings: RegionalRealmSettings;
  outdated: boolean;
  revision: number;
  has_generated: boolean;
  undo_depth: number;
  redo_depth: number;
}

/** A regional map to be made; mirrors `RegionSpec` in the engine. */
export interface RegionSpec extends RegionFrame {
  name: string;
  /** Seed of the detail that the world does not have. */
  variation: number;
  /** Strength of that detail, `1` as the climate and relief suggest. */
  ruggedness: number;
  /** Working-cell budget that determines the cell size. */
  detail: RegionDetail;
  /** Optional world province or realm this region was framed around. */
  focus?: RegionFocus | null;
}

export interface RegionMeta extends RegionSpec {
  /** Permanent identifier of this region within the project. */
  id: string;
  /** Counts finished builds/updates of this region, to tell them apart. */
  revision: number;
  cell_m: number;
  /** Columns and rows of its rasters, which are flat maps with open edges. */
  width: number;
  height: number;
  /** Whether the world data in this region's snapshot has changed since it was made. */
  outdated: boolean;
  /** Summary of saved regional towns, villages, and roads, if generated. */
  realms_meta?: RegionalRealmsMeta | null;
}

/** Engine-enforced limits plus the slider step each control uses. */
export const REGION_BOUNDS = {
  width_km: { ...REGION_LIMITS.width_km, step: 10 },
  height_km: { ...REGION_LIMITS.height_km, step: 10 },
  ruggedness: { ...REGION_LIMITS.ruggedness, step: 0.05 },
} as const;

export interface RegionProgress {
  fraction: number;
}

export type RegionProgressCb = (progress: RegionProgress) => void;

/** Rivers of a region as lines that go downstream. */
export interface RegionRivers {
  /** Number of points of each line. */
  counts: Uint32Array;
  /** Position (`m` east and north of the middle) and discharge (`m³/s`) of all points, line by line. */
  points: Float32Array;
}

export type SimStage =
  | "OceanGyresAndSst"
  | "SurfacePressureAndWinds"
  | "SurfaceTemperature"
  | "MoistureAndPrecipitation"
  | "HydrologyAndBiomes";

export interface SimProgress {
  stage: SimStage;
  stage_label: string;
  fraction: number;
  message: string;
}

export type ProgressCb = (progress: SimProgress) => void;

export interface SimSummary {
  sim_width: number;
  sim_height: number;
  edit_width: number;
  edit_height: number;
  elapsed_ms: number;
  temp_mean_c: number;
  global_mean_precip_mm_yr: number;
  freshwater_lake_count: number;
  endorheic_lake_count: number;
  max_discharge_m3ps: number;
  koppen_class_count: number;
  biome_class_count: number;
}

export type BrushKind =
  | "raise"
  | "lower"
  | "set_altitude"
  | "flatten"
  | "smooth"
  | "mountain_ridge"
  | "erode";

export type ErosionBrushMode = "combined" | "hydraulic" | "thermal";

export type ErosionPreset = "subtle" | "mature" | "alpine" | "ancient";

export interface GlobalErosionConfig {
  iterations: number;
  hydraulic_strength: number;
  thermal_strength: number;
  talus_angle_deg: number;
  deposition_fraction: number;
  uplift_preservation: number;
  protect_ocean: boolean;
  wear_coasts: boolean;
  use_simulated_weather: boolean;
}

export const EROSION_PRESETS: Record<ErosionPreset, GlobalErosionConfig> = ENGINE_EROSION_PRESETS;

export const DEFAULT_GLOBAL_EROSION_CONFIG: GlobalErosionConfig = {
  ...ENGINE_EROSION_PRESETS.mature,
  ...ENGINE_EROSION_DEFAULTS,
};

/** Engine-enforced erosion limits plus the slider step each control uses. */
export const EROSION_PARAM_BOUNDS = {
  iterations: { ...EROSION_PARAM_LIMITS.iterations, step: 1 },
  hydraulic_strength: { ...EROSION_PARAM_LIMITS.hydraulic_strength, step: 0.05 },
  thermal_strength: { ...EROSION_PARAM_LIMITS.thermal_strength, step: 0.05 },
  talus_angle_deg: { ...EROSION_PARAM_LIMITS.talus_angle_deg, step: 0.1 },
  deposition_fraction: { ...EROSION_PARAM_LIMITS.deposition_fraction, step: 0.05 },
  uplift_preservation: { ...EROSION_PARAM_LIMITS.uplift_preservation, step: 0.05 },
} as const;

export interface ErosionProgress {
  iteration: number;
  total_iterations: number;
  fraction: number;
  message: string;
}

export type ErosionProgressCb = (progress: ErosionProgress) => void;

export interface GlobalErosionSummary {
  iterations: number;
  elapsed_ms: number;
  mean_abs_delta_m: number;
  max_incision_m: number;
  max_deposition_m: number;
  used_simulated_weather: boolean;
}

export interface ErosionRunResult {
  meta: WorldMeta;
  summary: GlobalErosionSummary;
}

export type BrushFalloff = "smooth" | "linear" | "sharp";

export type BrushLock = "none" | "land_only" | "ocean_only";

export interface BrushStroke {
  kind: BrushKind;
  lat_deg: number;
  lon_deg: number;
  radius_km: number;
  strength: number;
  falloff?: BrushFalloff;
  target_elevation_m?: number;
  lock?: BrushLock;
  stroke_id?: number;
  seed?: number;
  erosion_mode?: ErosionBrushMode;
}

export interface DirtyRect {
  x: number;
  y: number;
  width: number;
  height: number;
  terrain_revision: number;
}

export interface DirtyPatch {
  rect: DirtyRect;
  /** Row-major `f32` effective elevation values covering `rect` (`width * height` floats). */
  elevation: Float32Array;
  canUndo: boolean;
  canRedo: boolean;
}

export interface CustomTerrainParams {
  ocean_fraction: number;
  fragmentation: number;
  coastline_ruggedness: number;
  mountain_height_m: number;
  mountain_coverage: number;
  latitude_bias: number;
  shelf_width: number;
}

export const DEFAULT_CUSTOM_TERRAIN_PARAMS: CustomTerrainParams = ENGINE_TERRAIN_DEFAULTS;

/** Engine-enforced limits plus the slider step each control uses. */
export const CUSTOM_TERRAIN_BOUNDS = {
  ocean_fraction: { ...CUSTOM_TERRAIN_LIMITS.ocean_fraction, step: 0.01 },
  fragmentation: { ...CUSTOM_TERRAIN_LIMITS.fragmentation, step: 0.01 },
  coastline_ruggedness: { ...CUSTOM_TERRAIN_LIMITS.coastline_ruggedness, step: 0.01 },
  mountain_height_m: { ...CUSTOM_TERRAIN_LIMITS.mountain_height_m, step: 100 },
  mountain_coverage: { ...CUSTOM_TERRAIN_LIMITS.mountain_coverage, step: 0.01 },
  latitude_bias: { ...CUSTOM_TERRAIN_LIMITS.latitude_bias, step: 0.05 },
  shelf_width: { ...CUSTOM_TERRAIN_LIMITS.shelf_width, step: 0.01 },
} as const;

/** Controls of the plate generator without its seeds. */
export type TectonicControls = Record<keyof typeof TECTONIC_LIMITS, number>;

export interface TectonicParams extends TectonicControls {
  /** Seed for plates, continents, and their history. */
  layout_seed: number;
  /** Seed for coastline and terrain detail; changing it keeps the layout. */
  detail_seed: number;
}

export type TectonicArchetype = keyof typeof ENGINE_TECTONIC_ARCHETYPES;

export const TECTONIC_ARCHETYPES: Record<TectonicArchetype, TectonicControls> =
  ENGINE_TECTONIC_ARCHETYPES;

/** Engine-enforced limits plus the slider step of each control offered in the editor. */
export const TECTONIC_BOUNDS = {
  ocean_fraction: { ...TECTONIC_LIMITS.ocean_fraction, step: 0.01 },
  continent_count: { ...TECTONIC_LIMITS.continent_count, step: 1 },
  tectonic_activity: { ...TECTONIC_LIMITS.tectonic_activity, step: 0.05 },
  coastline_detail: { ...TECTONIC_LIMITS.coastline_detail, step: 0.05 },
  shelf_width: { ...TECTONIC_LIMITS.shelf_width, step: 0.05 },
  globe_tilt_deg: { ...TECTONIC_LIMITS.globe_tilt_deg, step: 5 },
  globe_tilt_lon_deg: { ...TECTONIC_LIMITS.globe_tilt_lon_deg, step: 5 },
} as const;

export interface LayoutPreviewRequest {
  tectonics: TectonicParams;
  width: number;
  height: number;
}

/** Quick look at the plate layout of a tectonic world; all rasters share the same grid. */
export interface LayoutPreview {
  width: number;
  height: number;
  /** Height of the crust before mountains and rivers form (`m`). */
  elevation: Float32Array;
  /** Index into `PROVINCE_NAMES`. */
  province: Uint8Array;
  plate: Uint8Array;
  /** `0` away from plate boundaries, else 1 + index into `BOUNDARY_NAMES`. */
  boundary: Uint8Array;
}

/** How a plate moves, seen from the point it is held by. */
export interface PlateMotion {
  speed_cm_yr: number;
  /** Heading, clockwise from north. */
  bearing_deg: number;
  /** Turning on the spot; positive is clockwise. */
  spin_deg_per_myr: number;
}

/** One change to the plates of the open world; mirrors `PlateEdit` in the engine. */
export type PlateEdit =
  | ({ kind: "set_motion"; plate: number } & PlateMotion)
  | { kind: "move"; plate: number; lat_deg: number; lon_deg: number }
  | { kind: "turn"; plate: number; turn_deg: number }
  | { kind: "add_ocean_plate"; lat_deg: number; lon_deg: number; radius_km: number }
  | { kind: "resize_ocean_plate"; plate: number; radius_km: number }
  | { kind: "remove_ocean_plate"; plate: number }
  | {
      kind: "split_plate";
      plate: number;
      from_lat_deg: number;
      from_lon_deg: number;
      to_lat_deg: number;
      to_lon_deg: number;
    }
  | { kind: "join_plates"; plate: number; with: number }
  | {
      kind: "paint_continent";
      /** Course of the stroke as latitude and longitude; a single point for a click. */
      points: readonly (readonly [number, number])[];
      width_km: number;
      geology: ContinentGeology;
    }
  | { kind: "remove_continent"; plate: number; lat_deg: number; lon_deg: number };

/** What the crust of a painted continent is made of. */
export type ContinentGeology = (typeof CONTINENT_GEOLOGIES)[number]["id"];

export interface PlateInfo extends PlateMotion {
  id: number;
  lat_deg: number;
  lon_deg: number;
  /** Number of continents, or parts of them, that the plate carries. */
  continents: number;
  /** Reach of an ocean plate; `null` where there is no single reach to change. */
  radius_km: number | null;
}

export interface PlateEditRequest {
  /** Edits in order, starting from the world's own plates. */
  edits: readonly PlateEdit[];
  /** Holds the sea at a level reported by an earlier preview instead of keeping the ocean share. */
  sea_level_crust_km?: number;
}

export interface PlatePreviewRequest extends PlateEditRequest {
  width: number;
  height: number;
}

/** Quick look at edited plates; the rasters share one grid. */
export interface PlatePreview {
  width: number;
  height: number;
  /** Bytes of the crust's effective height (`f32`, `m`) before mountains and rivers form. */
  elevation: Uint8Array;
  /** `PlateInfo.id` of the plate in each cell. */
  plate: Uint8Array;
  /** `PLATE_SEGMENT_FLOATS` values per piece of boundary: both ends as latitude and longitude
   * (`deg`), closing speed (negative where plates part), and sliding speed (`cm/yr`). */
  segments: Float32Array;
  /** `PLATE_SEGMENT_CLASSES` values per piece: index into `BOUNDARY_SETTINGS`, and the plates below
   * and above. */
  segmentClasses: Uint8Array;
  plates: readonly PlateInfo[];
  /** `PlateInfo.id` of the plate that the next change to add or split one creates. */
  next_plate_id: number;
  sea_level_crust_km: number;
  ocean_fraction: number;
  /** Share the world started with; `null` if it had no continents. */
  original_ocean_fraction: number | null;
  /** Whether rebuilding would discard changes made to the terrain by other means. */
  sculpted: boolean;
}

export const PLATE_SEGMENT_FLOATS = 6;
export const PLATE_SEGMENT_CLASSES = 3;

/** Engine-enforced limits plus the slider step of each control. */
export const PLATE_EDIT_BOUNDS = {
  speed_cm_yr: { ...PLATE_EDIT_LIMITS.speed_cm_yr, step: 0.1 },
  spin_deg_per_myr: { ...PLATE_EDIT_LIMITS.spin_deg_per_myr, step: 0.05 },
  radius_km: { ...PLATE_EDIT_LIMITS.radius_km, step: 100 },
  continent_width_km: { ...PLATE_EDIT_LIMITS.continent_width_km, step: 50 },
  continent_length_km: { ...PLATE_EDIT_LIMITS.continent_length_km, step: 100 },
} as const;

/** Progress of world creation; stage names come from the engine. */
export interface WorldBuildProgress {
  stage: "terrain" | "layout" | "mountains" | "valleys";
  stage_label: string;
  /** Position of the stage, from 1. */
  step: number;
  steps: number;
  fraction: number;
  message: string;
}

export type WorldBuildProgressCb = (progress: WorldBuildProgress) => void;

export type NewWorldTerrain =
  | {
      mode: "blank_ocean";
      name: string;
      depth_m?: number;
      /** Shapes the outlines of plates and continents that are added later. */
      seed?: number;
    }
  | {
      mode: "procedural";
      name: string;
      seed: number;
      custom?: CustomTerrainParams;
    }
  | {
      mode: "tectonic";
      name: string;
      tectonics: TectonicParams;
    }
  | {
      mode: "synthetic";
      preset: "cordillera" | "supercontinent" | "archipelago";
      name?: string;
      seed?: number;
    };

export type TerrainPreviewRequest = NewWorldTerrain & {
  width?: number;
  height?: number;
};

export type NewWorldSpec = NewWorldTerrain & {
  width: number;
  height: number;
  sim_width?: number;
  sim_height?: number;
  params?: PlanetParams;
};

export interface HeightmapImportConfig {
  name: string;
  target_width: number;
  target_height: number;
  min_elevation_m: number;
  max_elevation_m: number;
  sea_level_norm: number;
  auto_bathymetry: boolean;
  seed?: number;
}

export interface CellClimateReport {
  lat_deg: number;
  lon_deg: number;
  elevation_m: number;
  is_land: boolean;
  has_simulation: boolean;
  koppen_code: string | null;
  zone_code: string | null;
  biome_code: string | null;
  lake_kind: string | null;
  /** Special ground that only regional maps show. */
  ground_kind: "marsh" | "dry_pan" | null;
  discharge_m3ps: number | null;
  annual_precip_mm: number | null;
  annual_runoff_mm: number | null;
  mean_soil_moisture: number | null;
  mean_temp_c: number | null;
  monthly_temp_c: number[] | null;
  monthly_precip_mm: number[] | null;
}

export type ExportFormat =
  | "png_render"
  | "heightmap16_bit"
  | "categorical_masks"
  | "game_data_bundle";

export type BundleEncoding = "raw_binary" | "png16_bit";
export type BundleResolution = "edit_grid" | "sim_grid";

export type ExportMonthlyLayer =
  | "temperature"
  | "precipitation"
  | "soil_moisture"
  | "runoff"
  | "wind_u"
  | "wind_v"
  | "sst"
  | "sea_ice_mask"
  | "ocean_current_u"
  | "ocean_current_v";

export interface ExportOverlayConfig {
  hillshade: boolean;
  coastlines: boolean;
  lakes: boolean;
  rivers: boolean;
  include_legend: boolean;
}

export interface ExportRequest {
  format: ExportFormat;
  destination_path: string;
  layer?: LayerId;
  month?: number | null;
  include_monthly_sequence?: boolean;
  overlays?: ExportOverlayConfig;
  crop?: GeoCropBounds | null;
  bundle_encoding?: BundleEncoding;
  bundle_resolution?: BundleResolution;
  as_zip?: boolean;
  include_rivers_json?: boolean;
  monthly_layers?: ExportMonthlyLayer[];
}

export interface ExportReport {
  format: ExportFormat;
  output_path: string;
  files_written: string[];
  total_bytes: number;
}

export interface ExportOutcome {
  label: string;
  fileCount: number;
  bytes: number;
}

export interface SaveProjectOutcome {
  path: string | null;
  filename: string;
  bytes: number;
}

export interface RiverPolyline {
  /** Ordered vertices `[lon_deg, lat_deg, discharge_m3ps]` from upstream to downstream. */
  vertices: [number, number, number][];
}

export interface RiverNetwork {
  min_discharge_m3ps: number;
  max_discharge_m3ps: number;
  polylines: RiverPolyline[];
}

/**
 * Stable machine-readable error codes. Engine codes mirror `EngineError::code()` in
 * `crates/engine/src/error.rs`; shell codes mirror `CODE_*` there; client codes are raised by the
 * bridges themselves. UI logic must branch on these, never on message text.
 */
export const ERROR_CODES = {
  // Engine (`EngineError::code`).
  invalidDimensions: "invalid_dimensions",
  bufferLengthMismatch: "buffer_length_mismatch",
  invalidParameter: "invalid_parameter",
  nonFiniteValue: "non_finite_value",
  gridDimensionMismatch: "grid_dimension_mismatch",
  solverNotConverged: "solver_not_converged",
  cancelled: "cancelled",
  sessionPoisoned: "session_poisoned",
  simulationRequired: "simulation_required",
  simulationOutdated: "simulation_outdated",
  noRegion: "no_region",
  noRealms: "no_realms",
  unknownLayer: "unknown_layer",
  invalidImage: "invalid_image",
  invalidProject: "invalid_project",
  exportFailed: "export_failed",
  invalidPlates: "invalid_plates",
  noPlates: "no_plates",
  invalidRealmEdit: "invalid_realm_edit",
  notImplemented: "not_implemented",
  // Shell (`CODE_*`).
  badRequest: "bad_request",
  notFound: "not_found",
  internal: "internal",
  // Client side.
  unknown: "unknown",
  streamInterrupted: "stream_interrupted",
  unsupported: "unsupported",
} as const;

export type ErrorCode = (typeof ERROR_CODES)[keyof typeof ERROR_CODES];

/** Error thrown by every `EngineBridge` method: a stable `code` plus a human-readable `message`. */
export class BridgeError extends Error {
  /** Known codes are listed in `ERROR_CODES`; a newer backend may send others. */
  readonly code: string;
  /** Position of the plate edit at fault in the list that was sent, where the engine names it. */
  readonly editIndex: number | undefined;

  constructor(code: string, message: string, editIndex?: number) {
    super(message);
    this.name = "BridgeError";
    this.code = code;
    this.editIndex = editIndex;
  }
}

/**
 * Normalizes anything thrown across the engine boundary into a `BridgeError`. Understands the
 * `{ code, message, edit_index? }` payload Tauri rejects with, legacy plain-string rejections, and `Error`s.
 */
export function toBridgeError(err: unknown): BridgeError {
  if (err instanceof BridgeError) return err;
  if (typeof err === "object" && err !== null) {
    const { code, message, edit_index } = err as {
      code?: unknown;
      message?: unknown;
      edit_index?: unknown;
    };
    if (typeof code === "string" && typeof message === "string") {
      return new BridgeError(
        code,
        message,
        typeof edit_index === "number" ? edit_index : undefined,
      );
    }
  }
  if (err instanceof Error) return new BridgeError(ERROR_CODES.unknown, err.message);
  return new BridgeError(ERROR_CODES.unknown, String(err));
}

/** Human-readable text for any thrown value (never inspect it to make decisions; use the code). */
export function errorText(err: unknown): string {
  return toBridgeError(err).message;
}

export function hasErrorCode(err: unknown, code: ErrorCode): boolean {
  return err instanceof BridgeError ? err.code === code : toBridgeError(err).code === code;
}

export interface EngineBridge {
  getWorldMeta(): Promise<WorldMeta>;
  fetchLayerBinary(layer: LayerId, month?: number): Promise<LayerRaster>;
  fetchRiverNetwork(minDischargeM3ps?: number): Promise<RiverNetwork>;
  /** Rejects with `no_realms` while the world has no political map. */
  fetchPoliticalMap(): Promise<PoliticalMap>;
  /** Makes a new political map from an up-to-date simulation. */
  generateRealms(settings: RealmSettings, onProgress: RealmsProgressCb): Promise<WorldMeta>;
  /** Redoes the political map on the current simulation, keeping its cities and realms. */
  updateRealms(onProgress: RealmsProgressCb): Promise<WorldMeta>;
  /** Changes the political map and fixes what it concerns. Edits that move land take a while and
   * need an up-to-date simulation. Rejects with `invalid_realm_edit` if it makes no sense. */
  editRealms(edit: RealmEdit, onProgress: RealmsProgressCb): Promise<WorldMeta>;
  /** Takes back the last change to the political map, a generated one included. */
  undoRealms(): Promise<WorldMeta>;
  redoRealms(): Promise<WorldMeta>;
  /** Stops a running `generateRealms`, `updateRealms`, or `editRealms`, which then rejects as cancelled and
   * changes nothing. */
  cancelRealms(): Promise<void>;
  applyBrush(stroke: BrushStroke): Promise<DirtyPatch>;
  undoTerrain(): Promise<DirtyPatch | null>;
  redoTerrain(): Promise<DirtyPatch | null>;
  previewTerrain(req: TerrainPreviewRequest): Promise<LayerRaster>;
  previewLayout(req: LayoutPreviewRequest): Promise<LayoutPreview>;
  createWorld(spec: NewWorldSpec, onProgress: WorldBuildProgressCb): Promise<WorldMeta>;
  previewPlates(req: PlatePreviewRequest): Promise<PlatePreview>;
  /** Replaces the open world's terrain with one built from its edited plates. */
  rebuildPlates(req: PlateEditRequest, onProgress: WorldBuildProgressCb): Promise<WorldMeta>;
  /** Stops a running `createWorld` or `rebuildPlates`, which then rejects as cancelled and changes
   * nothing. */
  cancelCreateWorld(): Promise<void>;
  /** Makes a regional map of the open world, saves it, and opens it as `WorldMeta.region`. */
  createRegion(spec: RegionSpec, onProgress: RegionProgressCb): Promise<WorldMeta>;
  /** Reopens a saved region by recalculating its rivers, climate, and biomes. */
  openRegion(id: string): Promise<WorldMeta>;
  /** Rebuilds a saved region from the current simulation, keeping its ID and name. */
  updateRegion(id: string, onProgress: RegionProgressCb): Promise<WorldMeta>;
  /** Renames a saved region. */
  renameRegion(id: string, name: string): Promise<WorldMeta>;
  /** Deletes a saved region, closing it if currently open. */
  deleteRegion(id: string): Promise<WorldMeta>;
  /** Stops a running `createRegion`, which then rejects as cancelled and changes nothing. */
  cancelCreateRegion(): Promise<void>;
  fetchRegionLayer(layer: LayerId, month?: number): Promise<LayerRaster>;
  /** Ids of `REGION_COVER`. */
  fetchRegionCover(): Promise<LayerRaster>;
  fetchRegionRivers(): Promise<RegionRivers>;
  inspectRegionPoint(lat: number, lon: number): Promise<CellClimateReport>;
  regionFrameFromFocus(focus: RegionFocus): Promise<RegionFrame>;
  fetchRegionRealms(): Promise<RegionRealmsView | null>;
  generateRegionRealms(settings?: RegionalRealmSettings): Promise<WorldMeta>;
  updateRegionRealms(): Promise<WorldMeta>;
  editRegionRealms(edit: RegionalEdit): Promise<WorldMeta>;
  undoRegionRealms(): Promise<WorldMeta>;
  redoRegionRealms(): Promise<WorldMeta>;
  importHeightmap(pngBytes: ArrayBuffer, cfg: HeightmapImportConfig): Promise<WorldMeta>;
  renameWorld(name: string): Promise<WorldMeta>;
  setBookmarks(bookmarks: ViewportBookmark[]): Promise<WorldMeta>;
  saveProject(existingPath?: string | null): Promise<SaveProjectOutcome | null>;
  openProjectDialog(): Promise<{ meta: WorldMeta; path: string | null } | null>;
  loadProjectFromPath?(path: string): Promise<WorldMeta>;
  loadProjectFromBytes(bytes: ArrayBuffer): Promise<WorldMeta>;
  runSimulation(
    params: PlanetParams,
    onProgress: ProgressCb,
    simGrid?: { width: number; height: number },
  ): Promise<SimSummary>;
  runGlobalErosion(
    config: GlobalErosionConfig,
    onProgress: ErosionProgressCb,
  ): Promise<ErosionRunResult>;
  setPlanetParams(
    params: PlanetParams,
    simGrid?: { width: number; height: number },
  ): Promise<WorldMeta>;
  inspectPoint(lat: number, lon: number): Promise<CellClimateReport>;
  exportInteractive(req: ExportRequest): Promise<ExportOutcome | null>;
  exportRegionInteractive(req: ExportRequest): Promise<ExportOutcome | null>;
  confirmDiscardChanges?(message: string): Promise<boolean>;
  takeLaunchOpenPath?(): Promise<string | null>;
  onOpenFileRequest?(cb: (path: string) => void): Promise<() => void>;
  onCloseRequested?(cb: () => Promise<boolean>): Promise<() => void>;
  onNativeMenuAction?(cb: (actionId: string) => void): Promise<() => void>;
}

const DIRTY_PATCH_HEADER_BYTES = 28;
const LAYER_WIRE_HEADER_BYTES = 8;

/**
 * A raster layer with the exact dimensions the engine encoded it at.
 *
 * `bytes` is a zero-copy `Uint8Array` view directly over the IPC `ArrayBuffer` (starting at byte
 * offset `8`, which is 4-byte aligned for zero-copy `Float32Array` views).
 */
export interface LayerRaster {
  bytes: Uint8Array;
  width: number;
  height: number;
}

/** Zero-copy `Float32Array` view over a 4-byte-aligned `LayerRaster.bytes` slice. */
export function rasterAsFloat32(bytes: Uint8Array): Float32Array {
  return new Float32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4);
}

/**
 * Decodes the `[width:u32, height:u32, raster bytes...]` frame emitted by Rust
 * `WorldState::layer_wire_bytes()` zero-copy (no `ArrayBuffer.slice` copy).
 */
export function decodeLayerWire(frame: ArrayBuffer): LayerRaster {
  if (frame.byteLength < LAYER_WIRE_HEADER_BYTES) {
    throw new Error(`Layer binary payload too small (${frame.byteLength} bytes)`);
  }
  const view = new DataView(frame);
  const width = view.getUint32(0, true);
  const height = view.getUint32(4, true);
  const payloadBytes = frame.byteLength - LAYER_WIRE_HEADER_BYTES;
  const cells = width * height;
  if (payloadBytes !== cells && payloadBytes !== cells * 4) {
    throw new Error(
      `Layer byte length mismatch: ${payloadBytes} bytes for a ${width}×${height} raster`,
    );
  }
  return {
    bytes: new Uint8Array(frame, LAYER_WIRE_HEADER_BYTES, payloadBytes),
    width,
    height,
  };
}

/** Decodes the frame of `RegionMap::rivers_wire_bytes()` in Rust zero-copy. */
export function decodeRegionRiversWire(frame: ArrayBuffer): RegionRivers {
  const headerBytes = 8;
  if (frame.byteLength < headerBytes) {
    throw new Error(`River payload too small (${frame.byteLength} bytes)`);
  }
  const view = new DataView(frame);
  const [lines, points] = [view.getUint32(0, true), view.getUint32(4, true)];
  const pointsAt = headerBytes + 4 * lines;
  if (frame.byteLength !== pointsAt + 12 * points) {
    throw new Error(`River payload length mismatch: ${frame.byteLength} bytes for ${lines} rivers`);
  }
  return {
    counts: new Uint32Array(frame, headerBytes, lines),
    points: new Float32Array(frame, pointsAt, 3 * points),
  };
}

/** Decodes the frame of `WorldState::realms_wire_bytes()` in Rust, sharing the bytes of all lines. */
export function decodePoliticalMapWire(frame: ArrayBuffer): PoliticalMap {
  const headerBytes = 8;
  if (frame.byteLength < headerBytes) {
    throw new Error(`Political map payload too small (${frame.byteLength} bytes)`);
  }
  const view = new DataView(frame);
  const [lineBytes, infoBytes] = [view.getUint32(0, true), view.getUint32(4, true)];
  const infoAt = headerBytes + lineBytes;
  if (frame.byteLength !== infoAt + infoBytes) {
    throw new Error(
      `Political map length mismatch: ${frame.byteLength} bytes for ${lineBytes} + ${infoBytes}`,
    );
  }
  const info = JSON.parse(
    new TextDecoder().decode(new Uint8Array(frame, infoAt, infoBytes)),
  ) as Omit<PoliticalMap, "borders" | "routes"> & {
    borders: Omit<Border, "line">[];
    routes: Omit<Route, "line">[];
  };
  let at = headerBytes;
  const nextLine = (): LatLonLine => {
    if (at >= infoAt) {
      throw new Error("Political map has too few lines");
    }
    const points = view.getUint32(at, true);
    const line = new Float32Array(frame, at + 4, 2 * points);
    at += 4 + line.byteLength;
    return line;
  };
  // The lines of all borders come before those of the routes.
  const borders = info.borders.map((border) => ({ ...border, line: nextLine() }));
  const routes = info.routes.map((route) => ({ ...route, line: nextLine() }));
  return { ...info, borders, routes };
}

/** Decodes the frame of `generate_layout_preview_wire()` in Rust zero-copy. */
export function decodeLayoutPreviewWire(frame: ArrayBuffer): LayoutPreview {
  if (frame.byteLength < LAYER_WIRE_HEADER_BYTES) {
    throw new Error(`Layout preview payload too small (${frame.byteLength} bytes)`);
  }
  const view = new DataView(frame);
  const width = view.getUint32(0, true);
  const height = view.getUint32(4, true);
  const cells = width * height;
  if (frame.byteLength !== LAYER_WIRE_HEADER_BYTES + 7 * cells) {
    throw new Error(
      `Layout preview length mismatch: ${frame.byteLength} bytes for a ${width}×${height} grid`,
    );
  }
  const classes = (index: number) =>
    new Uint8Array(frame, LAYER_WIRE_HEADER_BYTES + (4 + index) * cells, cells);
  return {
    width,
    height,
    elevation: new Float32Array(frame, LAYER_WIRE_HEADER_BYTES, cells),
    province: classes(0),
    plate: classes(1),
    boundary: classes(2),
  };
}

const PLATE_PREVIEW_HEADER_BYTES = 16;

type PlatePreviewInfo = Omit<
  PlatePreview,
  "width" | "height" | "elevation" | "plate" | "segments" | "segmentClasses"
>;

/** Decodes the frame of `preview_plates_wire()` in Rust; rasters and boundaries are not copied. */
export function decodePlatePreviewWire(frame: ArrayBuffer): PlatePreview {
  if (frame.byteLength < PLATE_PREVIEW_HEADER_BYTES) {
    throw new Error(`Plate preview payload too small (${frame.byteLength} bytes)`);
  }
  const view = new DataView(frame);
  const word = (index: number) => view.getUint32(4 * index, true);
  const [width, height, count, infoBytes] = [word(0), word(1), word(2), word(3)];
  const cells = width * height;
  const segmentsAt = PLATE_PREVIEW_HEADER_BYTES + 4 * cells;
  const plateAt = segmentsAt + 4 * PLATE_SEGMENT_FLOATS * count;
  const classesAt = plateAt + cells;
  const infoAt = classesAt + PLATE_SEGMENT_CLASSES * count;
  if (frame.byteLength !== infoAt + infoBytes) {
    throw new Error(
      `Plate preview length mismatch: ${frame.byteLength} bytes for a ${width}×${height} grid`,
    );
  }
  const info = new TextDecoder().decode(new Uint8Array(frame, infoAt, infoBytes));
  return {
    ...(JSON.parse(info) as PlatePreviewInfo),
    width,
    height,
    elevation: new Uint8Array(frame, PLATE_PREVIEW_HEADER_BYTES, 4 * cells),
    segments: new Float32Array(frame, segmentsAt, PLATE_SEGMENT_FLOATS * count),
    plate: new Uint8Array(frame, plateAt, cells),
    segmentClasses: new Uint8Array(frame, classesAt, PLATE_SEGMENT_CLASSES * count),
  };
}

/**
 * Decodes the 28-byte little-endian binary header + zero-copy `Float32Array` elevation patch
 * emitted by `encode_dirty_patch_wire_bytes()` in Rust.
 */
export function decodeDirtyPatchWire(buffer: ArrayBuffer): DirtyPatch {
  if (buffer.byteLength < DIRTY_PATCH_HEADER_BYTES) {
    throw new Error(`DirtyPatch binary payload too small (${buffer.byteLength} bytes)`);
  }
  const view = new DataView(buffer);
  const x = view.getUint32(0, true);
  const y = view.getUint32(4, true);
  const width = view.getUint32(8, true);
  const height = view.getUint32(12, true);
  const revLo = view.getUint32(16, true);
  const revHi = view.getUint32(20, true);
  const terrain_revision = revHi * 4_294_967_296 + revLo;
  const flags = view.getUint32(24, true);
  const canUndo = (flags & 1) !== 0;
  const canRedo = (flags & 2) !== 0;

  const expectedFloats = width * height;
  const expectedBytes = DIRTY_PATCH_HEADER_BYTES + expectedFloats * 4;
  if (buffer.byteLength !== expectedBytes) {
    throw new Error(
      `DirtyPatch byte length mismatch: expected ${expectedBytes}, got ${buffer.byteLength}`,
    );
  }
  const elevation = new Float32Array(buffer, DIRTY_PATCH_HEADER_BYTES, expectedFloats);
  return {
    rect: { x, y, width, height, terrain_revision },
    elevation,
    canUndo,
    canRedo,
  };
}
