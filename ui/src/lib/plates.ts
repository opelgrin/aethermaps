import type { PlateEdit, PlateInfo, PlatePreview } from "../bridge";
import {
  PLATE_EDIT_BOUNDS,
  PLATE_SEGMENT_CLASSES,
  PLATE_SEGMENT_FLOATS,
  rasterAsFloat32,
} from "../bridge";
import { cellIndexAt, globePositionFromLatLon } from "../webgl/camera";
import { BOUNDARY_SETTINGS } from "./engine.generated";
import { courseTo, destination, KM_PER_DEG, type GlobePath, type LatLon } from "./globe";
import { PLATE_COLORS, type Rgb } from "./palette.generated";

const DEG_TO_RAD = Math.PI / 180;

/** Identifiers of the two plates that meet at a boundary. */
export type PlatePair = readonly [number, number];

/** What a click or drag on the map does while plates are being edited. */
export type PlateTool = "select" | "add" | "continent" | "split" | "join" | "remove_continent";

/** Whether a boundary between plates `lower` and `upper` is the one where `pair` meets. */
export function isBetween([a, b]: PlatePair, lower: number, upper: number): boolean {
  return (lower === a && upper === b) || (lower === b && upper === a);
}

export function plateColor(id: number): Rgb {
  return PLATE_COLORS[id % PLATE_COLORS.length] ?? [0, 0, 0];
}

/** Name of a plate as shown everywhere: its number on the map, counted from 1. */
export function plateName(id: number): string {
  return `Plate ${id + 1}`;
}

export function boundarySetting(id: number): (typeof BOUNDARY_SETTINGS)[number] {
  const setting = BOUNDARY_SETTINGS[id];
  if (!setting) throw new Error(`Unknown plate boundary setting ${id}`);
  return setting;
}

const COMPASS = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"] as const;

export function compassPoint(bearingDeg: number): string {
  return COMPASS[Math.round(bearingDeg / 45) % COMPASS.length] ?? "N";
}

/** One piece of boundary, as the info panel describes it. */
export interface BoundaryPiece {
  setting: number;
  lower: number;
  upper: number;
  /** Speed at which the plates approach; negative where they part. */
  convergenceCmYr: number;
  shearCmYr: number;
}

/**
 * Piece of boundary nearest to `point`, or `null` if none lies within `reachDeg`. With `pair`, only
 * pieces between those two plates count.
 */
export function nearestBoundary(
  preview: PlatePreview,
  point: LatLon,
  reachDeg: number,
  pair: PlatePair | null = null,
): BoundaryPiece | null {
  const { segments, segmentClasses } = preview;
  const [px, py, pz] = globePositionFromLatLon(point.lat, point.lon);
  let best = -1;
  let bestCos = Math.cos(Math.min(reachDeg, 180) * DEG_TO_RAD);
  for (let i = 0; i * PLATE_SEGMENT_FLOATS < segments.length; i++) {
    const lower = segmentClasses[i * PLATE_SEGMENT_CLASSES + 1] ?? 0;
    const upper = segmentClasses[i * PLATE_SEGMENT_CLASSES + 2] ?? 0;
    if (pair && !isBetween(pair, lower, upper)) continue;
    // Pieces are far shorter than a pointer can tell apart, so their middle stands for them.
    const at = i * PLATE_SEGMENT_FLOATS;
    const a = globePositionFromLatLon(segments[at] ?? 0, segments[at + 1] ?? 0);
    const b = globePositionFromLatLon(segments[at + 2] ?? 0, segments[at + 3] ?? 0);
    const cos = (px * (a[0] + b[0]) + py * (a[1] + b[1]) + pz * (a[2] + b[2])) / 2;
    if (cos >= bestCos) {
      bestCos = cos;
      best = i;
    }
  }
  if (best < 0) return null;
  const [setting = 0, lower = 0, upper = 0] = segmentClasses.subarray(best * PLATE_SEGMENT_CLASSES);
  return {
    setting,
    lower,
    upper,
    convergenceCmYr: segments[best * PLATE_SEGMENT_FLOATS + 4] ?? 0,
    shearCmYr: segments[best * PLATE_SEGMENT_FLOATS + 5] ?? 0,
  };
}

/** Plate under a point of the preview, and whether there is land. */
export function plateAt(
  preview: PlatePreview,
  point: LatLon,
): { id: number; isLand: boolean } {
  const { width, height, plate } = preview;
  const cell = cellIndexAt(width, height, point);
  const elevationM = rasterAsFloat32(preview.elevation)[cell] ?? 0;
  return { id: plate[cell] ?? 0, isLand: elevationM >= 0 };
}

/** Whether two plates share a boundary. */
export function areNeighbours({ segmentClasses }: PlatePreview, pair: PlatePair): boolean {
  for (let at = 0; at < segmentClasses.length; at += PLATE_SEGMENT_CLASSES) {
    if (isBetween(pair, segmentClasses[at + 1] ?? 0, segmentClasses[at + 2] ?? 0)) return true;
  }
  return false;
}

/** A stroke of land: about this much of it, about here. The engine shapes the coast. */
export interface LandStroke {
  /** Course of the stroke. The last point follows the pointer; the others stay where they are. */
  points: readonly LatLon[];
  widthKm: number;
}

/** Spacing of the points of a stroke, relative to its half-width; the engine needs no more. */
const STROKE_SPACING = 0.25;

const distanceKm = (from: LatLon, to: LatLon) => courseTo(from, to).distanceDeg * KM_PER_DEG;

/** `stroke` drawn on to `to`, or as it was if that makes it longer than the engine accepts. */
export function extendStroke(stroke: LandStroke, to: LatLon): LandStroke {
  const { points, widthKm } = stroke;
  const [last, before] = [points[points.length - 1], points[points.length - 2]];
  if (last && distanceKm(last, to) === 0) return stroke;
  const settled =
    last && before && distanceKm(before, last) < (STROKE_SPACING * widthKm) / 2
      ? points.slice(0, -1)
      : points;
  const next = [...settled, { lat: to.lat, lon: to.lon }];
  const lengthKm = next.reduce((sum, point, i) => {
    const previous = next[i - 1];
    return previous ? sum + distanceKm(previous, point) : 0;
  }, 0);
  return lengthKm > PLATE_EDIT_BOUNDS.continent_length_km.max ? stroke : { points: next, widthKm };
}

/** Nearest width of a stroke that the engine accepts. */
export function strokeWidthKm(widthKm: number): number {
  const { min, max, step } = PLATE_EDIT_BOUNDS.continent_width_km;
  return Math.min(max, Math.max(min, Math.round(widthKm / step) * step));
}

export type DrawPhase = "drawing" | "done" | "cancelled";

/** A line being drawn to split a plate. */
export interface SplitLine {
  /** Plate below the middle of the line, which is the one to split. */
  plate: number;
  drawn: GlobePath;
  /** Course of the cut, which carries on through the whole plate. */
  cut: GlobePath;
}

const CUT_STEP_DEG = 2;

export function splitLine(preview: PlatePreview, from: LatLon, to: LatLon): SplitLine {
  const course = courseTo(from, to);
  const middle = destination(from, course.bearingDeg, course.distanceDeg / 2);
  const { bearingDeg } = courseTo(middle, to);
  const plate = plateAt(preview, middle).id;
  const walk = (bearing: number, isOn: (distanceDeg: number, at: LatLon) => boolean): LatLon[] => {
    const points: LatLon[] = [];
    for (let distance = CUT_STEP_DEG; distance < 180; distance += CUT_STEP_DEG) {
      const point = destination(middle, bearing, distance);
      if (!isOn(distance, point)) break;
      points.push(point);
    }
    return points;
  };
  const path = (isOn: (distanceDeg: number, at: LatLon) => boolean, ends: LatLon[]): GlobePath => {
    const [back, ahead] = [walk(bearingDeg + 180, isOn), walk(bearingDeg, isOn)];
    const [first, last] = ends;
    const points = [...back.reverse(), middle, ...ahead];
    return {
      points: first && last ? [first, ...points, last] : points,
      middle: back.length + (first ? 1 : 0),
    };
  };
  return {
    plate,
    drawn: path((distance) => distance < course.distanceDeg / 2, [from, to]),
    cut: path((_, at) => plateAt(preview, at).id === plate, []),
  };
}

/** A change, and the drag or control it came from. */
export interface PlateStep {
  edit: PlateEdit;
  gesture: string;
}

let gestureCount = 0;

/** Name for a drag or click, unlike all before it. */
export function newGesture(): string {
  gestureCount += 1;
  return `gesture-${gestureCount}`;
}

/** Adds a change to the list; one more from the same gesture replaces the one before. */
export function withStep(steps: readonly PlateStep[], step: PlateStep): readonly PlateStep[] {
  const last = steps[steps.length - 1];
  return [...(last?.gesture === step.gesture ? steps.slice(0, -1) : steps), step];
}

/** Plates as they will be once the preview has caught up with the latest change. */
export function withPendingEdit(
  plates: readonly PlateInfo[],
  edit: PlateEdit | undefined,
): readonly PlateInfo[] {
  if (!edit || !("plate" in edit)) return plates;
  return plates.map((info): PlateInfo => {
    if (info.id !== edit.plate) return info;
    switch (edit.kind) {
      case "set_motion": {
        const { speed_cm_yr, bearing_deg, spin_deg_per_myr } = edit;
        return { ...info, speed_cm_yr, bearing_deg, spin_deg_per_myr };
      }
      case "move":
        return { ...info, lat_deg: edit.lat_deg, lon_deg: edit.lon_deg };
      case "resize_ocean_plate":
        return { ...info, radius_km: edit.radius_km };
      default:
        return info;
    }
  });
}

/** Screen length of motion arrows: a constant gap around the handle, then this much per `cm/yr`. */
const ARROW_PX_PER_CM_YR = 13;
const ARROW_GAP_PX = 30;
/** Longest arrow on the globe (`deg`), so that a wide view cannot wrap one around it. */
const MAX_ARROW_DEG = 80;

/** Scale of the motion arrows in the current view. */
export interface ArrowScale {
  gapDeg: number;
  degPerCmYr: number;
}

export function arrowScale(degPerPx: number): ArrowScale {
  const longestPx = ARROW_GAP_PX + ARROW_PX_PER_CM_YR * PLATE_EDIT_BOUNDS.speed_cm_yr.max;
  const deg = Math.min(degPerPx, MAX_ARROW_DEG / longestPx);
  return { gapDeg: ARROW_GAP_PX * deg, degPerCmYr: ARROW_PX_PER_CM_YR * deg };
}

export function arrowLengthDeg(speedCmYr: number, scale: ArrowScale): number {
  return scale.gapDeg + scale.degPerCmYr * speedCmYr;
}

/** Speed and direction for which the arrow of `info` ends at `tip`. */
export function motionFromTip(
  info: PlateInfo,
  tip: LatLon,
  scale: ArrowScale,
): { speed_cm_yr: number; bearing_deg: number } {
  const course = courseTo({ lat: info.lat_deg, lon: info.lon_deg }, tip);
  const speed = (course.distanceDeg - scale.gapDeg) / scale.degPerCmYr;
  const { min, max } = PLATE_EDIT_BOUNDS.speed_cm_yr;
  return {
    speed_cm_yr: Math.max(min, Math.min(max, speed)),
    bearing_deg: course.bearingDeg,
  };
}
