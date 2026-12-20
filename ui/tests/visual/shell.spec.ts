import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

test.describe("Phase 2.1 Editor Shell + Binary IPC", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("renders live elevation, runs real climate simulation, switches layers, and inspects cells", async ({
    page,
  }) => {
    await page.goto("/");

    // Wait for initial world metadata and binary elevation canvas to load
    await expect(page.getByTestId("runtime-badge")).toHaveText("HTTP Dev Bridge");
    await expect(page.getByTestId("world-meta-badge")).toContainText("1024×512 edit");
    const canvas = page.getByTestId("map-preview-canvas");
    await expect(canvas).toBeVisible();

    // Verify canvas actually received non-blank pixels from Rust binary IPC
    const nonZeroPixels = await canvas.evaluate((el: HTMLCanvasElement) => {
      const ctx = el.getContext("2d");
      if (!ctx || el.width === 0 || el.height === 0) return 0;
      const data = ctx.getImageData(0, 0, el.width, el.height).data;
      let count = 0;
      for (let i = 0; i < data.length; i += 4) {
        if ((data[i] ?? 0) > 0 || (data[i + 1] ?? 0) > 0 || (data[i + 2] ?? 0) > 0) {
          count++;
        }
      }
      return count;
    });
    expect(nonZeroPixels).toBeGreaterThan(100_000);

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "01_initial_elevation.png"),
      animations: "disabled",
      fullPage: false,
    });

    // Trigger real climate + hydrology simulation through the HTTP Dev Bridge
    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("sim-summary")).toBeVisible({ timeout: 30_000 });
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    // Click near the center of the canvas to inspect a cell
    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.45);
    }
    await expect(page.getByTestId("cell-inspector")).toContainText("Köppen:");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "02_simulated_biomes.png"),
      animations: "disabled",
      fullPage: false,
    });

    // Switch to Temperature layer (downscaled monthly/annual f32 binary)
    await page.getByTestId("layer-btn-temperature").click();
    await expect(page.getByTestId("layer-btn-temperature")).toHaveClass(/text-sky-300/);
    await expect(canvas).toHaveAttribute("data-rendered-layer", "temperature");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "03_temperature_layer.png"),
      animations: "disabled",
      fullPage: false,
    });
  });
});
