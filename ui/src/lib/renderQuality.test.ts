import { describe, expect, it } from "vitest";
import { mapResolution, type RenderQuality } from "./renderQuality";

const caps = { maxCanvasSize: 8192, maxTextureSize: 8192, floatLinearSupported: true };
const viewport = { width: 1000, height: 500, dpr: 1 };

describe("map backing resolution", () => {
  it.each<[RenderQuality, number]>([
    ["auto", 2],
    ["performance", 1],
    ["balanced", 1.5],
    ["high", 2],
  ])("uses the %s target and drops only extra samples while active", (quality, scale) => {
    const prefs = { quality, adaptive: true };
    const idle = mapResolution(viewport, caps, prefs, false);
    expect(idle).toEqual({ width: 1000 * scale, height: 500 * scale, supersampling: scale });
    expect(mapResolution(viewport, caps, prefs, true).width).toBe(1000);
    expect(mapResolution(viewport, caps, { quality, adaptive: false }, true)).toEqual(idle);
  });

  it("counts existing device pixels toward the quality target", () => {
    const high = { quality: "high", adaptive: true } as const;
    for (const dpr of [1.25, 1.5, 2, 3]) {
      const idle = mapResolution({ ...viewport, dpr }, caps, high, false);
      expect(idle.width).toBe(2000);
      expect(idle.supersampling).toBe(2 / Math.min(dpr, 2));
      expect(mapResolution({ ...viewport, dpr }, caps, high, true).width).toBe(
        1000 * Math.min(dpr, 2),
      );
    }
  });

  it("scales Auto to available filtering and limits oversized backing buffers proportionally", () => {
    const prefs = { quality: "auto", adaptive: true } as const;
    const slow = { ...caps, floatLinearSupported: false };
    expect(mapResolution(viewport, slow, prefs, false).width).toBe(1500);
    const small = mapResolution(viewport, { ...caps, maxCanvasSize: 1200 }, prefs, false);
    expect(small).toEqual({ width: 1200, height: 600, supersampling: 1.2 });
    const large = mapResolution({ width: 3840, height: 2160, dpr: 2 }, caps, prefs, false);
    expect(large.width).toBe(3840);
  });
});
