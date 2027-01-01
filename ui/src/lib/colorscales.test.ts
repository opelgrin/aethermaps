import { describe, expect, it } from "vitest";

import { buildLayerLut, getLayerLegendLabels } from "../webgl/luts";
import { colorForValue } from "./colorscales";
import { GOLDEN_SAMPLES, type Rgb } from "./palette.generated";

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
    expect(getLayerLegendLabels("zone", false, "metric").minLabel).toBe("14 Climate Zones");
    expect(zoneLut.lutRgba.slice(1 * 4, 1 * 4 + 4)).toEqual(new Uint8Array([12, 108, 62, 255]));

    const elevLut = buildLayerLut("elevation", false);
    expect(elevLut.mode).toBe(0);
    expect(elevLut.lutRgba).toHaveLength(256 * 4);

    const sstLut = buildLayerLut("sst", true);
    expect(sstLut.mode).toBe(1);
    expect(sstLut.seaIceHighlight).toBe(true);
  });

  it("colors realms by class and people by density", () => {
    const realms = buildLayerLut("realms", false);
    expect(realms.mode).toBe(2);
    expect(Array.from(realms.lutRgba.slice(4 * 2, 4 * 2 + 3))).toEqual(
      colorForValue("realms", 2, false),
    );
    const people = buildLayerLut("population", false);
    expect(people.maskOcean).toBe(true);
    expect(colorForValue("population", 200, false)).not.toEqual(colorForValue("population", 0, false));
    expect(getLayerLegendLabels("population", false, "metric").maxLabel).toBe("200+ people/km²");
    expect(getLayerLegendLabels("population", false, "imperial").maxLabel).toBe("518+ people/mi²");
  });

  // `GOLDEN_SAMPLES` is evaluated by the Rust engine palette (the exact functions behind PNG
  // exports), so this fails if the TypeScript sampler diverges from it.
  const goldenCases: [string, (value: number) => Rgb][] = [
    ["elevation", (v) => colorForValue("elevation", v, false)],
    ["temperature", (v) => colorForValue("temperature", v, false)],
    ["precipitation", (v) => colorForValue("precipitation", v, false)],
    ["precipitationMonthly", (v) => colorForValue("precipitation", v, true)],
    ["soilMoisture", (v) => colorForValue("soil_moisture", v, false)],
    ["runoff", (v) => colorForValue("runoff", v, false)],
    ["discharge", (v) => colorForValue("discharge", v, false)],
    ["sst", (v) => colorForValue("sst", v, false)],
  ];

  it.each(goldenCases)("%s matches the engine's sampled colours", (key, sample) => {
    const golden = GOLDEN_SAMPLES[key];
    expect(golden?.length).toBeGreaterThan(0);
    for (const [input, expected] of golden ?? []) {
      expect(sample(input), `${key}(${input})`).toEqual(expected);
    }
  });

  it("covers every golden layer", () => {
    expect(Object.keys(GOLDEN_SAMPLES).sort()).toEqual(goldenCases.map(([k]) => k).sort());
  });
});
