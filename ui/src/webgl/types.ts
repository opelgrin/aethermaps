export type ViewMode = "2d" | "3d";

export type ClassificationMode = "scientific" | "cartographic";

export interface Camera2D {
  /** Viewport center longitude in degrees (`[-180, 180)`). */
  centerLon: number;
  /** Viewport center latitude in degrees (`[-85, 85]`). */
  centerLat: number;
  /** Zoom multiplier (`1.0` = full global equirectangular extent, up to `16.0`). */
  zoom: number;
}

export interface Camera3D {
  /** Longitude facing the orbit camera in radians (`0` = Prime Meridian). */
  yaw: number;
  /** Latitude of the orbit camera in radians (`[-1.45, 1.45]`). */
  pitch: number;
  /** Orbit distance in sphere radii (`1.0` = surface, default `2.55`). */
  distance: number;
}

/** Sim-grid `u`/`v` vector components (`f32` LE) rendered as streamlines. */
export interface VectorFieldData {
  u: Uint8Array;
  v: Uint8Array;
  width: number;
  height: number;
}

export interface OverlayOptions {
  hillshade: boolean;
  coastlines: boolean;
  isolines: boolean;
  lakes: boolean;
  rivers: boolean;
  winds: boolean;
  oceanCurrents: boolean;
  graticule: boolean;
  plateBoundaries: boolean;
  /** Lines and names of the political map. */
  borders: boolean;
  routes: boolean;
  cities: boolean;
  labels: boolean;
}

export const DEFAULT_CAMERA_2D: Camera2D = {
  centerLon: 0,
  centerLat: 0,
  zoom: 1.0,
};

export const DEFAULT_CAMERA_3D: Camera3D = {
  yaw: 0.0,
  pitch: 0.24,
  distance: 3.1,
};

export const DEFAULT_OVERLAY_OPTIONS: OverlayOptions = {
  hillshade: true,
  coastlines: true,
  isolines: false,
  lakes: true,
  rivers: true,
  winds: false,
  oceanCurrents: false,
  graticule: true,
  plateBoundaries: false,
  borders: true,
  routes: true,
  cities: true,
  labels: true,
};
