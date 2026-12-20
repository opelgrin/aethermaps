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
  | "pressure";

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
};

export const DISPLAY_LAYERS: readonly LayerSpec[] = [
  LAYER_SPECS.elevation,
  LAYER_SPECS.biome,
  LAYER_SPECS.koppen,
  LAYER_SPECS.temperature,
  LAYER_SPECS.precipitation,
  LAYER_SPECS.soil_moisture,
  LAYER_SPECS.runoff,
  LAYER_SPECS.discharge,
  LAYER_SPECS.sst,
] as const;

export interface PlanetParams {
  global_temp_offset_c: number;
  axial_tilt_deg: number;
  sea_level_offset_m: number;
  moisture_factor: number;
}

export const DEFAULT_PLANET_PARAMS: PlanetParams = {
  global_temp_offset_c: 0.0,
  axial_tilt_deg: 23.44,
  sea_level_offset_m: 0.0,
  moisture_factor: 1.0,
};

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
  min_elevation_m: number;
  max_elevation_m: number;
  land_fraction: number;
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
  | "mountain_ridge";

export type BrushLock = "none" | "land_only" | "ocean_only";

export interface BrushStroke {
  kind: BrushKind;
  lat_deg: number;
  lon_deg: number;
  radius_km: number;
  strength: number;
  target_elevation_m?: number;
  lock?: BrushLock;
}

export interface DirtyRect {
  x: number;
  y: number;
  width: number;
  height: number;
  terrain_revision: number;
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
  discharge_m3ps: number | null;
  annual_precip_mm: number | null;
  annual_runoff_mm: number | null;
  mean_soil_moisture: number | null;
  mean_temp_c: number | null;
  monthly_temp_c: number[] | null;
  monthly_precip_mm: number[] | null;
}

export type ExportFormat = "png_render" | "heightmap16_bit" | "game_data_bundle";

export interface ExportRequest {
  format: ExportFormat;
  destination_path: string;
  layer?: LayerId;
  month?: number;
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

export interface EngineBridge {
  getWorldMeta(): Promise<WorldMeta>;
  fetchLayerBinary(layer: LayerId, month?: number): Promise<ArrayBuffer>;
  fetchRiverNetwork(minDischargeM3ps?: number): Promise<RiverNetwork>;
  applyBrush(stroke: BrushStroke): Promise<DirtyRect>;
  runSimulation(params: PlanetParams, onProgress: ProgressCb): Promise<SimSummary>;
  inspectPoint(lat: number, lon: number): Promise<CellClimateReport>;
  exportFile(req: ExportRequest): Promise<void>;
}
