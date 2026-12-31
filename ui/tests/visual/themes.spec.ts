import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

async function readThemeMetrics(page: import("@playwright/test").Page) {
  return page.evaluate(() => {
    const html = document.documentElement;
    const header = document.querySelector("header");
    return {
      dataTheme: html.getAttribute("data-theme"),
      colorScheme: getComputedStyle(html).colorScheme,
      headerBg: header ? getComputedStyle(header).backgroundColor : "",
      bodyBg: getComputedStyle(document.body).backgroundColor,
      bodyInk: getComputedStyle(document.body).color,
    };
  });
}

test.describe("Phase 3.2 Cartographic Dual Themes & Key Editor States", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("follows OS light preference and falls back to dark without override", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?glReadback=1");
    await expect(page.getByTestId("welcome-modal")).toBeVisible();
    const dark = await readThemeMetrics(page);
    expect(dark.colorScheme).toBe("dark");
    expect(dark.dataTheme).toBeNull();
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_01_welcome_dark.png"),
      animations: "disabled",
    });

    await page.emulateMedia({ colorScheme: "light" });
    await page.waitForTimeout(100);
    const light = await readThemeMetrics(page);
    expect(light.colorScheme).toBe("light");
    expect(light.headerBg).not.toBe(dark.headerBg);
    expect(light.bodyBg).not.toBe(dark.bodyBg);
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_02_welcome_light.png"),
      animations: "disabled",
    });
  });

  test("captures simulated world, overlays, climograph, layers, sculpting, and 3D globe in both themes", async ({
    page,
  }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?glReadback=1");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();

    // Explicitly launch & auto-simulate N–S Cordillera so this spec is isolated from prior tests
    await expect(page.getByTestId("welcome-modal")).toBeVisible();
    await page.getByTestId("welcome-new-project").click();
    await page.getByTestId("new-world-tab-procedural").click();
    await page.getByTestId("archetype-cordillera").click();
    await page.getByTestId("auto-simulate-checkbox").check();
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("timeline-bar")).toBeVisible({ timeout: 30_000 });
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    // Switch to July and enable Wind Flow overlay for rich cartographic view
    await page.getByTestId("month-btn-6").click();
    await page.getByTestId("map-legend").click();
    await expect(page.getByTestId("layers-popover")).toBeVisible();
    await page.getByTestId("overlay-btn-winds").click();
    await page.getByTestId("overlay-btn-oceanCurrents").click();
    await page.keyboard.press("Escape");

    // Click the cordillera continent interior to open the Walter-Lieth climograph
    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      await page.mouse.click(box.x + box.width * 0.48, box.y + box.height * 0.48);
    }
    await expect(page.getByTestId("cell-climograph")).toBeVisible();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_03_2d_overlays_climograph_dark.png"),
      animations: "disabled",
    });

    // Toggle to Light theme ("Atlas Plate") and verify persistence + contrast shift
    await page.keyboard.press("Control+,");
    await page.getByRole("tab", { name: "Appearance" }).click();
    await page.getByText("Light", { exact: true }).click();
    await page.getByRole("button", { name: "Done" }).click();
    const lightMetrics = await readThemeMetrics(page);
    expect(lightMetrics.dataTheme).toBe("light");
    expect(lightMetrics.colorScheme).toBe("light");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_04_2d_overlays_climograph_light.png"),
      animations: "disabled",
    });

    // Light theme: Layers & Overlays popover + Planet tab
    await page.getByTestId("tab-planet").click();
    await page.getByTestId("map-legend").click();
    await expect(page.getByTestId("layers-popover")).toBeVisible();
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_05_layers_planet_light.png"),
      animations: "disabled",
    });
    await page.keyboard.press("Escape");

    // Light theme: Sculpting brush bar + temperature layer (verifies engraved gradient legend collar)
    await page.getByTestId("map-legend").click();
    await page.getByTestId("layer-btn-temperature").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "temperature");
    await page.keyboard.press("Escape");
    await page.keyboard.press("6");
    await expect(page.getByTestId("brush-options-bar")).toBeVisible();
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_06_brush_temp_light.png"),
      animations: "disabled",
    });
    await page.keyboard.press("v");

    // 3D Globe view in Light chrome + Atlas Plate rag-paper backdrop
    await page.getByTestId("map-legend").click();
    await page.getByTestId("layer-btn-biome").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");
    await page.keyboard.press("Escape");
    await page.getByTestId("view-mode-3d").click();
    await expect(canvas).toBeVisible();
    await page.getByTestId("tab-inspector").click();
    await page.waitForTimeout(200);
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_07_3d_globe_light.png"),
      animations: "disabled",
    });

    // 3D Globe view toggled back to Dark chrome ("Obsidian Slate")
    await page.keyboard.press("Control+,");
    await page.getByRole("tab", { name: "Appearance" }).click();
    await page.getByText("Dark", { exact: true }).click();
    await page.getByRole("button", { name: "Done" }).click();
    const darkMetrics = await readThemeMetrics(page);
    expect(darkMetrics.dataTheme).toBe("dark");
    await page.waitForTimeout(100);
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "theme_08_3d_globe_dark.png"),
      animations: "disabled",
    });

    // Reload and confirm manual dark override persisted even when OS is light
    await page.emulateMedia({ colorScheme: "light" });
    await page.reload();
    const persisted = await readThemeMetrics(page);
    expect(persisted.dataTheme).toBe("dark");
    expect(persisted.colorScheme).toBe("dark");
  });
});
