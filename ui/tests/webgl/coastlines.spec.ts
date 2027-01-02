import { expect, test } from "@playwright/test";

import { capture } from "../helpers/capture";

for (const fallback of [false, true]) {
  test(`coastlines follow sea-level crossings with ${fallback ? "manual" : "default"} filtering`, async ({
    page,
  }) => {
    await page.goto("/?skipWelcome=1");
    const result = await page.evaluate(async (manual) => {
      // Load the real renderer through the Vite dev server, independent of the current world.
      const rendererUrl = "/src/webgl/MapRenderer.ts";
      const { MapRenderer }: typeof import("../../src/webgl/MapRenderer") = await import(
        rendererUrl
      );
      const canvas = document.createElement("canvas");
      const w = 384;
      const h = 192;
      canvas.width = w;
      canvas.height = h;
      canvas.id = "coast-test";
      canvas.style.cssText = "position:fixed;inset:0;z-index:999";
      document.body.append(canvas);
      if (manual) {
        const context = canvas.getContext("webgl2", { preserveDrawingBuffer: true });
        if (!context) throw new Error("Missing WebGL2");
        const original = context.getExtension.bind(context);
        Object.defineProperty(context, "getExtension", {
          value: (name: string) => (name === "OES_texture_float_linear" ? null : original(name)),
        });
      }
      const renderer = new MapRenderer(canvas, { preserveDrawingBuffer: true });
      try {
        const gl = canvas.getContext("webgl2");
        if (!gl) throw new Error("Missing WebGL2");
        const field = new Float32Array(2 * w * 2 * h);
        // Zoom 1.03 cancels the camera padding, aligning the seam with the viewport edge.
        const draw = (coastlines: boolean, zoom = 1.03) => {
          renderer.render(
            "2d",
            w,
            h,
            { centerLon: 0, centerLat: 0, zoom },
            { yaw: 0, pitch: 0, distance: 3 },
            {
              coastlines,
              hillshade: false,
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
          const rgba = new Uint8Array(w * h * 4);
          gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
          return rgba;
        };
        function upload() {
          renderer.setElevation(new Uint8Array(field.buffer), w * 2, h * 2);
        }
        function differences(zoom: number) {
          const off = draw(false, zoom);
          const on = draw(true, zoom);
          return on.reduce((n, v, i) => n + Number(Math.abs(v - Number(off[i])) > 1), 0);
        }
        const rgbaAt = (rgba: Uint8Array, i: number) => Array.from(rgba.subarray(i, i + 4));
        const close = (a: number[], b: number[], tol = 1) =>
          a.every((v, i) => Math.abs(v - Number(b[i])) <= tol);
        // A steep undersea shelf, a flat zero-metre plain, then a diagonal shore.
        for (let i = 0; i < field.length; i++) {
          field[i] = i % (2 * w) < w + 2 ? -10 : -900;
        }
        upload();
        const shelf = differences(1.03);
        const zoomedOut = differences(0.85);
        field.fill(0);
        upload();
        const plain = differences(1.03);
        for (let i = 0; i < field.length; i++) {
          const x = ((i % (2 * w)) + 0.5) / 2;
          const y = (Math.floor(i / (2 * w)) + 0.5) / 2;
          field[i] = Math.max(-900, Math.min(300, (x - w / 2 - 0.25 * (y - h / 2)) * 80));
        }
        upload();
        const fill = draw(false);
        const ink = draw(true);
        const blue = (x: number, y: number) => 4 * (y * w + x) + 2;
        const edge = blue(w / 2, h / 2 - 1);
        const land = blue(w / 2 + 2, h / 2 - 1);
        const sea = blue(w / 2 - 2, h / 2 - 1);
        const pixels = (rgba: Uint8Array) => new DataView(rgba.buffer);

        // Zoom in on a cliff. The first ocean texel's nearest class is zero,
        // but interpolated terrain just west of the cell boundary is still land.
        for (let i = 0; i < field.length; i++) field[i] = i % (2 * w) < w ? -1 : 900;
        upload();
        const lutUrl = "/src/webgl/luts.ts";
        const { buildLayerLut }: typeof import("../../src/webgl/luts") = await import(lutUrl);
        const ids = Uint8Array.from(field, (m) => (m >= 0 ? 1 : 0));
        renderer.setDataLayer(ids, w * 2, h * 2, buildLayerLut("biome", false));
        const biome = draw(false, 8.24);
        const near = rgbaAt(biome, blue(w / 2 - 1, 50) - 2);
        const inland = rgbaAt(biome, blue(w / 2 + 5, 50) - 2);
        const ocean = rgbaAt(biome, blue(w / 2 - 5, 50) - 2);
        const error = gl.getError();
        return {
          error,
          shelf,
          zoomedOut,
          plain,
          stroke: pixels(ink).getUint8(edge) < pixels(fill).getUint8(edge),
          blended:
            pixels(fill).getUint8(land) < pixels(fill).getUint8(edge) &&
            pixels(fill).getUint8(edge) < pixels(fill).getUint8(sea),
          wrap: pixels(ink).getUint8(blue(0, 50)) < pixels(fill).getUint8(blue(0, 50)),
          aligned: close(near, inland) && !close(inland, ocean),
        };
      } finally {
        renderer.dispose();
      }
    }, fallback);
    await capture(page.locator("#coast-test"), fallback ? "cliff-manual" : "cliff");
    expect(result).toEqual({
      error: 0,
      shelf: 0,
      zoomedOut: 0,
      plain: 0,
      stroke: true,
      blended: true,
      wrap: true,
      aligned: true,
    });
  });
}
