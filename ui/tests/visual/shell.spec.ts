import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

async function countCanvasNonBgPixels(canvas: ReturnType<import("@playwright/test").Page["getByTestId"]>): Promise<number> {
  return canvas.evaluate((el: HTMLCanvasElement) => {
    const gl = el.getContext("webgl2");
    if (!gl || el.width === 0 || el.height === 0) return 0;
    const w = el.width;
    const h = el.height;
    const buf = new Uint8Array(w * h * 4);
    gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, buf);
    let count = 0;
    // Sample every 4th pixel for speed; count pixels brighter than dark backdrop
    for (let i = 0; i < buf.length; i += 16) {
      const r = buf[i] ?? 0;
      const g = buf[i + 1] ?? 0;
      const b = buf[i + 2] ?? 0;
      if (r > 18 || g > 24 || b > 34) {
        count++;
      }
    }
    return count;
  });
}

test.describe("Phase 2.2 WebGL2 2D Seamless-Wrap + 3D Globe", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("renders 2D hillshaded elevation + isolines, simulated biomes + rivers + lakes + streamlines + pan wrap, and 3D globe", async ({
    page,
  }) => {
    await page.goto("/");

    await expect(page.getByTestId("runtime-badge")).toHaveText("HTTP Dev Bridge");
    await expect(page.getByTestId("world-meta-badge")).toContainText("1024×512 edit");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();
    await expect(canvas).toHaveAttribute("data-view-mode", "2d");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");

    // Verify real WebGL2 frame rendered non-blank pixels
    const initialLit = await countCanvasNonBgPixels(canvas);
    expect(initialLit).toBeGreaterThan(5_000);

    // Enable elevation isolines on 2D hillshaded elevation
    await page.getByTestId("overlay-btn-isolines").click();
    await expect(page.getByTestId("overlay-btn-isolines")).toHaveClass(/text-emerald-300/);
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "01_webgl2_2d_elevation_isolines.png"),
      animations: "disabled",
    });

    // Run full 5-stage climate + hydrology simulation over HTTP dev bridge
    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("sim-summary")).toBeVisible({ timeout: 30_000 });
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    // Turn off isolines, turn on ocean gyres alongside lakes & rivers
    await page.getByTestId("overlay-btn-isolines").click();
    await page.getByTestId("overlay-btn-oceanCurrents").click();
    await expect(page.getByTestId("overlay-btn-oceanCurrents")).toHaveClass(/text-emerald-300/);

    // Click near center to pin and inspect a cell
    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.45);
    }
    await expect(page.getByTestId("cell-inspector")).toContainText("Köppen:");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "02_webgl2_2d_biomes_rivers_gyres.png"),
      animations: "disabled",
    });

    // Zoom in and pan horizontally to verify seamless wrap-around
    await page.getByTestId("zoom-in-btn").click();
    if (box) {
      await page.mouse.move(box.x + box.width * 0.65, box.y + box.height * 0.5);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * 0.25, box.y + box.height * 0.5, { steps: 8 });
      await page.mouse.up();
    }
    const pannedLon = Number(await canvas.getAttribute("data-camera-lon"));
    expect(Math.abs(pannedLon)).toBeGreaterThan(20);

    // Switch to Temperature + Wind Streamlines (July)
    await page.getByTestId("reset-view-btn").click();
    await page.getByTestId("overlay-btn-oceanCurrents").click();
    await page.getByTestId("overlay-btn-winds").click();
    await page.getByTestId("layer-btn-temperature").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "temperature");
    await page.getByTestId("month-btn-6").click();
    await expect(page.getByTestId("month-btn-6")).toHaveClass(/text-sky-300/);

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "03_webgl2_2d_temp_winds_jul.png"),
      animations: "disabled",
    });

    // Toggle to 3D Globe sharing the exact same GPU textures (Biomes + Lakes + Rivers + Gyres)
    await page.getByTestId("overlay-btn-winds").click();
    await page.getByTestId("overlay-btn-oceanCurrents").click();
    await page.getByTestId("layer-btn-biome").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    await page.getByTestId("view-mode-3d").click();
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");

    const globeLit = await countCanvasNonBgPixels(canvas);
    expect(globeLit).toBeGreaterThan(3_000);

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "04_webgl2_3d_globe_biomes_rivers.png"),
      animations: "disabled",
    });
  });
});
