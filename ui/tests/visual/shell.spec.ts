import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);
const EARTH_FIXTURE_PNG = path.resolve(
  import.meta.dirname,
  "../../../fixtures/earth_elevation_512x256.png",
);

async function countCanvasNonBgPixels(
  canvas: ReturnType<import("@playwright/test").Page["getByTestId"]>,
): Promise<number> {
  return canvas.evaluate((el: HTMLCanvasElement) => {
    const gl = el.getContext("webgl2");
    if (!gl || el.width === 0 || el.height === 0) return 0;
    const w = el.width;
    const h = el.height;
    const buf = new Uint8Array(w * h * 4);
    gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, buf);
    let count = 0;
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

test.describe("Phase 2.3 Terrain Sculpting, Undo/Redo, New World & PNG Import", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("sculpts terrain with live dirty-rect brushes, tests undo/redo, imports 16-bit PNG heightmap, and simulates", async ({
    page,
  }) => {
    await page.goto("/");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    expect(await countCanvasNonBgPixels(canvas)).toBeGreaterThan(5_000);

    // 1. Open New World modal -> Blank Ocean -> Create
    await page.getByTestId("new-world-btn").click();
    await expect(page.getByTestId("new-world-modal")).toBeVisible();
    await page.getByTestId("new-world-tab-blank").click();
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("new-world-modal")).toHaveCount(0);
    await expect(page.getByTestId("world-meta-badge")).toContainText("Blank Ocean");
    await expect(page.getByTestId("undo-btn")).toBeDisabled();

    // 2. Sculpt a custom continent + mountain ridge directly on the Blank Ocean using real Rust brushes!
    await page.keyboard.press("1"); // Raise brush
    await page.keyboard.press("]"); // Enlarge radius (~440 km)
    await page.keyboard.press("]"); // (~550 km)
    await page.keyboard.press("]"); // (~690 km)
    await page.keyboard.press("]"); // (~860 km)
    await expect(page.getByTestId("brush-options-bar")).toBeVisible();

    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      // Paint several passes to raise land above sea level (-2500m -> land)
      for (let pass = 0; pass < 7; pass++) {
        await page.mouse.move(box.x + box.width * 0.45, box.y + box.height * 0.48);
        await page.mouse.down();
        await page.mouse.move(box.x + box.width * 0.56, box.y + box.height * 0.48, { steps: 10 });
        await page.mouse.up();
      }
      // Stamp a Mountain Ridge down the center
      await page.keyboard.press("6");
      for (let pass = 0; pass < 3; pass++) {
        await page.mouse.move(box.x + box.width * 0.50, box.y + box.height * 0.42);
        await page.mouse.down();
        await page.mouse.move(box.x + box.width * 0.50, box.y + box.height * 0.55, { steps: 8 });
        await page.mouse.up();
      }
    }

    await expect(page.getByTestId("undo-btn")).toBeEnabled();
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "sculpt_01_custom_continent.png"),
      animations: "disabled",
    });

    // Verify Undo & Redo toggle cleanly
    await page.getByTestId("undo-btn").click();
    await expect(page.getByTestId("redo-btn")).toBeEnabled();
    await page.getByTestId("redo-btn").click();
    await expect(page.getByTestId("redo-btn")).toBeDisabled();

    // 3. Simulate real climate & hydrology on our freshly sculpted continent!
    await page.keyboard.press("v");
    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("timeline-bar")).toBeVisible({ timeout: 30_000 });
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    if (box) {
      await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.48);
    }
    await expect(page.getByTestId("cell-climograph")).toBeVisible();
    await expect(page.getByTestId("inspector-period-bar")).toBeVisible();

    // Verify persistent Annual <-> Month toggle & steppers (and last-month memory)
    await page.getByTestId("climograph-month-6").click(); // Jul
    await expect(page.getByTestId("inspector-selected-month")).toBeVisible();
    await expect(page.getByTestId("inspector-month-label")).toHaveText("Jul");
    await page.getByTestId("inspector-period-annual").click();
    await expect(page.getByTestId("inspector-selected-month")).toHaveCount(0);
    await expect(page.getByTestId("inspector-period-bar")).toBeVisible();
    await page.getByTestId("inspector-period-month").click();
    await expect(page.getByTestId("inspector-selected-month")).toBeVisible();
    await expect(page.getByTestId("inspector-month-label")).toHaveText("Jul");
    await page.getByTestId("inspector-month-next").click();
    await expect(page.getByTestId("inspector-month-label")).toHaveText("Aug");

    // Verify resizable right panel drag handle + double-click reset
    const rightPanel = page.getByTestId("right-panel");
    const initialRightBox = await rightPanel.boundingBox();
    expect(initialRightBox).not.toBeNull();
    const rightHandle = page.getByTestId("resize-right-panel");
    const handleBox = await rightHandle.boundingBox();
    expect(handleBox).not.toBeNull();
    if (initialRightBox && handleBox) {
      const hx = handleBox.x + handleBox.width / 2;
      const hy = handleBox.y + handleBox.height / 2;
      await page.mouse.move(hx, hy);
      await page.mouse.down();
      await page.mouse.move(hx - 80, hy, { steps: 6 });
      await page.mouse.up();
      const widenedBox = await rightPanel.boundingBox();
      expect(widenedBox).not.toBeNull();
      expect((widenedBox?.width ?? 0) - initialRightBox.width).toBeGreaterThan(60);
    }

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "sculpt_02_simulated_custom_world.png"),
      animations: "disabled",
    });

    if (initialRightBox) {
      await rightHandle.dblclick();
      const resetBox = await rightPanel.boundingBox();
      expect(Math.abs((resetBox?.width ?? 0) - initialRightBox.width)).toBeLessThan(3);
    }

    // 4. Import a real 16-bit PNG heightmap (`fixtures/earth_elevation_512x256.png`) via New World modal!
    await page.getByTestId("new-world-btn").click();
    await page.getByTestId("new-world-tab-import").click();
    await page.getByTestId("heightmap-file-input").setInputFiles(EARTH_FIXTURE_PNG);
    await expect(page.getByTestId("heightmap-preview-canvas")).toBeVisible();
    // Uncheck auto-bathymetry since Earth fixture already has full ocean bathymetry
    await page.getByTestId("auto-bathymetry-checkbox").uncheck();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "sculpt_03_import_modal_preview.png"),
      animations: "disabled",
    });

    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("new-world-modal")).toHaveCount(0);
    await expect(page.getByTestId("world-meta-badge")).toContainText("earth_elevation_512x256");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "sculpt_04_imported_earth_heightmap.png"),
      animations: "disabled",
    });
  });
});
