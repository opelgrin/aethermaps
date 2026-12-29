import { courseTo, destination, type GlobePath, type LatLon } from "../lib/globe";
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

/** Points at one distance from `center`, first and last the same. */
function ringAround(center: LatLon, radiusDeg: number, count: number): GlobePath {
  // The ring starts on the side of the nearer pole, the only place where the map can cut it open.
  const start = center.lat >= 0 ? 0 : 180;
  const points = Array.from({ length: count + 1 }, (_, i) =>
    destination(center, start + (360 * i) / count, radiusDeg),
  );
  return { points, middle: count / 2 };
}

/**
 * SVG path data of all points at one distance from `center`: a circle on the ground, drawn as the
 * map or the globe shows it. On the map, a ring around a pole becomes a line across.
 */
export function surfaceRing(view: MapView, center: LatLon, radiusDeg: number): string {
  return surfacePath(view, ringAround(center, radiusDeg, RING_POINTS));
}

/** Points along the edge of a disc: fewer than a ring has, because many make up one stroke. */
const DISC_POINTS = 32;
/** Distance between the discs that make up a band, relative to its half-width. */
const DISC_SPACING = 0.35;
/** How far inside the visible edge of the globe the hidden part of a disc is drawn (`deg`). */
const LIMB_INSET_DEG = 0.5;

/** Moves points behind the globe to its edge, so that what they enclose ends there. */
function onVisibleSide(view: MapView, points: readonly LatLon[]): LatLon[] {
  const aspect = view.widthPx / view.heightPx;
  const facing = screenToLatLon3D(0.5, 0.5, aspect, view.cam3d);
  const reachDeg = Math.acos(1 / view.cam3d.distance) * (180 / Math.PI);
  // Drawings float slightly above the ground, so they vanish a little before the ground does.
  const visibleDeg = Math.acos(1.025 / view.cam3d.distance) * (180 / Math.PI);
  const limbDeg = Math.min(reachDeg, visibleDeg) - LIMB_INSET_DEG;
  return points.map((point) => {
    const course = courseTo(facing, point);
    return course.distanceDeg <= limbDeg ? point : destination(facing, course.bearingDeg, limbDeg);
  });
}

/** SVG path data of the ground within `radiusDeg` of `center`, to be filled. */
function surfaceDisc(view: MapView, center: LatLon, radiusDeg: number): string {
  const ring = ringAround(center, radiusDeg, DISC_POINTS);
  const aspect = view.widthPx / view.heightPx;
  if (view.viewMode === "3d") {
    const outline = onVisibleSide(view, ring.points).map(({ lat, lon }) => {
      const { nx, ny } = latLonToScreen3D(lat, lon, aspect, view.cam3d);
      return { x: nx * view.widthPx, y: ny * view.heightPx };
    });
    return `${visiblePath(outline)}Z`;
  }
  const outline = pathOnScreen(view, ring);
  const [first, last] = [outline[0], outline[outline.length - 1]];
  if (first && last && Math.abs(center.lat) + radiusDeg > 90) {
    // Around a pole, the ground goes on to the edge of the map.
    const poleLat = Math.sign(center.lat) * 90;
    const y = latLonToScreen2D(poleLat, 0, aspect, view.cam2d).ny * view.heightPx;
    outline.push({ x: last.x, y }, { x: first.x, y });
  }
  const worldPx = 360 * pxPerLonDeg2D(view);
  return [-worldPx, 0, worldPx]
    .map((shift) => outline.map((p) => p && { x: p.x + shift, y: p.y }))
    .filter((copy) => copy.some((p) => p && p.x >= 0) && copy.some((p) => p && p.x <= view.widthPx))
    .map((copy) => `${visiblePath(copy)}Z`)
    .join("");
}

/**
 * SVG path data of the ground within `radiusDeg` of a line, as discs that overlap. Each is a path of
 * its own, because one path would leave out what discs that turn opposite ways share.
 */
export function surfaceBand(view: MapView, line: readonly LatLon[], radiusDeg: number): string[] {
  const step = DISC_SPACING * radiusDeg;
  const centers = line.flatMap((point, i) => {
    const previous = line[i - 1];
    if (!previous) return [point];
    const { distanceDeg, bearingDeg } = courseTo(previous, point);
    const count = Math.ceil(distanceDeg / step);
    return Array.from({ length: count }, (_, k) =>
      destination(previous, bearingDeg, (distanceDeg * (k + 1)) / count),
    );
  });
  return centers.map((center) => surfaceDisc(view, center, radiusDeg));
}
