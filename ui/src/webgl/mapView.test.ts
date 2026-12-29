import { describe, expect, it } from "vitest";

import type { LatLon } from "../lib/globe";
import { courseTo } from "../lib/globe";
import { fromScreen, surfacePath, surfaceRing, toScreen, type MapView } from "./mapView";
import { DEFAULT_CAMERA_2D } from "./types";

const FLAT: MapView = {
  viewMode: "2d",
  widthPx: 1200,
  heightPx: 600,
  cam2d: DEFAULT_CAMERA_2D,
  cam3d: { yaw: 0, pitch: 0, distance: 2.6 },
};
const GLOBE: MapView = { ...FLAT, viewMode: "3d" };
const RADIUS_DEG = 6;

/** Unbroken lines of the ring, as positions on the screen. */
function linesOf(view: MapView, center: LatLon, radiusDeg = RADIUS_DEG) {
  return surfaceRing(view, center, radiusDeg)
    .split("M")
    .slice(1)
    .map((line) => line.split("L").map((at) => at.split(" ").map(Number) as [number, number]));
}

const spread = (values: number[]) => Math.max(...values) - Math.min(...values);
const size = (line: [number, number][]) => [0, 1].map((axis) => spread(line.map((p) => p[axis] ?? 0)));

describe("fromScreen", () => {
  it("undoes toScreen on the map and the globe", () => {
    const point = { lat: 25, lon: -30 };
    for (const view of [FLAT, GLOBE]) {
      const at = toScreen(view, point);
      const back = at && fromScreen(view, at);
      expect(back && courseTo(point, back).distanceDeg).toBeLessThan(0.5);
    }
  });

  it("finds no ground beside the globe", () => {
    expect(fromScreen(GLOBE, { x: 5, y: 5 })).toBeNull();
  });
});

describe("surfacePath", () => {
  it("comes back in on the other side of the map", () => {
    const points = [150, 170, -170, -150].map((lon) => ({ lat: 0, lon }));
    const xs = [...surfacePath(FLAT, { points, middle: 1 }).matchAll(/[ML](\S+)/g)].map((m) => Number(m[1]));
    for (const point of points) {
      const at = toScreen(FLAT, point)?.x ?? NaN;
      expect(Math.min(...xs.map((x) => Math.abs(x - at)))).toBeLessThan(0.1);
    }
  });
});

describe("surfaceRing", () => {
  it("keeps its distance on the ground, wherever it is drawn", () => {
    // Drawings float slightly above the ground. That shifts them by up to 1.5 px, which is little
    // ground here but a lot where the globe curves away.
    for (const center of [{ lat: 0, lon: 0 }, { lat: 20, lon: 15 }, { lat: -15, lon: -20 }]) {
      const [line = []] = linesOf(GLOBE, center);
      expect(line.length).toBeGreaterThan(50);
      for (const [x, y] of line) {
        const point = fromScreen(GLOBE, { x, y });
        const distance = point ? courseTo(center, point).distanceDeg : NaN;
        expect(Math.abs(distance - RADIUS_DEG)).toBeLessThan(0.4);
      }
    }
  });

  it("widens towards the poles of the map", () => {
    const [atEquator, at60] = [0, 60].map((lat) => size(linesOf(FLAT, { lat, lon: 0 })[1] ?? []));
    expect((atEquator?.[0] ?? 0) / (atEquator?.[1] ?? 1)).toBeCloseTo(1, 1);
    expect((at60?.[0] ?? 0) / (at60?.[1] ?? 1)).toBeCloseTo(2, 1);
  });

  it("repeats with the map across the date line", () => {
    const lines = linesOf(FLAT, { lat: 10, lon: 178 });
    expect(lines).toHaveLength(3);
    const starts = lines.map((line) => line[0]?.[0] ?? 0);
    const world = (starts[1] ?? 0) - (starts[0] ?? 0);
    expect((starts[2] ?? 0) - (starts[1] ?? 0)).toBeCloseTo(world, 0);
  });

  it("becomes a line across the whole map around either pole", () => {
    for (const lat of [88, -88]) {
      const lines = linesOf(FLAT, { lat, lon: 40 });
      const world = (lines[1]?.[0]?.[0] ?? 0) - (lines[0]?.[0]?.[0] ?? 0);
      expect(size(lines[1] ?? [])[0]).toBeCloseTo(Math.abs(world), 0);
    }
  });

  it("hides the part behind the globe", () => {
    const [front, edge] = [0, 66].map((lon) => linesOf(GLOBE, { lat: 0, lon }).flat().length);
    expect(edge).toBeGreaterThan(0);
    expect(edge).toBeLessThan(front ?? 0);
  });
});
