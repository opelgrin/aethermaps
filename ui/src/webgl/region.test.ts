import { describe, expect, it } from "vitest";

import { decodeRegionRiversWire, type RegionMeta } from "../bridge";
import {
  DEFAULT_REGION_CAMERA,
  clampRegionCamera,
  frameCameraZoom,
  mapPointAt,
  northDeg,
  regionCellAt,
  regionPointOnScreen,
  zoomRegionAt,
  type RegionMapView,
} from "./regionCamera";
import { buildRegionRivers, REGION_RIVER_STRIDE } from "./regionRivers";

const REGION = {
  name: "Test",
  center_lat_deg: 50,
  center_lon_deg: 10,
  width_km: 400,
  height_km: 300,
  width: 800,
  height: 600,
  cell_m: 500,
} as RegionMeta;
const VIEW: RegionMapView = { region: REGION, camera: DEFAULT_REGION_CAMERA, widthPx: 1000, heightPx: 700 };

describe("region camera", () => {
  it("shows the whole map at first", () => {
    const { x, y } = regionPointOnScreen(VIEW, { lat: 50, lon: 10 });
    expect([x, y]).toEqual([expect.closeTo(500, 6), expect.closeTo(350, 6)]);
    const corner = mapPointAt(VIEW, { x: 0, y: 0 });
    expect(corner.eastKm).toBeLessThan(-200);
    expect(corner.northKm).toBeGreaterThan(150);
  });

  it("zooms around the pointer", () => {
    const pointer = { x: 620, y: 290 };
    const before = mapPointAt(VIEW, pointer);
    const after = mapPointAt({ ...VIEW, camera: zoomRegionAt(VIEW, pointer, 3) }, pointer);
    expect(after.eastKm).toBeCloseTo(before.eastKm, 6);
    expect(after.northKm).toBeCloseTo(before.northKm, 6);
  });

  it("never leaves the map", () => {
    const camera = clampRegionCamera(REGION, VIEW, { eastKm: 9000, northKm: -9000, zoom: 1e6 });
    expect([camera.eastKm, camera.northKm]).toEqual([200, -150]);
    expect(camera.zoom).toBeLessThan(100);
  });

  it("finds cells from the north-west corner", () => {
    expect(regionCellAt(REGION, { eastKm: -199.9, northKm: 149.9 })).toMatchObject({ x: 0, y: 0 });
    expect(regionCellAt(REGION, { eastKm: 199.9, northKm: -149.9 })).toMatchObject({ x: 799, y: 599 });
    expect(regionCellAt(REGION, { eastKm: 200.1, northKm: 0 })).toBeNull();
  });

  it("turns the north arrow with the meridians", () => {
    expect(northDeg(VIEW)).toBeCloseTo(0, 6);
    // East of the middle, the way to the North Pole leads back to the west.
    const east = northDeg({ ...VIEW, camera: { ...DEFAULT_REGION_CAMERA, eastKm: 190 } });
    expect(east).toBeLessThan(0);
    expect(east).toBeGreaterThan(-5);
  });

  it("brings frames of any size into view on the world map", () => {
    const small = frameCameraZoom({ ...REGION, width_km: 100, height_km: 80 }, 1.6);
    const large = frameCameraZoom({ ...REGION, width_km: 2000, height_km: 1500 }, 1.6);
    expect(small).toBeGreaterThan(large);
    expect(large).toBeGreaterThan(1);
  });
});

describe("region rivers", () => {
  const wire = (counts: number[], points: number[]) => {
    const frame = new ArrayBuffer(8 + 4 * counts.length + 4 * points.length);
    new Uint32Array(frame, 0, 2).set([counts.length, points.length / 3]);
    new Uint32Array(frame, 8, counts.length).set(counts);
    new Float32Array(frame, 8 + 4 * counts.length, points.length).set(points);
    return frame;
  };

  it("are read as the engine sends them", () => {
    const rivers = decodeRegionRiversWire(wire([2], [0, 0, 5, 1000, 0, 7]));
    expect([...rivers.counts]).toEqual([2]);
    expect([...rivers.points]).toEqual([0, 0, 5, 1000, 0, 7]);
    expect(() => decodeRegionRiversWire(wire([2], [0, 0, 5]).slice(0, 18))).toThrow();
  });

  it("become ribbons that do not join each other", () => {
    const rivers = decodeRegionRiversWire(
      wire([2, 3], [0, 0, 5, 1000, 0, 7, 0, 9000, 1, 0, 8000, 2, 0, 7000, 3]),
    );
    const { vertices, indices } = buildRegionRivers(rivers);
    expect(vertices).toHaveLength(10 * REGION_RIVER_STRIDE);
    expect(indices).toHaveLength(3 * 6);
    // The first river has the vertices 0–3, the second one 4–9.
    for (let i = 0; i < indices.length; i += 3) {
      const triangle = [...indices.slice(i, i + 3)];
      expect(new Set(triangle.map((v) => v < 4)).size).toBe(1);
    }
    // Eastwards along the first river, with the bank to the north.
    expect([...vertices.slice(0, REGION_RIVER_STRIDE)]).toEqual([0, 0, expect.closeTo(0, 6), 1, 5]);
  });
});
