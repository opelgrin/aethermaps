import { describe, expect, it } from "vitest";

import { PLATE_EDIT_BOUNDS } from "../bridge";
import type { PlateEdit, PlateInfo, PlatePreview } from "../bridge";
import { buildBoundaryGeometry, buildPlateLut, plateClassIds } from "../webgl/plateLayer";
import { OVERLAY_VERTEX_STRIDE } from "../webgl/streamlines";
import { courseTo, destination, type LatLon } from "./globe";
import { PLATE_COLORS } from "./palette.generated";
import {
  areNeighbours,
  arrowLengthDeg,
  arrowScale,
  extendStroke,
  motionFromTip,
  nearestBoundary,
  plateAt,
  splitLine,
  strokeWidthKm,
  withPendingEdit,
  withStep,
  type LandStroke,
} from "./plates";

const PLATE: PlateInfo = {
  id: 2,
  lat_deg: 62,
  lon_deg: 171,
  speed_cm_yr: 6.5,
  bearing_deg: 75,
  spin_deg_per_myr: 0.1,
  continents: 1,
  radius_km: null,
};

/** Two boundaries: one across the date line at 10°N, one on the equator at 90°E. */
const PREVIEW: PlatePreview = {
  width: 4,
  height: 2,
  elevation: new Uint8Array(new Float32Array([1, -1, -1, -1, -1, -1, -1, 5]).buffer),
  plate: new Uint8Array([0, 1, 1, 0, 2, 2, 2, 3]),
  segments: new Float32Array([10, 179.5, 10, -179.5, 4, 1, 0, 90, 1, 90, -3, 0]),
  segmentClasses: new Uint8Array([5, 1, 0, 0, 0, 2]),
  plates: [PLATE],
  sea_level_crust_km: 30,
  ocean_fraction: 0.7,
  original_ocean_fraction: 0.7,
  next_plate_id: 0,
  sculpted: false,
};

describe("plate geometry", () => {
  it("finds the course back to a point it travelled to, also over the pole and date line", () => {
    for (const from of [
      { lat: 0, lon: 0 },
      { lat: 62, lon: 171 },
      { lat: -85, lon: -20 },
    ]) {
      for (const bearing of [0, 75, 180, 290]) {
        const course = courseTo(from, destination(from, bearing, 40));
        expect(course.distanceDeg).toBeCloseTo(40, 6);
        expect(Math.cos(((course.bearingDeg - bearing) * Math.PI) / 180)).toBeCloseTo(1, 9);
      }
    }
  });

  it("reads the same motion back from an arrow at any zoom", () => {
    for (const degPerPx of [0.01, 0.2, 3]) {
      const scale = arrowScale(degPerPx);
      const from = { lat: PLATE.lat_deg, lon: PLATE.lon_deg };
      const length = arrowLengthDeg(PLATE.speed_cm_yr, scale);
      const motion = motionFromTip(PLATE, destination(from, PLATE.bearing_deg, length), scale);
      expect(motion.speed_cm_yr).toBeCloseTo(PLATE.speed_cm_yr, 6);
      expect(motion.bearing_deg).toBeCloseTo(PLATE.bearing_deg, 6);
      // Dropping the arrow on the handle stops the plate; a very long arrow stays within limits.
      expect(motionFromTip(PLATE, from, scale).speed_cm_yr).toBe(0);
      expect(motionFromTip(PLATE, destination(from, 0, 179), scale).speed_cm_yr).toBe(15);
    }
  });

  it("finds the boundary under the pointer, across the date line and within reach only", () => {
    const point = { lat: 10.5, lon: -179.9 };
    expect(nearestBoundary(PREVIEW, point, 2)).toEqual({
      setting: 5,
      lower: 1,
      upper: 0,
      convergenceCmYr: 4,
      shearCmYr: 1,
    });
    expect(nearestBoundary(PREVIEW, point, 0.2)).toBeNull();
    expect(nearestBoundary(PREVIEW, point, 180, [2, 0])?.convergenceCmYr).toBe(-3);
  });

  it("reads plate and land from the cell under a point", () => {
    expect(plateAt(PREVIEW, { lat: 45, lon: -170 })).toEqual({ id: 0, isLand: true });
    expect(plateAt(PREVIEW, { lat: -90, lon: 179.9 })).toEqual({ id: 3, isLand: true });
    expect(plateAt(PREVIEW, { lat: 90, lon: 0 })).toEqual({ id: 1, isLand: false });
  });
});

describe("splitting and joining", () => {
  it("knows which plates touch, in either order", () => {
    expect(areNeighbours(PREVIEW, [0, 1]) && areNeighbours(PREVIEW, [1, 0])).toBe(true);
    expect(areNeighbours(PREVIEW, [1, 2])).toBe(false);
  });

  it("carries a cut on through the plate below the middle of the line", () => {
    // Plate 1 fills the northern half between 90°W and 90°E.
    const [from, to] = [{ lat: 60, lon: -10 }, { lat: 30, lon: 10 }];
    const { plate, drawn, cut } = splitLine(PREVIEW, from, to);
    expect(plate).toBe(1);
    expect([drawn.points[0], drawn.points[drawn.points.length - 1]]).toEqual([from, to]);
    expect(cut.points.every((point) => plateAt(PREVIEW, point).id === 1)).toBe(true);
    const ends = [cut.points[0], cut.points[cut.points.length - 1]];
    expect(ends[0]?.lon).toBeLessThan(-80);
    expect(ends[1]?.lat).toBeLessThan(5);
    for (const path of [drawn, cut]) {
      const middle = path.points[path.middle] ?? from;
      const [a, b] = [courseTo(middle, from), courseTo(middle, to)];
      expect(a.distanceDeg).toBeCloseTo(b.distanceDeg, 6);
    }
  });
});

describe("plate changes", () => {
  const move = (lat_deg: number): PlateEdit => ({ kind: "move", plate: 2, lat_deg, lon_deg: 0 });

  it("keeps one step per drag", () => {
    let steps = withStep([], { edit: move(1), gesture: "a" });
    steps = withStep(steps, { edit: move(2), gesture: "a" });
    steps = withStep(steps, { edit: move(3), gesture: "b" });
    expect(steps.map((step) => step.edit)).toEqual([move(2), move(3)]);
  });

  it("shows a change before the preview has caught up", () => {
    expect(withPendingEdit([PLATE], move(5))[0]).toEqual({ ...PLATE, lat_deg: 5, lon_deg: 0 });
    expect(withPendingEdit([PLATE], { ...move(5), plate: 1 } as PlateEdit)).toEqual([PLATE]);
  });
});

describe("plate rendering", () => {
  it("colours every plate by its id and lifts the selected one", () => {
    const lut = buildPlateLut(1).lutRgba;
    const texel = (id: number) => Array.from(lut.slice(id * 4, id * 4 + 3));
    const [first, second, , fourth] = plateClassIds(new Uint8Array([0, 1, 2, 18]));
    expect(texel(first ?? 0)).toEqual(PLATE_COLORS[0]);
    expect(texel(fourth ?? 0)).toEqual(PLATE_COLORS[0]);
    texel(second ?? 0).forEach((c, i) => expect(c).toBeGreaterThan(PLATE_COLORS[1]?.[i] ?? 0));
  });

  it("draws boundaries across the date line without crossing the whole map", () => {
    const vertices = buildBoundaryGeometry(PREVIEW, null);
    // Two segments, each as an edge and a line of six vertices.
    expect(vertices.length).toBe(2 * 2 * 6 * OVERLAY_VERTEX_STRIDE);
    for (let v = 0; v < vertices.length; v += 6 * OVERLAY_VERTEX_STRIDE) {
      const lon = (vertex: number) => vertices[v + vertex * OVERLAY_VERTEX_STRIDE] ?? 0;
      expect(Math.abs(lon(2) - lon(0))).toBeLessThanOrEqual(1);
    }
    expect(vertices.every(Number.isFinite)).toBe(true);
    const wide = buildBoundaryGeometry(PREVIEW, [0, 1]);
    expect(Math.abs(wide[3] ?? 0)).toBeGreaterThan(Math.abs(vertices[3] ?? 0));
  });
});

describe("land strokes", () => {
  const { min, max } = PLATE_EDIT_BOUNDS.continent_width_km;
  const paint = (widthKm: number, [first, ...rest]: LatLon[]) =>
    rest.reduce<LandStroke>(extendStroke, { points: first ? [first] : [], widthKm });

  it("keep only as many points as their width needs, up to the pointer", () => {
    const course = Array.from({ length: 101 }, (_, i) => ({ lat: 0, lon: 170 + i * 0.2 }));
    const { points } = paint(2000, course);
    expect([points[0], points[points.length - 1]]).toEqual([course[0], course[100]]);
    // 2,200 km in steps of a quarter of the half-width.
    expect(points.length).toBeGreaterThan(7);
    expect(points.length).toBeLessThan(12);
    const settled = paint(2000, course.slice(0, 50)).points.slice(0, -1);
    expect(points.slice(0, settled.length)).toEqual(settled);
  });

  it("stop where they get longer than the engine accepts", () => {
    const around = Array.from({ length: 36 }, (_, i) => ({ lat: 0, lon: i * 10 }));
    const { points } = paint(2000, around);
    expect(points[points.length - 1]).toEqual({ lat: 0, lon: 170 });
  });

  it("stay clicks while the pointer rests", () => {
    const at = { lat: 60, lon: 170 };
    expect(paint(min, [at, at]).points).toEqual([at]);
  });

  it("have widths that the engine accepts", () => {
    expect([1, 1234, 1e6].map(strokeWidthKm)).toEqual([min, 1250, max]);
    // The keys change every width, also the smallest one in fine steps.
    expect(strokeWidthKm(min * 1.09)).toBeGreaterThan(min);
  });
});
