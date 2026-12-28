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

test.describe("Phase 2.4 Studio Menu, New Project, Bookmarks, .aether Save/Load & Export Pack", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("exercises File menu, New Project dialog, sculpting, sim-res, bookmarks, .aether round-trip, and Game Data Bundle export", async ({
    page,
  }) => {
    await page.goto("/?glReadback=1");

    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toBeVisible();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    await expect(page.getByTestId("runtime-badge")).toHaveCount(0);
    expect(await countCanvasNonBgPixels(canvas)).toBeGreaterThan(5_000);

    // 0. Blender-style Welcome Sheet appears on launch, can launch New Project directly!
    await expect(page.getByTestId("welcome-modal")).toBeVisible();
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_00_welcome_sheet.png"),
      animations: "disabled",
    });
    await page.getByTestId("welcome-new-project").click();
    await expect(page.getByTestId("welcome-modal")).toHaveCount(0);
    await expect(page.getByTestId("new-world-modal")).toBeVisible();
    await expect(page.getByTestId("new-world-tab-tectonic")).toHaveAttribute(
      "aria-selected",
      "true",
    );

    // Switch to Procedural tab and verify live terrain preview
    await page.getByTestId("new-world-tab-procedural").click();
    await expect(page.getByTestId("terrain-preview-canvas")).toBeVisible();
    await expect(page.getByTestId("terrain-preview-stats")).toContainText("% ocean");
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_01_new_project_dialog.png"),
      animations: "disabled",
    });

    // Switch to Custom Generator, apply Water World preset, expand More Options, capture preview
    await page.getByTestId("archetype-custom").click();
    await expect(page.getByTestId("custom-terrain-panel")).toBeVisible();
    await page.getByTestId("custom-preset-water_world").click();
    await page.getByTestId("custom-more-options-toggle").click();
    await expect(page.getByTestId("terrain-preview-stats")).toContainText(/8[4-9]% ocean|9\d% ocean/);
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_01b_new_project_custom.png"),
      animations: "disabled",
    });

    // Switch to Blank Ocean, name it "Valoria Sea", create
    await page.getByTestId("new-world-tab-blank").click();
    await page.getByTestId("project-name-input").fill("Valoria Sea");
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("new-world-modal")).toHaveCount(0);
    await expect(page.getByTestId("world-meta-badge")).toContainText("Valoria Sea");
    await expect(page.getByTestId("undo-btn")).toBeDisabled();

    // 2. Sculpt a custom continent + mountain ridge with live Rust brushes & Undo/Redo
    await page.keyboard.press("1");
    await page.keyboard.press("]");
    await page.keyboard.press("]");
    await page.keyboard.press("]");
    await page.keyboard.press("]");
    await expect(page.getByTestId("brush-options-bar")).toBeVisible();

    const box = await canvas.boundingBox();
    expect(box).not.toBeNull();
    if (box) {
      for (let pass = 0; pass < 7; pass++) {
        await page.mouse.move(box.x + box.width * 0.45, box.y + box.height * 0.48);
        await page.mouse.down();
        await page.mouse.move(box.x + box.width * 0.56, box.y + box.height * 0.48, { steps: 10 });
        await page.mouse.up();
      }
      await page.keyboard.press("6");
      for (let pass = 0; pass < 3; pass++) {
        await page.mouse.move(box.x + box.width * 0.5, box.y + box.height * 0.42);
        await page.mouse.down();
        await page.mouse.move(box.x + box.width * 0.5, box.y + box.height * 0.55, { steps: 8 });
        await page.mouse.up();
      }
    }

    await expect(page.getByTestId("undo-btn")).toBeEnabled();
    await page.getByTestId("undo-btn").click();
    await expect(page.getByTestId("redo-btn")).toBeEnabled();
    await page.getByTestId("redo-btn").click();
    await expect(page.getByTestId("redo-btn")).toBeDisabled();

    // 3. Simulate climate & hydrology (verifying Sim-Grid Resolution selector is present)
    await expect(page.getByTestId("sim-res-select")).toHaveValue("180x90");
    await page.keyboard.press("v");
    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("timeline-bar")).toBeVisible({ timeout: 30_000 });
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");

    // Inspect the island + verify persistent Annual <-> Month switcher
    if (box) {
      await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.48);
    }
    await expect(page.getByTestId("cell-climograph")).toBeVisible();
    await page.getByTestId("climograph-month-6").click();
    await expect(page.getByTestId("inspector-month-label")).toHaveText("Jul");
    await page.getByTestId("inspector-period-annual").click();
    await expect(page.getByTestId("inspector-selected-month")).toHaveCount(0);
    await page.getByTestId("inspector-period-month").click();
    await expect(page.getByTestId("inspector-month-label")).toHaveText("Jul");

    // 3b. Verify Planet tab in right panel and merged bottom-left Legend / Layers popover
    await page.getByTestId("tab-planet").click();
    await expect(page.getByText("Planetary Knobs")).toBeVisible();
    await page.getByTestId("map-legend").click();
    await expect(page.getByTestId("layers-popover")).toBeVisible();
    await expect(page.getByTestId("layer-btn-biome")).toBeVisible();
    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_02a_layers_popover_and_planet_tab.png"),
      animations: "disabled",
    });
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("layers-popover")).toHaveCount(0);
    await page.getByTestId("tab-inspector").click();

    // 4. Save a Viewport Bookmark for regional jump & cropped export
    await page.getByTestId("zoom-in-btn").click();
    await page.getByTestId("bookmarks-menu-btn").click();
    await expect(page.getByTestId("bookmarks-popover")).toBeVisible();
    await page.getByTestId("bookmark-name-input").fill("Central Island");
    await page.getByTestId("bookmark-save-btn").click();
    await expect(page.getByTestId("bookmark-item-Central Island")).toBeVisible();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_02_studio_header_and_bookmarks.png"),
      animations: "disabled",
    });
    await page.keyboard.press("Escape");

    // 5. Save `.aether` project archive to disk via browser download, switch worlds, then reload it!
    await page.getByTestId("app-menu-btn").click();
    const [aetherDownload] = await Promise.all([
      page.waitForEvent("download"),
      page.getByTestId("menu-save-project").click(),
    ]);
    expect(aetherDownload.suggestedFilename()).toContain(".aether");
    const savedAetherPath = path.join(SCREENSHOT_DIR, "valoria_roundtrip.aether");
    await aetherDownload.saveAs(savedAetherPath);

    // 6. Open Export Pack modal, verify Bookmark crop appears, export Game Data Bundle .zip!
    await page.getByTestId("export-btn").click();
    await expect(page.getByTestId("export-modal")).toBeVisible();
    await page.getByTestId("export-format-game_data_bundle").click();
    await expect(page.getByTestId("export-crop-select")).toContainText("Bookmark: Central Island");

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_03_export_modal.png"),
      animations: "disabled",
    });

    const [bundleDownload] = await Promise.all([
      page.waitForEvent("download"),
      page.getByTestId("export-submit-btn").click(),
    ]);
    expect(bundleDownload.suggestedFilename()).toContain("_game_bundle.zip");
    await expect(page.getByTestId("export-success-banner")).toBeVisible();
    await page.keyboard.press("Escape");

    // 7. Import 16-bit Earth PNG heightmap, then reload our saved `.aether` project to confirm round-trip!
    await page.getByTestId("app-menu-btn").click();
    await page.getByTestId("menu-new-project").click();
    await page.getByTestId("new-world-tab-import").click();
    await page.getByTestId("heightmap-file-input").setInputFiles(EARTH_FIXTURE_PNG);
    await expect(page.getByTestId("heightmap-preview-canvas")).toBeVisible();
    await page.getByTestId("auto-bathymetry-checkbox").uncheck();
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("world-meta-badge")).toContainText("earth_elevation_512x256");

    // Reload saved `.aether` archive via hidden file input and confirm name + bookmark return!
    await page.getByTestId("project-file-input").setInputFiles(savedAetherPath);
    await expect(page.getByTestId("world-meta-badge")).toContainText("Valoria Sea");
    await page.getByTestId("bookmarks-menu-btn").click();
    await expect(page.getByTestId("bookmark-item-Central Island")).toBeVisible();

    await page.screenshot({
      path: path.join(SCREENSHOT_DIR, "phase24_04_reloaded_aether_project.png"),
      animations: "disabled",
    });
  });
});
