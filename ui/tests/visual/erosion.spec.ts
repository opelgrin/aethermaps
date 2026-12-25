import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

test.describe("Hydraulic & Thermal Erosion (Global Pass & Brush)", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("runs global erosion, verifies single-step undo, climate-weighted pass, and erode brush modes", async ({
    page,
  }) => {
    await page.goto("/?skipWelcome=1&glReadback=1");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");

    // 1. Open Global Erosion popover via `E` hotkey
    await page.keyboard.press("e");
    await expect(page.getByTestId("erosion-popover")).toBeVisible();
    await expect(page.getByTestId("erosion-weather-toggle")).toBeDisabled();

    // Select Alpine preset and apply global erosion (uniform weather before first sim)
    await page.getByTestId("erosion-preset-alpine").click();
    await page.getByTestId("run-erosion-btn").click();
    await expect(page.getByTestId("erosion-summary")).toBeVisible({ timeout: 20_000 });
    await expect(page.getByTestId("erosion-summary")).toContainText("Uniform weather");
    await expect(page.getByTestId("undo-btn")).toBeEnabled();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "erosion_01_popover_after_run.png"),
      animations: "disabled",
    });

    // Single Undo restores pre-erosion state
    await page.getByTestId("undo-btn").click();
    await expect(page.getByTestId("redo-btn")).toBeEnabled();
    await page.getByTestId("redo-btn").click();
    await expect(page.getByTestId("redo-btn")).toBeDisabled();

    // 2. Close popover, select Erode brush (`7`), cycle modes, and paint over the cordillera
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("erosion-popover")).toHaveCount(0);

    await page.keyboard.press("7");
    await expect(page.getByTestId("brush-options-bar")).toBeVisible();
    await expect(page.getByTestId("erosion-brush-mode")).toBeVisible();

    await page.getByTestId("erosion-mode-hydraulic").click();
    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      // Paint across both the mountain spine and the western coastline to verify zero dark shore slabs.
      await page.mouse.move(box.x + box.width * 0.48, box.y + box.height * 0.45);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * 0.35, box.y + box.height * 0.55, { steps: 10 });
      await page.mouse.up();
    }

    await page.getByTestId("erosion-mode-thermal").click();
    if (box) {
      await page.mouse.move(box.x + box.width * 0.62, box.y + box.height * 0.48);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * 0.65, box.y + box.height * 0.54, { steps: 6 });
      await page.mouse.up();
    }
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "erosion_02_erode_brush.png"),
      animations: "disabled",
    });

    // 3. Simulate climate, then run a climate-weighted erosion pass and verify Re-simulate button
    await page.keyboard.press("v");
    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("timeline-bar")).toBeVisible({ timeout: 30_000 });

    await page.getByTestId("toggle-erosion-btn").click();
    await expect(page.getByTestId("erosion-popover")).toBeVisible();
    await expect(page.getByTestId("erosion-weather-toggle")).toBeEnabled();
    await expect(page.getByTestId("erosion-weather-toggle")).toBeChecked();

    await page.getByTestId("erosion-preset-subtle").click();
    await page.getByTestId("run-erosion-btn").click();
    await expect(page.getByTestId("erosion-summary")).toContainText("Simulated weather", {
      timeout: 20_000,
    });
    await expect(page.getByTestId("erosion-resimulate-btn")).toBeVisible();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "erosion_03_climate_weighted.png"),
      animations: "disabled",
    });
  });
});
