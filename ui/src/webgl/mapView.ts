import type { GlobePath, LatLon } from "../lib/globe";
import { latLonToScreen2D, latLonToScreen3D, worldHalfSpan2D, wrapLonDeg } from "./camera";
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

/** Screen positions of a path; `null` where the globe hides a point. */
export function pathOnScreen(view: MapView, { points, middle }: GlobePath): (ScreenPoint | null)[] {
  if (view.viewMode === "3d") return points.map((point) => toScreen(view, point));
  const aspect = view.widthPx / view.heightPx;
  const pxPerLonDeg = view.widthPx / (2 * worldHalfSpan2D(aspect, view.cam2d.zoom).halfLonDeg);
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
export function visiblePath(path: readonly (ScreenPoint | null)[]): string {
  return path
    .map((p, i) => (p ? `${path[i - 1] ? "L" : "M"}${p.x.toFixed(1)} ${p.y.toFixed(1)}` : ""))
    .join("");
}
