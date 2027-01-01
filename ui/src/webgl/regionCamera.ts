import type { RegionFrame, RegionMeta } from "../bridge";
import { frameCenter, frameOutline, RegionProjection, type MapPoint } from "../lib/regions";
import type { LatLon } from "../lib/globe";
import { worldHalfSpan2D, wrapLonDeg } from "./camera";
import type { ScreenPoint } from "./mapView";

/** Share of the world map that a frame takes up when it is brought into view. */
const FRAME_SHARE = 0.5;

/** Zoom at which the world map shows a frame in full, with room around it. */
export function frameCameraZoom(frame: RegionFrame, aspect: number): number {
  const { points } = frameOutline(frame);
  const reach = (offsets: number[]) => Math.max(1e-3, ...offsets.map(Math.abs));
  const lonDeg = reach(points.map((p) => wrapLonDeg(p.lon - frame.center_lon_deg)));
  const latDeg = reach(points.map((p) => p.lat - frame.center_lat_deg));
  const whole = worldHalfSpan2D(aspect, 1);
  return FRAME_SHARE * Math.min(whole.halfLonDeg / lonDeg, whole.halfLatDeg / latDeg);
}

/** View of a regional map: its middle, and how much larger than the whole map in view it is. */
export interface RegionCamera extends MapPoint {
  zoom: number;
}

export const DEFAULT_REGION_CAMERA: RegionCamera = { eastKm: 0, northKm: 0, zoom: 1 };

/** Share of the window that the map fills at zoom 1. */
const FIT_SHARE = 0.94;
const MIN_ZOOM = 0.6;
/** Largest size of a map cell on the screen. */
const MAX_CELL_PX = 14;

export interface ViewSize {
  widthPx: number;
  heightPx: number;
}

/** What a regional map shows and how large it is, to place drawings above it. */
export interface RegionMapView extends ViewSize {
  region: RegionMeta;
  camera: RegionCamera;
}

/** Size of the map, in whole cells. */
export function regionSizeKm({ width, height, cell_m }: RegionMeta): { widthKm: number; heightKm: number } {
  return { widthKm: (width * cell_m) / 1000, heightKm: (height * cell_m) / 1000 };
}

/** Ground covered by a pixel while the whole map is in view (`km`). */
function wholeKmPerPx(region: RegionMeta, { widthPx, heightPx }: ViewSize): number {
  const { widthKm, heightKm } = regionSizeKm(region);
  return Math.max(widthKm / Math.max(1, widthPx), heightKm / Math.max(1, heightPx)) / FIT_SHARE;
}

/** Ground covered by a pixel (`km`). */
export function kmPerPx({ region, camera, ...size }: RegionMapView): number {
  return wholeKmPerPx(region, size) / camera.zoom;
}

/** Keeps the zoom within its limits and the middle of the view on the map. */
export function clampRegionCamera(
  region: RegionMeta,
  size: ViewSize,
  { eastKm, northKm, zoom }: RegionCamera,
): RegionCamera {
  const closest = (wholeKmPerPx(region, size) * MAX_CELL_PX) / (region.cell_m / 1000);
  const { widthKm, heightKm } = regionSizeKm(region);
  const within = (km: number, sideKm: number) => Math.max(-sideKm / 2, Math.min(sideKm / 2, km));
  return {
    eastKm: within(eastKm, widthKm),
    northKm: within(northKm, heightKm),
    zoom: Math.max(MIN_ZOOM, Math.min(Math.max(1, closest), zoom)),
  };
}

/** Position on the map below a point on the screen, which may lie beside the map. */
export function mapPointAt(view: RegionMapView, { x, y }: ScreenPoint): MapPoint {
  const scale = kmPerPx(view);
  return {
    eastKm: view.camera.eastKm + (x - view.widthPx / 2) * scale,
    northKm: view.camera.northKm - (y - view.heightPx / 2) * scale,
  };
}

/** The camera after zooming by `factor` while the ground under `pointer` stays in place. */
export function zoomRegionAt(view: RegionMapView, pointer: ScreenPoint, factor: number): RegionCamera {
  const { region, camera } = view;
  const held = mapPointAt(view, pointer);
  const { zoom } = clampRegionCamera(region, view, { ...camera, zoom: camera.zoom * factor });
  const now = mapPointAt({ ...view, camera: { ...camera, zoom } }, pointer);
  return clampRegionCamera(region, view, {
    eastKm: camera.eastKm + held.eastKm - now.eastKm,
    northKm: camera.northKm + held.northKm - now.northKm,
    zoom,
  });
}

export interface RegionCell extends LatLon {
  x: number;
  y: number;
}

/** The map cell at a position on the map; `null` beside it. */
export function regionCellAt(region: RegionMeta, at: MapPoint): RegionCell | null {
  const cellKm = region.cell_m / 1000;
  const x = Math.floor(at.eastKm / cellKm + region.width / 2);
  const y = Math.floor(region.height / 2 - at.northKm / cellKm);
  if (x < 0 || y < 0 || x >= region.width || y >= region.height) return null;
  return { x, y, ...new RegionProjection(frameCenter(region)).toGlobe(at) };
}

/** Where the map shows a position on it. */
export function mapPointOnScreen(view: RegionMapView, { eastKm, northKm }: MapPoint): ScreenPoint {
  const scale = kmPerPx(view);
  return {
    x: view.widthPx / 2 + (eastKm - view.camera.eastKm) / scale,
    y: view.heightPx / 2 - (northKm - view.camera.northKm) / scale,
  };
}

/** Returns where the map shows places on the globe. */
export function regionProjector(view: RegionMapView): (point: LatLon) => ScreenPoint {
  const projection = new RegionProjection(frameCenter(view.region));
  return (point) => mapPointOnScreen(view, projection.toMap(point));
}

/** Where the map shows a place on the globe. */
export function regionPointOnScreen(view: RegionMapView, point: LatLon): ScreenPoint {
  return regionProjector(view)(point);
}

/** Direction to the north pole in the middle of the view, clockwise from the top (`deg`). */
export function northDeg({ region, camera }: RegionMapView): number {
  const projection = new RegionProjection(frameCenter(region));
  const here = projection.toGlobe(camera);
  // A short step north, or the way back from a step south beside the pole.
  const step = here.lat > 89.9 ? -0.01 : 0.01;
  const there = projection.toMap({ lat: here.lat + step, lon: here.lon });
  const [east, north] = [there.eastKm - camera.eastKm, there.northKm - camera.northKm];
  return (Math.atan2(step * east, step * north) * 180) / Math.PI;
}
