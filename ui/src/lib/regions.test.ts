import { describe, expect, it } from "vitest";

import { REGION_BOUNDS, type RegionFrame } from "../bridge";
import { MAX_REGION_CELLS, MIN_REGION_CELL_M, REGION_GRID_SAMPLES } from "./engine.generated";
import type { LatLon } from "./globe";
import {
  FRAME_GRIPS,
  defaultFrame,
  frameBetween,
  frameOutline,
  gripPoint,
  isInFrame,
  moveFrame,
  regionCellM,
  regionCells,
  RegionProjection,
  resizeFrame,
  surroundsPole,
} from "./regions";

/** Distance on the ground (`km`), however the longitudes are written. */
function apartKm(a: LatLon, b: LatLon): number {
  const { eastKm, northKm } = new RegionProjection(a).toMap(b);
  return Math.hypot(eastKm, northKm);
}

const FRAMES: Record<string, RegionFrame> = {
  "in the middle latitudes": { center_lat_deg: 47, center_lon_deg: 9, width_km: 400, height_km: 300 },
  "across the date line": { center_lat_deg: -20, center_lon_deg: 179.5, width_km: 900, height_km: 700 },
  "around the pole": { center_lat_deg: 88, center_lon_deg: 30, width_km: 1200, height_km: 1000 },
};

describe("RegionProjection", () => {
  it("matches distances worked out by hand", () => {
    const equator = new RegionProjection({ lat: 0, lon: 0 });
    const north = equator.toMap({ lat: 1, lon: 0 });
    expect(north.eastKm).toBeCloseTo(0, 6);
    expect(north.northKm).toBeCloseTo(2 * 6371 * Math.sin(Math.PI / 360), 6);
    const quarter = equator.toMap({ lat: 0, lon: 90 });
    expect(quarter.eastKm).toBeCloseTo(6371 * Math.SQRT2, 6);
    expect(quarter.northKm).toBeCloseTo(0, 6);
  });

  it.each([
    [47, 9],
    [-65, 179.8],
    [90, 0],
    [-90, 0],
  ])("finds its way back around %s°, %s°", (lat, lon) => {
    const projection = new RegionProjection({ lat, lon });
    for (const at of [
      { eastKm: 0, northKm: 0 },
      { eastKm: 310, northKm: -140 },
      { eastKm: -950, northKm: 800 },
    ]) {
      const back = projection.toMap(projection.toGlobe(at));
      expect(back.eastKm).toBeCloseTo(at.eastKm, 5);
      expect(back.northKm).toBeCloseTo(at.northKm, 5);
    }
  });
});

describe.each(Object.entries(FRAMES))("a frame %s", (_, frame) => {
  const grips = FRAME_GRIPS.map((grip) => ({ grip, name: `${grip.east}:${grip.north}` }));

  it.each(grips)("keeps the opposite edge in place while $name is dragged", ({ grip }) => {
    const target = gripPoint({ ...frame, width_km: frame.width_km + 120, height_km: frame.height_km + 80 }, grip);
    const resized = resizeFrame(frame, grip, target);
    const other = { east: -grip.east, north: -grip.north } as typeof grip;
    // Beside a pole the frame turns as its middle moves east or west, which moves both sides a bit.
    const turns = surroundsPole(frame) && grip.north === 0;
    const offKm = turns ? 0.1 * frame.width_km : 2;
    expect(apartKm(gripPoint(frame, other), gripPoint(resized, other))).toBeLessThan(offKm);
    expect(apartKm(gripPoint(resized, grip), target)).toBeLessThan(offKm);
  });

  it("keeps the ground it is held by under the pointer", () => {
    const held = gripPoint(
      { ...frame, width_km: frame.width_km / 2, height_km: frame.height_km / 2 },
      { east: 1, north: -1 },
    );
    const before = new RegionProjection({ lat: frame.center_lat_deg, lon: frame.center_lon_deg }).toMap(held);
    const to = { lat: frame.center_lat_deg - 5, lon: frame.center_lon_deg + 4 };
    const moved = moveFrame(frame, held, to);
    const after = new RegionProjection({ lat: moved.center_lat_deg, lon: moved.center_lon_deg }).toMap(to);
    expect(after.eastKm).toBeCloseTo(before.eastKm, 1);
    expect(after.northKm).toBeCloseTo(before.northKm, 1);
    expect([moved.width_km, moved.height_km]).toEqual([frame.width_km, frame.height_km]);
  });

  it("has a closed outline on its edge", () => {
    const { points } = frameOutline(frame);
    const [first, last] = [points[0], points[points.length - 1]];
    if (!first || !last) throw new Error("the outline is empty");
    expect(apartKm(first, last)).toBeLessThan(1e-3);
    const smaller = { ...frame, width_km: frame.width_km - 1, height_km: frame.height_km - 1 };
    const larger = { ...frame, width_km: frame.width_km + 1, height_km: frame.height_km + 1 };
    for (const point of points) {
      expect(isInFrame(larger, point)).toBe(true);
      expect(isInFrame(smaller, point)).toBe(false);
    }
  });
});

describe("frames", () => {
  it("are drawn from corner to corner in any direction", () => {
    const corner = { lat: 45, lon: 178 };
    for (const to of [
      { lat: 40, lon: -176 },
      { lat: 49, lon: -176 },
      { lat: 40, lon: 172 },
      { lat: 49, lon: 172 },
    ]) {
      const frame = frameBetween(corner, to);
      const nearest = (point: LatLon) =>
        Math.min(...FRAME_GRIPS.map((grip) => apartKm(gripPoint(frame, grip), point)));
      expect(nearest(corner)).toBeLessThan(1);
      expect(nearest(to)).toBeLessThan(2);
    }
  });

  it("stay within the limits of the engine", () => {
    const corner = { lat: 0, lon: 0 };
    const tiny = frameBetween(corner, { lat: 0.01, lon: 0.01 });
    expect([tiny.width_km, tiny.height_km]).toEqual([REGION_BOUNDS.width_km.min, REGION_BOUNDS.height_km.min]);
    const huge = frameBetween(corner, { lat: -40, lon: 60 });
    expect([huge.width_km, huge.height_km]).toEqual([REGION_BOUNDS.width_km.max, REGION_BOUNDS.height_km.max]);
    const fixed = gripPoint(huge, { east: -1, north: 1 });
    expect(apartKm(fixed, corner)).toBeLessThan(1);
  });

  it("know whether a pole lies within them", () => {
    expect(surroundsPole(defaultFrame({ lat: 89.5, lon: 0 }))).toBe(true);
    expect(surroundsPole(defaultFrame({ lat: -89.5, lon: 120 }))).toBe(true);
    expect(surroundsPole(defaultFrame({ lat: 80, lon: 0 }))).toBe(false);
  });

  it("get coarser cells as they grow without cliff jumps", () => {
    const { min, max } = REGION_BOUNDS.width_km;
    const editHeight = 512;
    const cells = [min, 400, 900, max].map((width_km) =>
      regionCellM({ width_km, height_km: min }, "standard", editHeight),
    );
    expect(cells[0]).toBe(MIN_REGION_CELL_M);
    expect([...cells].sort((a, b) => a - b)).toEqual(cells);
    const c400 = regionCellM({ width_km: 400, height_km: 400 }, "standard", editHeight);
    const c401 = regionCellM({ width_km: 401, height_km: 401 }, "standard", editHeight);
    expect(c401 / c400).toBeLessThan(1.2);
    const strip = regionCellM({ width_km: 2000, height_km: 200 }, "standard", editHeight);
    const square = regionCellM({ width_km: 2000, height_km: 2000 }, "standard", editHeight);
    expect(strip).toBeLessThan(square);
    expect(2000_000 / strip).toBeLessThanOrEqual(MAX_REGION_CELLS);
  });

  it.each(REGION_GRID_SAMPLES)(
    "$width_km × $height_km km at $detail detail of a $editHeight-row world get the cells of the engine",
    ({ detail, editHeight, cellM, cells, ...frame }) => {
      expect(regionCellM(frame, detail, editHeight)).toBe(cellM);
      expect(regionCells(frame, cellM)).toEqual(cells);
    },
  );

  it("give finer cells at higher detail tiers", () => {
    const frame = { width_km: 400, height_km: 300 };
    const draft = regionCellM(frame, "draft", 512);
    const standard = regionCellM(frame, "standard", 512);
    const detailed = regionCellM(frame, "detailed", 512);
    expect(draft).toBeGreaterThan(standard);
    expect(standard).toBeGreaterThan(detailed);
  });
});
