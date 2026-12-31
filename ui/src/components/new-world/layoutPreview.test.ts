import { describe, expect, it } from "vitest";

import { TECTONIC_ARCHETYPES } from "../../bridge";
import type { LayoutPreview } from "../../bridge";
import { BOUNDARY_COLORS, PLATE_COLORS, PROVINCE_COLORS } from "../../lib/palette.generated";
import { classViewPixels, provincesOnLand } from "./layoutPreview";
import { parseSeed } from "../../lib/seed";
import { applyArchetype, INITIAL_TECTONIC_FORM, tectonicParamsOf } from "./tectonics";

/** Land everywhere except in the first column. */
function layout(): LayoutPreview {
  const [width, height] = [6, 3];
  const cells = width * height;
  const sea = (i: number) => i % width === 0;
  return {
    width,
    height,
    elevation: Float32Array.from({ length: cells }, (_, i) => (sea(i) ? -3000 : 200)),
    province: Uint8Array.from({ length: cells }, (_, i) => (sea(i) ? 0 : i === 8 ? 2 : 3)),
    plate: new Uint8Array(cells).fill(PLATE_COLORS.length + 1),
    boundary: Uint8Array.from({ length: cells }, (_, i) => (i === 9 ? 2 : 0)),
  };
}

const pixel = (pixels: Uint8ClampedArray, i: number) => Array.from(pixels.slice(i * 4, i * 4 + 3));

describe("layout preview", () => {
  it("colours provinces, with darker coasts and tinted sea", () => {
    const pixels = classViewPixels(layout(), "provinces", 0);
    expect(pixel(pixels, 8)).toEqual(PROVINCE_COLORS[2]);
    expect(pixel(pixels, 9)).toEqual(PROVINCE_COLORS[3]);
    // Both neighbours of the sea column are coasts: the map wraps around.
    expect(pixel(pixels, 7)).toEqual(pixel(pixels, 11));
    expect(pixel(pixels, 7)).not.toEqual(PROVINCE_COLORS[3]);
    expect(pixel(pixels, 6)).not.toEqual(PROVINCE_COLORS[0]);
  });

  it("colours plates beyond the table and draws boundaries over them", () => {
    const pixels = classViewPixels(layout(), "plates", 0);
    expect(pixel(pixels, 8)).toEqual(PLATE_COLORS[1]);
    expect(pixel(pixels, 9)).toEqual(BOUNDARY_COLORS[1]);
  });

  it("lists only continental provinces above the chosen sea level, most common first", () => {
    expect(provincesOnLand(layout(), 0)).toEqual([3, 2]);
    // Lowered sea level exposes ocean-floor cells, which should stay out of the land legend.
    expect(provincesOnLand(layout(), -4000)).toEqual([3, 2]);
    expect(provincesOnLand(layout(), 300)).toEqual([]);
  });
});

describe("tectonic form", () => {
  it("keeps the globe orientation when the archetype changes", () => {
    const turned = { ...INITIAL_TECTONIC_FORM.params, globe_tilt_deg: 40 };
    expect(applyArchetype("oceanic", turned)).toEqual({
      ...TECTONIC_ARCHETYPES.oceanic,
      globe_tilt_deg: 40,
    });
  });

  it("uses the one seed for both layout and detail", () => {
    expect(tectonicParamsOf({ ...INITIAL_TECTONIC_FORM, seedText: "7" })).toEqual({
      ...INITIAL_TECTONIC_FORM.params,
      layout_seed: 7,
      detail_seed: 7,
    });
    expect(tectonicParamsOf({ ...INITIAL_TECTONIC_FORM, seedText: "x" })).toBeNull();
  });

  it("accepts only whole numbers that survive JSON", () => {
    expect(parseSeed(" 42 ")).toBe(42);
    for (const text of ["", "-1", "1.5", "1e3", "abc", "9007199254740993"]) {
      expect(parseSeed(text)).toBeNull();
    }
  });
});
