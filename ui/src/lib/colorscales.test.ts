import { describe, expect, it } from "vitest";

import { buildLayerLut } from "../webgl/luts";
import { colorForValue } from "./colorscales";

describe("cartographic colorscales and GPU LUT generation", () => {
  it("maps elevation, biome, koppen, and zone values matching Rust aether_engine::palette", () => {
    const deepOcean = colorForValue("elevation", -3500, false);
    expect(deepOcean[2]).toBeGreaterThan(deepOcean[0]);

    const highPeak = colorForValue("elevation", 6500, false);
    expect(highPeak[0]).toBeGreaterThan(240);

    expect(colorForValue("biome", 11, false)).toEqual([14, 112, 48]);
    expect(colorForValue("koppen", 30, false)).toEqual([104, 104, 104]);
    expect(colorForValue("zone", 1, false)).toEqual([12, 108, 62]);
    expect(colorForValue("zone", 14, false)).toEqual([236, 242, 248]);
  });

  it("builds valid 256-entry GPU LUTs for continuous and categorical layers including zone", () => {
    const zoneLut = buildLayerLut("zone", false);
    expect(zoneLut.mode).toBe(2);
    expect(zoneLut.legendMinLabel).toBe("14 Climate Zones");
    expect(zoneLut.lutRgba.slice(1 * 4, 1 * 4 + 4)).toEqual(new Uint8Array([12, 108, 62, 255]));

    const elevLut = buildLayerLut("elevation", false);
    expect(elevLut.mode).toBe(0);
    expect(elevLut.lutRgba).toHaveLength(256 * 4);

    const sstLut = buildLayerLut("sst", true);
    expect(sstLut.mode).toBe(1);
    expect(sstLut.seaIceHighlight).toBe(true);
  });
});
