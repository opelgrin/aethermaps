import { expect, test } from "@playwright/test";

for (const manual of [false, true]) {
  test(`relief and continuous fields follow the pixel footprint (${manual ? "manual" : "default"})`, async ({
    page,
  }) => {
    await page.goto("/?skipWelcome=1");
    const result = await page.evaluate(async (fallback) => {
      const rendererUrl = "/src/webgl/MapRenderer.ts";
      const lutUrl = "/src/webgl/luts.ts";
      const { MapRenderer }: typeof import("../../src/webgl/MapRenderer") = await import(
        rendererUrl
      );
      const { buildLayerLut }: typeof import("../../src/webgl/luts") = await import(lutUrl);
      const canvas = document.createElement("canvas");
      const w = 128,
        h = 64;
      canvas.width = w;
      canvas.height = h;
      const gl = canvas.getContext("webgl2", { preserveDrawingBuffer: true });
      if (!gl) throw new Error("Missing WebGL2");
      if (fallback) {
        const original = gl.getExtension.bind(gl);
        Object.defineProperty(gl, "getExtension", {
          value: (name: string) => (name === "OES_texture_float_linear" ? null : original(name)),
        });
      }
      const renderer = new MapRenderer(canvas, { preserveDrawingBuffer: true });
      // Four terrain cells per pixel at world scale. Offset by one source
      // texel so a single bilinear sample aliases the stripes to a solid band.
      const width = w * 4,
        height = h * 4;
      const stripes = Float32Array.from({ length: width * height }, (_, i) => (i % 4 < 2 ? -1 : 1));
      const terrain = stripes.map((v) => 2500 + 2000 * v);
      renderer.setElevation(new Uint8Array(terrain.buffer), width, height);
      const draw = (zoom: number, hillshade: boolean, shift = 0) => {
        renderer.render(
          "2d",
          w,
          h,
          { centerLon: (shift * 360) / width, centerLat: 0, zoom: zoom * 1.03 },
          { yaw: 0, pitch: 0, distance: 3 },
          {
            hillshade,
            coastlines: false,
            graticule: false,
            plateBoundaries: false,
            lakes: false,
            rivers: false,
            winds: false,
            oceanCurrents: false,
            isolines: false,
            borders: false,
            routes: false,
            cities: false,
            labels: false,
          },
        );
        const rgba = new Uint8Array(4 * 16);
        gl.readPixels(w / 2, h / 2, 16, 1, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
        return rgba;
      };
      const difference = (a: Uint8Array, b: Uint8Array) =>
        a.reduce((max, v, i) => Math.max(max, Math.abs(v - Number(b[i]))), 0);
      const heightAlias = difference(draw(1, false, 1), draw(1, false, -1));
      const heightDetail = difference(draw(4, false, 1), draw(4, false, -1));

      // Keep the fill constant so only the hillshade changes.
      renderer.setDataLayer(new Uint8Array([1]), 1, 1, buildLayerLut("biome", false));
      const reliefAlias = difference(draw(1, true), draw(1, true, 2));
      const reliefDetail = difference(draw(4, true), draw(4, true, 2));

      // A broad slope should retain its shading as the difference baseline grows.
      const slope = terrain.map(
        (_, i) => 5000 + 300 * Math.max(-12, Math.min(12, (i % width) - width / 2)),
      );
      renderer.setElevation(new Uint8Array(slope.buffer), width, height);
      const coarse = draw(1, true);
      const fine = draw(4, true);
      const slopeDrift = difference(coarse.slice(0, 4), fine.slice(0, 4));
      const slopeContrast = difference(fine.slice(0, 4), draw(4, false).slice(0, 4));

      // The climate texture has half the terrain resolution and its own LOD.
      const temp = Float32Array.from({ length: (width * height) / 4 }, (_, i) =>
        i % 2 ? 35 : -25,
      );
      renderer.setDataLayer(
        new Uint8Array(temp.buffer),
        width / 2,
        height / 2,
        buildLayerLut("temperature", false),
      );
      const climateAlias = difference(draw(1, false, 1), draw(1, false, -1));
      const climateDetail = difference(draw(2, false), draw(2, false, 2));
      const error = gl.getError();
      renderer.dispose();
      return {
        heightAlias,
        heightDetail,
        reliefAlias,
        reliefDetail,
        climateAlias,
        climateDetail,
        slopeDrift,
        slopeContrast,
        error,
      };
    }, manual);
    expect(result.error).toBe(0);
    expect(result.slopeDrift).toBeLessThanOrEqual(1);
    expect(result.slopeContrast).toBeGreaterThan(1);
    for (const [alias, detail] of [
      [result.heightAlias, result.heightDetail],
      [result.reliefAlias, result.reliefDetail],
      [result.climateAlias, result.climateDetail],
    ] as const) {
      expect(alias).toBeLessThanOrEqual(1);
      expect(detail, JSON.stringify(result)).toBeGreaterThan(1);
    }
  });
}
