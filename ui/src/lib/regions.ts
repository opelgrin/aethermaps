import { REGION_BOUNDS, type RegionDetail, type RegionFrame } from "../bridge";
import {
  DEFAULT_REGION,
  MAX_REGION_CELLS,
  MIN_REGION_CELL_M,
  REGION_BORDER_WORLD_CELLS,
  REGION_DETAIL_TIERS,
  REGION_WIDEST_BORDER,
} from "./engine.generated";
import { courseTo, destination, type GlobePath, type LatLon } from "./globe";

const DEG_TO_RAD = Math.PI / 180;
const EARTH_RADIUS_KM = 6371;

/** Position on a regional map, from its middle. */
export interface MapPoint {
  eastKm: number;
  northKm: number;
}

type Vec3 = readonly [number, number, number];

function dot(a: Vec3, b: Vec3): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

/**
 * The flat map around a point (Lambert azimuthal equal-area), as `regional::Projection` in the
 * engine defines it.
 */
export class RegionProjection {
  private readonly center: Vec3;
  private readonly east: Vec3;
  private readonly north: Vec3;

  constructor(center: LatLon) {
    const [lat, lon] = [center.lat * DEG_TO_RAD, center.lon * DEG_TO_RAD];
    const [sinLat, cosLat, sinLon, cosLon] = [
      Math.sin(lat),
      Math.cos(lat),
      Math.sin(lon),
      Math.cos(lon),
    ];
    this.center = [cosLat * cosLon, cosLat * sinLon, sinLat];
    this.east = [-sinLon, cosLon, 0];
    this.north = [-sinLat * cosLon, -sinLat * sinLon, cosLat];
  }

  toMap({ lat, lon }: LatLon): MapPoint {
    const cosLat = Math.cos(lat * DEG_TO_RAD);
    const p: Vec3 = [
      cosLat * Math.cos(lon * DEG_TO_RAD),
      cosLat * Math.sin(lon * DEG_TO_RAD),
      Math.sin(lat * DEG_TO_RAD),
    ];
    const scale = EARTH_RADIUS_KM * Math.sqrt(2 / Math.max(1 + dot(p, this.center), 1e-9));
    return { eastKm: scale * dot(p, this.east), northKm: scale * dot(p, this.north) };
  }

  toGlobe({ eastKm, northKm }: MapPoint): LatLon {
    const [x, y] = [eastKm / EARTH_RADIUS_KM, northKm / EARTH_RADIUS_KM];
    const r2 = Math.min(x * x + y * y, 4);
    const [up, out] = [1 - r2 / 2, Math.sqrt(1 - r2 / 4)];
    const at = (k: 0 | 1 | 2) => up * this.center[k] + out * (x * this.east[k] + y * this.north[k]);
    return {
      lat: Math.asin(Math.max(-1, Math.min(1, at(2)))) / DEG_TO_RAD,
      lon: Math.atan2(at(1), at(0)) / DEG_TO_RAD,
    };
  }
}

export function frameCenter(frame: RegionFrame): LatLon {
  return { lat: frame.center_lat_deg, lon: frame.center_lon_deg };
}

function clampSide(km: number, side: "width_km" | "height_km"): number {
  const { min, max } = REGION_BOUNDS[side];
  return Math.max(min, Math.min(max, km));
}

/** A frame with sides within the limits of the engine, in whole kilometres. */
function frameAround(center: LatLon, widthKm: number, heightKm: number): RegionFrame {
  return {
    center_lat_deg: center.lat,
    center_lon_deg: center.lon,
    width_km: Math.round(clampSide(widthKm, "width_km")),
    height_km: Math.round(clampSide(heightKm, "height_km")),
  };
}

export function defaultFrame(center: LatLon): RegionFrame {
  return frameAround(center, DEFAULT_REGION.width_km, DEFAULT_REGION.height_km);
}

/**
 * Middle of the map on which `point` lies at `at`. Close to a pole there can be two, of which the
 * one nearer to `guess` counts, or none, and then the closest there is.
 */
function centerWith(point: LatLon, at: MapPoint, guess: LatLon): LatLon {
  const [x, y] = [at.eastKm / EARTH_RADIUS_KM, at.northKm / EARTH_RADIUS_KM];
  const r2 = Math.min(x * x + y * y, 4);
  const [up, out] = [1 - r2 / 2, Math.sqrt(1 - r2 / 4)];
  // The height of the point above the equator gives the latitude:
  // sin(point) = up · sin(lat) + out · y · cos(lat).
  const sine = Math.sin(point.lat * DEG_TO_RAD) / Math.hypot(up, out * y);
  const angle = Math.asin(Math.max(-1, Math.min(1, sine)));
  const tilt = Math.atan2(out * y, up);
  const centers = [angle - tilt, Math.PI - angle - tilt]
    .map((lat) => Math.atan2(Math.sin(lat), Math.cos(lat)))
    .filter((lat) => Math.abs(lat) <= Math.PI / 2)
    .map((lat) => {
      const outward = up * Math.cos(lat) - out * y * Math.sin(lat);
      const lon = point.lon - Math.atan2(out * x, outward) / DEG_TO_RAD;
      return { lat: lat / DEG_TO_RAD, lon: ((((lon + 180) % 360) + 360) % 360) - 180 };
    });
  const distance = (center: LatLon) => courseTo(guess, center).distanceDeg;
  return centers.reduce((best, next) => (distance(next) < distance(best) ? next : best), centers[0] ?? guess);
}

/** Frame with one corner at `corner` and the opposite one at `to`, as far as the limits allow. */
export function frameBetween(corner: LatLon, to: LatLon): RegionFrame {
  const { distanceDeg, bearingDeg } = courseTo(corner, to);
  const middle = destination(corner, bearingDeg, distanceDeg / 2);
  const away = new RegionProjection(middle).toMap(to);
  const sized = frameAround(middle, 2 * Math.abs(away.eastKm), 2 * Math.abs(away.northKm));
  const at = {
    eastKm: (away.eastKm < 0 ? 0.5 : -0.5) * sized.width_km,
    northKm: (away.northKm < 0 ? 0.5 : -0.5) * sized.height_km,
  };
  const center = centerWith(corner, at, middle);
  return { ...sized, center_lat_deg: center.lat, center_lon_deg: center.lon };
}

/** What a frame is held by: its middle, or a corner or side as steps east and north from there. */
export interface FrameGrip {
  east: -1 | 0 | 1;
  north: -1 | 0 | 1;
}

/** Corners and sides, in the order in which they are drawn. */
export const FRAME_GRIPS: readonly FrameGrip[] = [
  { east: 0, north: 1 },
  { east: 1, north: 0 },
  { east: 0, north: -1 },
  { east: -1, north: 0 },
  { east: -1, north: 1 },
  { east: 1, north: 1 },
  { east: 1, north: -1 },
  { east: -1, north: -1 },
];

export function gripPoint(frame: RegionFrame, { east, north }: FrameGrip): LatLon {
  return new RegionProjection(frameCenter(frame)).toGlobe({
    eastKm: 0.5 * east * frame.width_km,
    northKm: 0.5 * north * frame.height_km,
  });
}

/** The frame after dragging one of its grips to a place, while the opposite one stays put. */
export function resizeFrame(frame: RegionFrame, grip: FrameGrip, to: LatLon): RegionFrame {
  if (grip.east !== 0 && grip.north !== 0) {
    return frameBetween(gripPoint(frame, opposite(grip)), to);
  }
  const projection = new RegionProjection(frameCenter(frame));
  const { eastKm, northKm } = projection.toMap(to);
  const reachKm = grip.east * eastKm + grip.north * northKm;
  const [width, height] = grip.east
    ? [reachKm + 0.5 * frame.width_km, frame.height_km]
    : [frame.width_km, reachKm + 0.5 * frame.height_km];
  const sized = frameAround(frameCenter(frame), width, height);
  // Beside a pole the frame turns as its middle moves. Moving it straight towards the grip shares
  // that turn between both sides.
  const center = projection.toGlobe({
    eastKm: 0.5 * grip.east * (sized.width_km - frame.width_km),
    northKm: 0.5 * grip.north * (sized.height_km - frame.height_km),
  });
  return { ...sized, center_lat_deg: center.lat, center_lon_deg: center.lon };
}

function opposite({ east, north }: FrameGrip): FrameGrip {
  return { east: -east as FrameGrip["east"], north: -north as FrameGrip["north"] };
}

/** The frame after dragging the point `held` within it to another place. */
export function moveFrame(frame: RegionFrame, held: LatLon, to: LatLon): RegionFrame {
  const at = new RegionProjection(frameCenter(frame)).toMap(held);
  const center = centerWith(to, at, to);
  return { ...frame, center_lat_deg: center.lat, center_lon_deg: center.lon };
}

export function isInFrame(frame: RegionFrame, point: LatLon): boolean {
  const { eastKm, northKm } = new RegionProjection(frameCenter(frame)).toMap(point);
  return 2 * Math.abs(eastKm) <= frame.width_km && 2 * Math.abs(northKm) <= frame.height_km;
}

/** Points from a corner of the outline to the middle of a side. */
const HALF_SIDE_STEPS = 12;

/** The edge of a frame on the globe, first and last point the same. */
export function frameOutline(frame: RegionFrame): GlobePath {
  const projection = new RegionProjection(frameCenter(frame));
  // The outline starts on the side of the nearer pole, the only place where the world map can cut
  // it open.
  const side = frame.center_lat_deg >= 0 ? 1 : -1;
  const corners: readonly (readonly [number, number])[] = [
    [0, side],
    [1, side],
    [1, 0],
    [1, -side],
    [0, -side],
    [-1, -side],
    [-1, 0],
    [-1, side],
    [0, side],
  ];
  const points = corners.flatMap(([east, north], i) => {
    const next = corners[i + 1];
    const count = next ? HALF_SIDE_STEPS : 1;
    return Array.from({ length: count }, (_, k) => {
      const t = k / count;
      const [toEast, toNorth] = next ?? [east, north];
      return projection.toGlobe({
        eastKm: 0.5 * frame.width_km * (east + t * (toEast - east)),
        northKm: 0.5 * frame.height_km * (north + t * (toNorth - north)),
      });
    });
  });
  return { points, middle: (points.length - 1) / 2 };
}

/** Whether a pole lies within the frame. */
export function surroundsPole(frame: RegionFrame): boolean {
  const lat = frame.center_lat_deg >= 0 ? 90 : -90;
  return isInFrame(frame, { lat, lon: 0 });
}

/** Meridional spacing (`m`) of a world grid of height `editHeight`. */
export function worldCellM(editHeight: number): number {
  return (EARTH_RADIUS_KM * 1000 * Math.PI) / Math.max(1, editHeight);
}

function cellMForBudget(widthM: number, heightM: number, cellWorldM: number, budget: number): number {
  const borderM = REGION_BORDER_WORLD_CELLS * cellWorldM;
  const fromWorldBorder = Math.sqrt(((widthM + 2 * borderM) * (heightM + 2 * borderM)) / budget);
  if (borderM <= REGION_WIDEST_BORDER * fromWorldBorder) return fromWorldBorder;
  const k = 2 * REGION_WIDEST_BORDER;
  if (budget <= k * k) return borderM / REGION_WIDEST_BORDER;
  const area = widthM * heightM;
  const disc = (k * (widthM - heightM)) ** 2 + 4 * area * budget;
  const invCellM = (-k * (widthM + heightM) + Math.sqrt(disc)) / (2 * area);
  return 1 / invCellM;
}

function snapCellM(rawM: number): number {
  const step = rawM < 200 ? 10 : rawM < 500 ? 25 : rawM < 1000 ? 50 : 100;
  return Math.ceil(rawM / step) * step;
}

/** Cell size (`m`) the engine gives a region for `detail` and `editHeight`. */
export function regionCellM(
  frame: Pick<RegionFrame, "width_km" | "height_km">,
  detail: RegionDetail,
  editHeight: number,
): number {
  const widthM = 1000 * frame.width_km;
  const heightM = 1000 * frame.height_km;
  const budget =
    REGION_DETAIL_TIERS.find((tier) => tier.id === detail)?.maxWorkingCells ??
    REGION_DETAIL_TIERS[1]?.maxWorkingCells ??
    4_000_000;
  const minForSide = Math.max(widthM, heightM) / MAX_REGION_CELLS;
  const minForBudget = cellMForBudget(widthM, heightM, worldCellM(editHeight), budget);
  return snapCellM(Math.max(MIN_REGION_CELL_M, minForSide, minForBudget));
}

/** Visible column and row counts of a region at `cellM`, matching `RegionFrame::cells_for`. */
export function regionCells(
  frame: Pick<RegionFrame, "width_km" | "height_km">,
  cellM: number,
): [number, number] {
  const count = (km: number) => 2 * Math.max(1, Math.round((0.5 * km * 1000) / cellM));
  return [count(frame.width_km), count(frame.height_km)];
}
