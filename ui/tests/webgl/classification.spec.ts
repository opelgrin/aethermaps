import { expect, test } from "@playwright/test";

test("cartographic boundaries round corners while preserving class centers, coast and wrap", async ({
  page,
}) => {
  await page.goto("/?skipWelcome=1");
  const results = await page.evaluate(async () => {
    const rendererUrl = "/src/webgl/MapRenderer.ts";
    const lutUrl = "/src/webgl/luts.ts";
    const { MapRenderer }: typeof import("../../src/webgl/MapRenderer") = await import(rendererUrl);
    const { buildLayerLut }: typeof import("../../src/webgl/luts") = await import(lutUrl);
    const canvas = document.createElement("canvas");
    const width = 8,
      height = 4,
      cell = 32;
    canvas.width = width * cell;
    canvas.height = height * cell;
    const renderer = new MapRenderer(canvas, { preserveDrawingBuffer: true });
    try {
      const gl = canvas.getContext("webgl2");
      if (!gl) throw new Error("Missing WebGL2");

      // An isolated class and a second one on the antimeridian. The last row is ocean.
      const ids = new Uint8Array(width * height).fill(1);
      ids[width + 4] = 14;
      ids[width] = 14;
      ids.fill(0, width * 3);
      const terrain = Float32Array.from(ids, (id) => (id === 0 ? -200 : 200));
      renderer.setElevation(new Uint8Array(terrain.buffer), width, height);
      const draw = (
        classification: "scientific" | "cartographic",
        centerLon = 0,
        interactive = false,
      ) => {
        renderer.render(
          "2d",
          canvas.width,
          canvas.height,
          { centerLon, centerLat: 0, zoom: 1.03 },
          { yaw: 0, pitch: 0, distance: 3 },
          {
            hillshade: false,
            coastlines: true,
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
          "dark",
          { classification, interactive },
        );
        const rgba = new Uint8Array(canvas.width * canvas.height * 4);
        gl.readPixels(0, 0, canvas.width, canvas.height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
        return (x: number, y: number): [number, number, number, number] => {
          const i = 4 * ((canvas.height - 1 - y) * canvas.width + x);
          return [
            rgba[i] ?? 0,
            rgba[i + 1] ?? 0,
            rgba[i + 2] ?? 0,
            rgba[i + 3] ?? 0,
          ];
        };
      };
      const close = (
        a: [number, number, number, number],
        b: [number, number, number, number],
        tol = 1,
      ) => a.every((v, i) => Math.abs(v - Number(b[i])) <= tol);
      const checks = (["biome", "koppen"] as const).map((layer) => {
        renderer.setDataLayer(ids, width, height, buildLayerLut(layer, false));
        const raw = draw("scientific");
        const smooth = draw("cartographic");
        const wrapped = draw("cartographic", 180);
        const preview = draw("cartographic", 0, true);
        const previewWrapped = draw("cartographic", 180, true);
        const settled = draw("cartographic");
        const restored = draw("scientific");
        const center = 4 * cell + cell / 2;
        const row = cell + cell / 2;
        const inside = raw(center, row);
        const outside = raw(2 * cell, row);
        return {
          error: gl.getError(),
          distinct: !close(inside, outside),
          originalCorner: close(raw(4 * cell, cell), inside),
          roundedCorner: close(smooth(4 * cell, cell), outside),
          classCenter: close(smooth(center, row), inside),
          previewCenter: close(preview(center, row), inside),
          previewCorner: close(preview(4 * cell, cell), outside),
          previewWrap: Array.from({ length: cell }, (_, i) => i - cell / 2).every((dx) =>
            close(preview((canvas.width + dx) % canvas.width, row), previewWrapped(4 * cell + dx, row)),
          ),
          simplified: Array.from({ length: cell }, (_, i) => 4 * cell + i).some(
            (x) => !close(preview(x, row), smooth(x, row)),
          ),
          settles: Array.from({ length: cell }, (_, i) => 4 * cell + i).every((x) =>
            close(settled(x, row), smooth(x, row)),
          ),
          restored: close(restored(4 * cell, cell), inside),
          wrap: Array.from({ length: cell }, (_, i) => i - cell / 2).every((dx) =>
            close(smooth((canvas.width + dx) % canvas.width, row), wrapped(4 * cell + dx, row)),
          ),
          coast: [3 * cell - 2, 3 * cell - 1, 3 * cell, 3 * cell + 2].every((y) =>
            close(smooth(center, y), raw(center, y)),
          ),
        };
      });
      return checks;
    } finally {
      renderer.dispose();
    }
  });
  for (const result of results) {
    expect(result).toEqual({
      error: 0,
      distinct: true,
      originalCorner: true,
      roundedCorner: true,
      classCenter: true,
      previewCenter: true,
      previewCorner: true,
      previewWrap: true,
      simplified: true,
      settles: true,
      restored: true,
      wrap: true,
      coast: true,
    });
  }
});
