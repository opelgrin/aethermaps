import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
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

test.describe("Floating Studio Shell + Climograph & Monthly Inspector", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("renders Floating layout, climograph + monthly detail synced with timeline, brush bar, Zen mode, and 3D Globe", async ({
    page,
  }) => {
    await page.goto("/");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    expect(await countCanvasNonBgPixels(canvas)).toBeGreaterThan(5_000);

    // Run real climate + hydrology simulation
    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("timeline-bar")).toBeVisible({ timeout: 30_000 });
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    // Enable ocean gyres and click a coastal/rainy land point on the eastern slope to see rich climograph bars
    await page.getByTestId("overlay-btn-oceanCurrents").click();
    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      await page.mouse.click(box.x + box.width * 0.61, box.y + box.height * 0.56);
    }
    await expect(page.getByTestId("cell-inspector")).toContainText("Köppen:");
    await expect(page.getByTestId("cell-climograph")).toBeVisible();

    // 1. Annual view with Climograph
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "studio_01_annual_climograph.png"),
      animations: "disabled",
    });

    // 2. Click July bar directly inside the Climograph -> syncs timeline + shows Jul Detail card + switches Temperature to July
    await page.getByTestId("layer-btn-temperature").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "temperature");
    await page.getByTestId("climograph-month-6").click();
    await expect(page.getByTestId("inspector-selected-month")).toContainText("Jul Detail");
    await expect(page.getByTestId("month-btn-6")).toHaveClass(/text-sky-300/);

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "studio_02_jul_monthly_detail.png"),
      animations: "disabled",
    });

    // 3. Brush mode (`6` Mountain Ridge) + Zen mode (`Tab`)
    await page.getByTestId("layer-btn-biome").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");
    await page.keyboard.press("6");
    await expect(page.getByTestId("brush-options-bar")).toBeVisible();
    await page.keyboard.press("Tab");
    await expect(page.getByTestId("left-panel")).toHaveCount(0);
    await expect(page.getByTestId("right-panel")).toHaveCount(0);
    if (box) {
      await page.mouse.move(box.x + box.width * 0.52, box.y + box.height * 0.45);
    }
    await expect(page.getByTestId("brush-reticle")).toBeVisible();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "studio_03_zen_brushing.png"),
      animations: "disabled",
    });

    // 4. Restore panels + 3D Globe (`G`)
    await page.keyboard.press("Tab");
    await page.keyboard.press("v");
    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");
    expect(await countCanvasNonBgPixels(canvas)).toBeGreaterThan(3_000);

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "studio_04_floating_3d_globe.png"),
      animations: "disabled",
    });
  });
});
