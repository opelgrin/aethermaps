import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

test.describe("Metric & Imperial Display Units", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("toggles all UI readouts, legend, climograph, brush bar, and presets between metric and imperial", async ({
    page,
  }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?glReadback=1");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();

    // Launch & simulate N–S Cordillera
    await expect(page.getByTestId("welcome-modal")).toBeVisible();
    await page.getByTestId("welcome-new-project").click();
    await page.getByTestId("new-world-tab-procedural").click();
    await page.getByTestId("archetype-cordillera").click();
    await page.getByTestId("auto-simulate-checkbox").check();
    // The shared dev server may still have the previous test’s simulated timeline.
    const created = page.waitForResponse("**/api/world/new");
    await page.getByTestId("create-world-submit-btn").click();
    // The response streams progress; it ends once the new world is in place.
    await (await created).finished();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome", { timeout: 30_000 });
    await expect(page.getByTestId("timeline-bar")).toBeVisible({ timeout: 30_000 });

    // Verify initial Zen/Panels state matches closed panels, then open on first click
    await expect(page.getByTestId("zen-mode-btn")).toHaveText("Panels");
    await page.getByTestId("zen-mode-btn").click();
    await expect(page.getByTestId("right-panel")).toBeVisible();
    await expect(page.getByTestId("zen-mode-btn")).toHaveText("Zen");
    await page.getByTestId("zen-mode-btn").click();
    await expect(page.getByTestId("right-panel")).toBeHidden();
    await expect(page.getByTestId("zen-mode-btn")).toHaveText("Panels");

    // Switch to temperature layer & click land interior for climograph
    await page.getByTestId("map-legend").click();
    await page.getByTestId("layer-btn-temperature").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "temperature");
    await page.keyboard.press("Escape");

    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      await page.mouse.click(box.x + box.width * 0.48, box.y + box.height * 0.48);
    }
    await expect(page.getByTestId("cell-climograph")).toBeVisible();

    // Verify metric baseline
    await expect(page.getByTestId("map-legend")).toContainText("-45 °C");
    await expect(page.getByTestId("map-legend")).toContainText("+42 °C");
    await expect(page.getByTestId("cell-climograph")).toContainText("Temp (°C)");
    await expect(page.getByTestId("cell-climograph")).toContainText("Precip (mm/mo)");

    // Select Set Altitude brush (3) so radius & target elevation show in the brush bar
    await page.keyboard.press("3");
    await expect(page.getByTestId("brush-options-bar")).toContainText("km");
    await expect(page.getByTestId("brush-options-bar")).toContainText(" m");

    await page.keyboard.press("Control+,");
    await page.getByText("Imperial", { exact: true }).click();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("map-legend")).toContainText("-49 °F");
    await expect(page.getByTestId("map-legend")).toContainText("+108 °F");
    await expect(page.getByTestId("cell-climograph")).toContainText("Temp (°F)");
    await expect(page.getByTestId("cell-climograph")).toContainText("Precip (in/mo)");
    await expect(page.getByTestId("brush-options-bar")).toContainText("mi");
    await expect(page.getByTestId("brush-options-bar")).toContainText(" ft");
    await expect(page.getByTestId("right-panel")).toContainText("°F");
    await expect(page.getByTestId("right-panel")).toContainText(" ft");
    await expect(page.getByTestId("right-panel")).toContainText("in/yr");
    await expect(page.getByTestId("right-panel")).toContainText("ft³/s");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "units_01_imperial_inspector_dark.png"),
      animations: "disabled",
    });

    // Check Planet tab (Temp Offset & Sea Level sliders + SimSummaryCard)
    await page.getByTestId("tab-planet").click();
    await expect(page.getByTestId("right-panel")).toContainText("°F");
    await expect(page.getByTestId("right-panel")).toContainText("ft");
    await expect(page.getByTestId("sim-summary")).toContainText("°F");
    await expect(page.getByTestId("sim-summary")).toContainText("in/yr");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "units_02_imperial_planet_dark.png"),
      animations: "disabled",
    });

    // Check persistence across reload
    await page.reload();
    await page.keyboard.press("Escape");

    // Check New World modal preset descriptions in Imperial
    await page.getByTestId("app-menu-btn").click();
    await page.getByTestId("menu-new-project").click();
    await expect(page.getByTestId("climate-preset-ice_age")).toContainText("-9 °F");
    await expect(page.getByTestId("climate-preset-ice_age")).toContainText("-328 ft");
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "units_03_imperial_new_world_dark.png"),
      animations: "disabled",
    });

    // The deepest seabed quoted in feet (-9500 m) must be accepted as typed
    await page.getByRole("tab", { name: "Blank Ocean" }).click();
    await page.locator('input[type="number"]').fill("-31168");
    await page.getByRole("button", { name: "Create Project" }).click();
    await expect(page.getByTestId("climate-preset-ice_age")).toBeHidden();

    // Toggle back to Metric via app menu
    await page.getByTestId("app-menu-btn").click();
    await page.getByTestId("menu-preferences").click();
    await expect(page.getByRole("radio", { name: "Imperial" })).toBeChecked();
    await page.getByText("Metric", { exact: true }).click();
    await expect(page.getByRole("radio", { name: "Metric" })).toBeChecked();
  });
});
