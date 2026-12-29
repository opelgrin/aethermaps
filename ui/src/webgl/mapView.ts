import { destination, type GlobePath, type LatLon } from "../lib/globe";
import {
  latLonToScreen2D,
  latLonToScreen3D,
  screenToLatLon2D,
  screenToLatLon3D,
  worldHalfSpan2D,
  wrapLonDeg,
} from "./camera";
import type { Camera2D, Camera3D, ViewMode } from "./types";

/** What the map shows and how large it is, to place drawings above it. */
export interface MapView {
  viewMode: ViewMode;
  widthPx: number;
  heightPx: number;
  cam2d: Camera2D;
  cam3d: Camera3D;
}

export interface ScreenPoint {
  x: number;
  y: number;
}

/** Position on the screen; `null` where the globe hides the point or it is out of view. */
export function toScreen(view: MapView, point: LatLon): ScreenPoint | null {
  const aspect = view.widthPx / view.heightPx;
  const { nx, ny, visible } =
    view.viewMode === "2d"
      ? latLonToScreen2D(point.lat, point.lon, aspect, view.cam2d)
      : latLonToScreen3D(point.lat, point.lon, aspect, view.cam3d);
  return visible ? { x: nx * view.widthPx, y: ny * view.heightPx } : null;
}

/** Point on the globe at a position on the screen; `null` beside the map or the globe. */
export function fromScreen(view: MapView, { x, y }: ScreenPoint): LatLon | null {
  const [nx, ny, aspect] = [x / view.widthPx, y / view.heightPx, view.widthPx / view.heightPx];
  if (view.viewMode === "2d") {
    const { lat, lon, inside } = screenToLatLon2D(nx, ny, aspect, view.cam2d);
    return inside ? { lat, lon } : null;
  }
  const { lat, lon, hit } = screenToLatLon3D(nx, ny, aspect, view.cam3d);
  return hit ? { lat, lon } : null;
}

function pxPerLonDeg2D(view: MapView): number {
  const { halfLonDeg } = worldHalfSpan2D(view.widthPx / view.heightPx, view.cam2d.zoom);
  return view.widthPx / (2 * halfLonDeg);
}

/** Screen positions of a path; `null` where the globe hides a point. */
export function pathOnScreen(view: MapView, { points, middle }: GlobePath): (ScreenPoint | null)[] {
  if (view.viewMode === "3d") return points.map((point) => toScreen(view, point));
  const aspect = view.widthPx / view.heightPx;
  const pxPerLonDeg = pxPerLonDeg2D(view);
  const flat = points.map(({ lat, lon }) => {
    const { nx, ny } = latLonToScreen2D(lat, lon, aspect, view.cam2d);
    return { x: nx * view.widthPx, y: ny * view.heightPx };
  });
  // Follow the path across the edge of the map instead of jumping to its other side.
  const follow = (at: number, previous: number) => {
    const [point, before] = [points[at], points[previous]];
    const [here, there] = [flat[at], flat[previous]];
    if (!point || !before || !here || !there) return;
    here.x = there.x + wrapLonDeg(point.lon - before.lon) * pxPerLonDeg;
  };
  for (let i = middle + 1; i < points.length; i++) follow(i, i - 1);
  for (let i = middle - 1; i >= 0; i--) follow(i, i + 1);
  return flat;
}

/** SVG path data of the visible stretches of a path. */
function visiblePath(path: readonly (ScreenPoint | null)[]): string {
  return path
    .map((p, i) => (p ? `${path[i - 1] ? "L" : "M"}${p.x.toFixed(1)} ${p.y.toFixed(1)}` : ""))
    .join("");
}

/** SVG path data of a path on the ground, as the map or the globe shows it. */
export function surfacePath(view: MapView, path: GlobePath): string {
  const onScreen = pathOnScreen(view, path);
  if (view.viewMode === "3d") return visiblePath(onScreen);
  // The map repeats sideways, and so does everything on it.
  const worldPx = 360 * pxPerLonDeg2D(view);
  return [-worldPx, 0, worldPx]
    .map((shift) => visiblePath(onScreen.map((p) => p && { x: p.x + shift, y: p.y })))
    .join("");
}

const RING_POINTS = 96;

/**
 * SVG path data of all points at one distance from `center`: a circle on the ground, drawn as the
 * map or the globe shows it. On the map, a ring around a pole becomes a line across.
 */
export function surfaceRing(view: MapView, center: LatLon, radiusDeg: number): string {
  // The ring starts on the side of the nearer pole, the only place where the map can cut it open.
  const start = center.lat >= 0 ? 0 : 180;
  const points = Array.from({ length: RING_POINTS + 1 }, (_, i) =>
    destination(center, start + (360 * i) / RING_POINTS, radiusDeg),
  );
  return surfacePath(view, { points, middle: RING_POINTS / 2 });
}
