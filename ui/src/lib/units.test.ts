import { beforeEach, describe, expect, it } from "vitest";

import { getLayerLegendLabels } from "../webgl/luts";
import {
  cToF,
  deltaCToF,
  formatArea,
  formatDays,
  formatDensity,
  formatDischarge,
  formatDistanceKm,
  formatElevation,
  formatElevationInput,
  formatGridSpacing,
  formatPeople,
  formatPrecip,
  formatTemp,
  formatTempDelta,
  formatWindSpeed,
  ftToM,
  kmToMi,
  m3psToCfs,
  mmToIn,
  mpsToMph,
  mToFt,
  parseElevationInput,
  persistUnitSystem,
  readStoredUnitSystem,
  UNIT_SYSTEM_STORAGE_KEY,
} from "./units";

describe("unit conversions and formatting", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("defaults to metric and persists explicit unit system overrides", () => {
    expect(readStoredUnitSystem()).toBe("metric");
    persistUnitSystem("imperial");
    expect(window.localStorage.getItem(UNIT_SYSTEM_STORAGE_KEY)).toBe("imperial");
    expect(readStoredUnitSystem()).toBe("imperial");
    persistUnitSystem("metric");
    expect(readStoredUnitSystem()).toBe("metric");
  });

  it("falls back to metric for unrecognized stored values", () => {
    window.localStorage.setItem(UNIT_SYSTEM_STORAGE_KEY, "kelvin");
    expect(readStoredUnitSystem()).toBe("metric");
  });

  it("converts absolute temperatures and temperature deltas accurately", () => {
    expect(cToF(0)).toBeCloseTo(32, 6);
    expect(cToF(100)).toBeCloseTo(212, 6);
    expect(cToF(-40)).toBeCloseTo(-40, 6);
    expect(deltaCToF(5)).toBeCloseTo(9, 6);
    expect(deltaCToF(-5)).toBeCloseTo(-9, 6);

    expect(formatTemp(0, "metric")).toBe("0.0 °C");
    expect(formatTemp(0, "imperial")).toBe("32.0 °F");
    expect(formatTemp(-0.01, "metric", { decimals: 1 })).toBe("0.0 °C");
    expect(formatTemp(42, "imperial", { decimals: 0, signed: true })).toBe("+108 °F");

    expect(formatTempDelta(5, "imperial", { decimals: 0, signed: true })).toBe("+9 °F");
    expect(formatTempDelta(-5, "imperial", { decimals: 0, signed: true })).toBe("-9 °F");
    expect(formatTempDelta(4.5, "imperial", { decimals: 1, signed: true })).toBe("+8.1 °F");
    expect(formatTempDelta(0, "metric", { decimals: 1, signed: true, unit: false })).toBe("+0.0");
  });

  it("round-trips elevation and formats distance, precip, wind, and discharge", () => {
    expect(ftToM(mToFt(2500))).toBeCloseTo(2500, 6);
    expect(mmToIn(25.4)).toBeCloseTo(1, 6);
    expect(kmToMi(100)).toBeCloseTo(62.1371, 3);
    expect(mpsToMph(10)).toBeCloseTo(22.3694, 3);
    expect(m3psToCfs(1)).toBeCloseTo(35.3147, 3);

    expect(formatElevation(1000, "metric")).toBe("1000 m");
    expect(formatElevation(1000, "imperial")).toBe("3281 ft");
    expect(formatElevation(6500, "metric", { signed: true })).toBe("+6500 m");

    expect(formatPrecip(25.4, "metric")).toBe("25 mm");
    expect(formatPrecip(25.4, "imperial")).toBe("1.00 in");
    expect(formatPrecip(254, "imperial", { suffix: "/yr" })).toBe("10.0 in/yr");
    expect(formatPrecip(3600, "imperial", { suffix: "/yr", decimals: 0, plus: true })).toBe(
      "142+ in/yr",
    );

    expect(formatDistanceKm(160, "metric")).toBe("160km");
    expect(formatDistanceKm(160, "imperial")).toBe("99mi");
    expect(formatGridSpacing(180, "metric")).toBe("2° · ~222 km");
    expect(formatGridSpacing(180, "imperial")).toBe("2° · ~138 mi");
    expect(formatGridSpacing(540, "metric")).toBe("0.67° · ~74 km");
    expect(formatGridSpacing(1024, "metric")).toBe("0.35° · ~39 km");
    expect(formatGridSpacing(4096, "metric")).toBe("0.09° · ~10 km");
    expect(formatWindSpeed(10, "metric")).toBe("10.0 m/s");
    expect(formatWindSpeed(10, "imperial")).toBe("22.4 mph");
    expect(formatDischarge(100, "metric")).toBe("100 m³/s");
    expect(formatDischarge(100, "imperial")).toBe("3531 ft³/s");
  });

  it("parses elevation form fields without drifting from metric defaults and limits", () => {
    const anchorsM = [-2500, -9500, -1];
    for (const system of ["metric", "imperial"] as const) {
      for (const meters of anchorsM) {
        const shown = formatElevationInput(meters, system);
        expect(parseElevationInput(shown, system, anchorsM)).toBe(meters);
      }
    }
    expect(parseElevationInput("-1000", "metric", anchorsM)).toBe(-1000);
    expect(parseElevationInput("-1000", "imperial", anchorsM)).toBeCloseTo(-304.8, 6);
  });

  it("formats legend labels for metric and imperial without changing LUT scales", () => {
    expect(getLayerLegendLabels("temperature", false, "metric")).toEqual({
      minLabel: "-45 °C",
      maxLabel: "+42 °C",
    });
    expect(getLayerLegendLabels("temperature", false, "imperial")).toEqual({
      minLabel: "-49 °F",
      maxLabel: "+108 °F",
    });
    expect(getLayerLegendLabels("elevation", false, "imperial")).toEqual({
      minLabel: "-19685 ft",
      maxLabel: "+21325 ft",
    });
    expect(getLayerLegendLabels("precipitation", true, "imperial")).toEqual({
      minLabel: "0 in",
      maxLabel: "12+ in/mo",
    });
    expect(getLayerLegendLabels("precipitation", false, "imperial")).toEqual({
      minLabel: "0 in",
      maxLabel: "142+ in/yr",
    });
    expect(getLayerLegendLabels("runoff", false, "imperial")).toEqual({
      minLabel: "0 in/yr",
      maxLabel: "94+ in/yr",
    });
    expect(getLayerLegendLabels("discharge", false, "imperial")).toEqual({
      minLabel: "35 ft³/s",
      maxLabel: "3.5M ft³/s",
    });
    expect(getLayerLegendLabels("sst", true, "imperial")).toEqual({
      minLabel: "29 °F (Ice)",
      maxLabel: "+90 °F",
    });
  });
});

describe("numbers of political maps", () => {
  const plain = (text: string) => text.replace(/[\s\u202f\u00a0,.’']/g, "");

  it("rounds people to what a generated map is worth", () => {
    expect(formatPeople(1_271_000_000)).toBe(`${(1.27).toLocaleString()} billion`);
    expect(formatPeople(999_800_000)).toBe("1 billion");
    expect(formatPeople(1_843_210)).toBe(`${(1.84).toLocaleString()} million`);
    expect(plain(formatPeople(438_912))).toBe("439000");
    // Just below a million never reads as "1,000,000".
    expect(formatPeople(999_800)).toBe("1 million");
    expect(formatPeople(0)).toBe("0");
  });

  it("converts areas and densities", () => {
    expect(plain(formatArea(259_000, "metric"))).toBe("259000km²");
    expect(plain(formatArea(259_000, "imperial"))).toBe("100000mi²");
    expect(formatArea(2.43, "metric")).toBe("2.4 km²");
    expect(formatArea(0.34, "metric")).toBe("0.34 km²");
    expect(formatArea(0.004, "metric")).toBe("< 0.01 km²");
    expect(formatArea(0.34, "imperial")).toBe("0.13 mi²");
    expect(formatDensity(500, 100, "metric")).toBe("5.0 people/km²");
    expect(formatDensity(5_000, 100, "imperial")).toBe("129 people/mi²");
    expect(formatDensity(5, 0, "metric")).toBe("—");
  });

  it("counts days", () => {
    expect(["0.3", "1.2", "6.6"].map((d) => formatDays(Number(d)))).toEqual([
      "under a day",
      "1 day",
      "7 days",
    ]);
  });
});
