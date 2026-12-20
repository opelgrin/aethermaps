import { describe, expect, it } from "vitest";

import {
  cellToLatLon,
  colorForValue,
  decodeRasterToRgba,
  normalizedUvToLatLon,
} from "./colorscales";

describe("coordinate orientation and raster colorscales", () => {
  it("obeys universal AetherMaps orientation (y=0 North +90, x=0 West -180)", () => {
    const nw = cellToLatLon(0, 0, 360, 180);
    expect(nw.lat).toBeCloseTo(89.5, 5);
    expect(nw.lon).toBeCloseTo(-179.5, 5);

    const se = cellToLatLon(359, 179, 360, 180);
    expect(se.lat).toBeCloseTo(-89.5, 5);
    expect(se.lon).toBeCloseTo(179.5, 5);

    const center = normalizedUvToLatLon(0.5, 0.5);
    expect(center.lat).toBeCloseTo(0, 5);
    expect(center.lon).toBeCloseTo(0, 5);
  });

  it("decodes f32 elevation and u8 biome binary rasters into valid RGBA pixels", () => {
    const elev = new Float32Array([-3000, 0, 2500, 6000]);
    const elevRgba = decodeRasterToRgba(elev.buffer, 2, 2, "f32", "elevation", false);
    expect(elevRgba).toHaveLength(16);
    // Deep ocean should be blue-dominant; high mountain near snow white
    expect(elevRgba[2]).toBeGreaterThan(elevRgba[0] ?? 0);
    expect(elevRgba[12]).toBeGreaterThan(200);
    expect(elevRgba[15]).toBe(255);

    const biomes = new Uint8Array([0, 11, 12, 14]);
    const biomeRgba = decodeRasterToRgba(biomes.buffer, 2, 2, "u8", "biome", false);
    expect(biomeRgba).toHaveLength(16);
    expect(colorForValue("biome", 11, false)).toEqual([14, 112, 48]);
    expect(biomeRgba[4]).toBe(14);
    expect(biomeRgba[5]).toBe(112);
    expect(biomeRgba[6]).toBe(48);
  });
});
