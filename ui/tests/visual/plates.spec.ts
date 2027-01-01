import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

import { CONTINENT_GEOLOGIES, DEFAULT_TECTONIC_PARAMS } from "../../src/lib/engine.generated";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);
const API = "http://127.0.0.1:41731/api/world";

const shot = (page: Page, name: string) =>
  page.screenshot({
    path: path.join(SCREENSHOT_DIR, `plates_${name}.png`),
    animations: "disabled",
  });

async function center(page: Page, testId: string) {
  const box = await page.getByTestId(testId).boundingBox();
  if (!box) throw new Error(`${testId} is not on screen`);
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

async function dragBy(page: Page, testId: string, dx: number, dy: number) {
  const { x, y } = await center(page, testId);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + dx, y + dy, { steps: 12 });
  await page.mouse.up();
}

const position = async (page: Page, id: number) => {
  const handle = page.getByTestId(`plate-handle-${id}`);
  return [await handle.getAttribute("data-lat"), await handle.getAttribute("data-lon")];
};

/** Draws a line down the middle of the globe, with the split tool in hand. */
async function dragLineOnGlobe(page: Page) {
  const box = await page.getByTestId("map-webgl-canvas").boundingBox();
  if (!box) throw new Error("the globe is not on screen");
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await page.mouse.move(x + 60, y - 110);
  await page.mouse.down();
  await page.mouse.move(x - 40, y + 60, { steps: 10 });
  await expect(page.getByTestId("plate-cut-line")).toBeVisible();
  await shot(page, "14_split_globe_line");
  await page.mouse.up();
}

async function createPlateWorld(page: Page) {
  const created = await page.request.post(`${API}/new`, {
    data: {
      mode: "tectonic",
      name: "Plates",
      width: 1024,
      height: 512,
      tectonics: { ...DEFAULT_TECTONIC_PARAMS, layout_seed: 2, detail_seed: 2 },
    },
  });
  expect(await created.text()).toContain('"complete"');
}

/** The controls in the bar fit beside each other, so that it hides little of the map. */
async function expectOneRow(page: Page) {
  const bar = await page.getByTestId("plate-options-bar").boundingBox();
  expect(bar?.height).toBeLessThan(45);
}

/** Resizes the window, and waits until the map and its handles are in their new place. */
async function resizeWindow(page: Page, size: { width: number; height: number }) {
  await page.setViewportSize(size);
  await page.waitForFunction((width) => window.innerWidth === width, size.width);
  await page.evaluate(
    () =>
      new Promise<void>((done) => {
        requestAnimationFrame(() => requestAnimationFrame(() => done()));
      }),
  );
}

/** Runs `check` in the smallest window the app allows. */
async function inSmallWindow(page: Page, check: () => Promise<void>) {
  const size = page.viewportSize();
  await resizeWindow(page, { width: 1024, height: 680 });
  await check();
  if (size) await resizeWindow(page, size);
}

test.describe("Edit plates", () => {
  test.beforeAll(() => mkdirSync(SCREENSHOT_DIR, { recursive: true }));

  test("changes plates in 2D and 3D, then rebuilds the terrain in one undo step", async ({
    page,
  }) => {
    test.setTimeout(120_000);
    await createPlateWorld(page);

    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?skipWelcome=1&glReadback=1");
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");

    await page.keyboard.press("t");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "plates");
    await expect(page.getByTestId("tool-rail")).toHaveCount(0);
    await expect(page.getByTestId("build-terrain-btn")).toBeDisabled();
    await shot(page, "01_start");

    // Motion: dragging the arrow changes speed and heading.
    await page.getByTestId("plate-handle-1").click();
    const controls = page.getByTestId("plate-controls");
    await expect(page.getByTestId("selected-plate")).toHaveText("Plate 2");
    const speed = controls.getByRole("slider", { name: "Speed" });
    const speedBefore = Number(await speed.getAttribute("aria-valuenow"));
    await dragBy(page, "plate-motion-handle", 90, 60);
    await expect.poll(async () => Number(await speed.getAttribute("aria-valuenow"))).not.toBe(
      speedBefore,
    );
    await expectOneRow(page);
    await shot(page, "02_motion");
    await inSmallWindow(page, async () => {
      await expectOneRow(page);
      await shot(page, "02_motion_small_window");
    });

    // Position: dragging the handle moves the continent; undo brings it back.
    const before = await position(page, 1);
    await dragBy(page, "plate-handle-1", 160, -40);
    const moved = await position(page, 1);
    expect(moved).not.toEqual(before);
    await shot(page, "03_moved");
    await page.getByTestId("undo-btn").click();
    await expect.poll(() => position(page, 1)).toEqual(before);
    await page.getByTestId("redo-btn").click();
    await expect.poll(() => position(page, 1)).toEqual(moved);

    // The globe keeps the selection and offers the same handles.
    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");
    await expect(page.getByTestId("selected-plate")).toHaveText("Plate 2");
    await expect(page.getByTestId("plate-handle-1")).toBeVisible();
    await dragBy(page, "plate-handle-1", -60, 50);
    const movedOnGlobe = await position(page, 1);
    expect(movedOnGlobe).not.toEqual(moved);
    await shot(page, "04_globe");
    await page.keyboard.press("g");
    expect(await position(page, 1)).toEqual(movedOnGlobe);

    // Ocean plates can be added, resized, and removed.
    await page.keyboard.press("a");
    const box = await canvas.boundingBox();
    if (!box) throw new Error("the map is not on screen");
    await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.3);
    const plates = page.locator("[data-testid^='plate-handle-']");
    await expect(plates).toHaveCount(11);
    await expect(page.getByTestId("selected-plate")).toHaveText("Plate 11");
    await controls.getByRole("slider", { name: "Reach" }).press("End");
    await expectOneRow(page);
    await shot(page, "05_ocean_plate");
    await inSmallWindow(page, async () => {
      await expectOneRow(page);
      await shot(page, "05_ocean_plate_small_window");
    });
    await expect(page.getByTestId("build-terrain-btn")).toBeInViewport({ ratio: 1 });
    await page.getByTestId("remove-plate-btn").click();
    await expect(plates).toHaveCount(10);

    await page.getByTestId("build-terrain-btn").click();
    await expect(page.getByTestId("world-build-progress")).toBeVisible();
    await shot(page, "06_building");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation", { timeout: 60_000 });
    await expect(page.getByTestId("tool-rail")).toBeVisible();
    await shot(page, "07_built");
    await page.getByTestId("undo-btn").click();
    await expect(page.getByTestId("undo-btn")).toBeDisabled();
  });

  test("splits a continent on the globe, pulls it apart, and joins plates", async ({ page }) => {
    test.setTimeout(120_000);
    await createPlateWorld(page);
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?skipWelcome=1&glReadback=1");
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    await page.keyboard.press("t");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "plates");
    const plates = page.locator("[data-testid^='plate-handle-']");
    await expect(plates).toHaveCount(10);

    // Plate 2 carries a continent; the line crosses it from north to south.
    const at = await center(page, "plate-handle-1");
    const drawLine = async (name: string) => {
      await page.mouse.move(at.x + 20, at.y - 60);
      await page.mouse.down();
      await page.mouse.move(at.x - 10, at.y + 60, { steps: 10 });
      await expect(page.getByTestId("plate-cut-line")).toHaveAttribute("data-plate", "1");
      await shot(page, name);
      await page.mouse.up();
    };
    await page.keyboard.press("s");
    await expect(page.getByTestId("plate-tool-hint")).toContainText("Drag a line");
    await drawLine("11_split_line");
    await expect(plates).toHaveCount(11);
    await expect(page.getByTestId("selected-plate")).toHaveText("Plate 11");
    await expect(page.getByTestId("plate-details")).toContainText("Carries a continent");
    await shot(page, "12_split");

    // Pulled apart, the halves first stretch the land between them, then open a sea.
    await dragBy(page, "plate-handle-10", -14, 0);
    await expect(page.getByTestId("build-terrain-btn")).toBeEnabled();
    await page.waitForTimeout(400);
    await shot(page, "13_rift");
    const share = page.getByTestId("plate-ocean-share");
    await dragBy(page, "plate-handle-10", -30, 90);
    await shot(page, "13_split_apart");
    await expect(share).toHaveText(/Ocean 7\d%/);
    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");
    await page.keyboard.press("s");
    await dragLineOnGlobe(page);
    await shot(page, "14_split_globe");
    await page.keyboard.press("g");

    // Join two neighbours by clicking them.
    const before = await plates.count();
    await page.keyboard.press("Escape");
    await page.keyboard.press("j");
    await page.getByTestId("plate-handle-3").click();
    await expect(page.getByTestId("plate-tool-hint")).toContainText("Click a neighbour");
    await page.getByTestId("plate-handle-4").click();
    await expect(plates).toHaveCount(before - 1);
    await expect(page.getByTestId("plate-details")).toContainText("Carries 2 continents");
    await shot(page, "15_joined");

    await page.getByTestId("build-terrain-btn").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation", { timeout: 60_000 });
    await shot(page, "16_split_terrain");
  });

  test("adds every kind of continent in 2D and 3D and removes them again", async ({ page }) => {
    test.setTimeout(180_000);
    await createPlateWorld(page);
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?skipWelcome=1&glReadback=1");
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    await page.keyboard.press("t");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "plates");
    const box = await canvas.boundingBox();
    if (!box) throw new Error("the map is not on screen");
    const at = (x: number, y: number) => [box.x + box.width * x, box.y + box.height * y] as const;
    const hint = page.getByTestId("plate-tool-hint");
    const kind = page.getByTestId("continent-geology-select");
    const details = page.getByTestId("plate-details");
    const share = page.getByTestId("plate-ocean-share");

    type Spot = readonly [number, number];
    /** Paints a stroke through `spots` and waits until the preview shows its land. */
    const paint = async (spots: readonly Spot[], name: string) => {
      const before = await share.textContent();
      const [first, ...rest] = spots.map(([x, y]) => at(x, y));
      if (!first) return;
      await page.mouse.move(...first);
      await page.mouse.down();
      for (const spot of rest) await page.mouse.move(...spot, { steps: 8 });
      await expect(page.getByTestId("land-stroke")).toBeVisible();
      // The coast appears before the button is released.
      await expect(share).not.toHaveText(before ?? "");
      await page.waitForTimeout(400);
      await shot(page, name);
      await page.mouse.up();
      await expect(page.getByTestId("land-stroke")).toHaveCount(0);
    };

    await page.keyboard.press("c");
    const bow: readonly Spot[] = [[0.4, 0.32], [0.5, 0.24], [0.62, 0.3]];
    for (const { id, description } of CONTINENT_GEOLOGIES) {
      await kind.selectOption(id);
      await expect(page.getByTestId("continent-geology-text")).toHaveText(description);
      const before = await share.textContent();
      if (id === "mixed") {
        await page.mouse.move(...at(0.5, 0.3));
        await expect(page.getByTestId("brush-ring")).toBeVisible();
        await shot(page, "20_continent_pointer");
      }
      await paint(bow, `21_continent_${id}_stroke`);
      await expectOneRow(page);
      await page.waitForTimeout(500);
      await shot(page, `22_continent_${id}`);
      if (id !== "inland_basin") await page.getByTestId("undo-btn").click();
      await expect(share).toHaveText(id === "inland_basin" ? /Ocean/ : (before ?? ""));
    }

    // Also in the smallest window.
    await inSmallWindow(page, async () => {
      await expectOneRow(page);
      await shot(page, "22_continent_small_window");
    });

    // Another stroke makes the continent larger, with a width set by the keys.
    const width = page.getByRole("slider", { name: "Width" });
    await expect(width).toHaveAttribute("aria-valuenow", "2200");
    await page.keyboard.press("]");
    await expect(width).toHaveAttribute("aria-valuenow", "2750");
    await kind.selectOption("plains");
    await paint([[0.5, 0.26], [0.5, 0.5]], "22_continent_extended_stroke");
    await page.waitForTimeout(500);
    await shot(page, "22_continent_extended");

    // The same tool on the globe, with a plain click for a round continent.
    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");
    await kind.selectOption("highland");
    await page.mouse.move(...at(0.6, 0.55));
    await shot(page, "23_continent_globe_pointer");
    const beforeClick = await share.textContent();
    await page.mouse.click(...at(0.6, 0.55));
    await expect(share).not.toHaveText(beforeClick ?? "");
    await page.waitForTimeout(500);
    await shot(page, "24_continent_globe");
    await paint([[0.42, 0.62], [0.36, 0.45], [0.42, 0.3]], "25_continent_globe_stroke");
    await page.waitForTimeout(500);
    await shot(page, "26_continent_globe_two");
    await page.keyboard.press("g");
    await page.getByTestId("put-down-tool-btn").click();
    await expect(page.getByRole("slider", { name: "Width" })).toHaveCount(0);
    await expect(page.getByTestId("build-terrain-btn")).toBeEnabled();

    // The terrain grows from what was placed.
    await page.getByTestId("build-terrain-btn").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation", { timeout: 60_000 });
    await shot(page, "27_continents_built");

    // Plate 6 now carries several continents, so the user says which one goes; its handle lies on one.
    await page.emulateMedia({ colorScheme: "light" });
    await page.keyboard.press("t");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "plates");
    await page.getByTestId("plate-handle-5").click();
    await expect(details).toContainText(/Carries \d continents/);
    const several = await details.textContent();
    const land = await center(page, "plate-handle-5");
    await page.getByTestId("remove-continent-btn").click();
    await expect(hint).toHaveText("Click the continent to remove");
    await page.mouse.click(land.x, land.y);
    await expect(details).not.toHaveText(several ?? "");
    await expect(details).toContainText(/Carries (a|\d) continent/);
    await page.waitForTimeout(400);
    await shot(page, "28_one_of_several_removed_light");

    // A plate that loses its only continent stays as an ocean plate.
    await page.getByTestId("plate-handle-1").click();
    await expect(details).toContainText("Carries a continent");
    await page.getByTestId("remove-continent-btn").click();
    await expect(details).toContainText("Ocean floor only");
    await expect(page.getByTestId("remove-plate-btn")).toBeVisible();
    await page.waitForTimeout(400);
    await shot(page, "29_continent_removed_light");
    await page.keyboard.press("c");
    await page.mouse.move(...at(0.3, 0.6));
    await shot(page, "30_continent_pointer_light");
    await page.keyboard.press("Escape");
    await page.getByTestId("undo-btn").click();
    await expect(details).toContainText("Carries a continent");
  });

  test("builds a world from scratch on a blank ocean", async ({ page }) => {
    test.setTimeout(180_000);
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?glReadback=1");
    await page.getByTestId("welcome-blank-ocean").click();
    await expect(page.getByTestId("new-world-modal")).toBeVisible();
    await shot(page, "31_blank_dialog");
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("new-world-modal")).toHaveCount(0);
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");

    await page.keyboard.press("t");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "plates");
    const box = await canvas.boundingBox();
    if (!box) throw new Error("the map is not on screen");
    const at = (x: number, y: number) => [box.x + box.width * x, box.y + box.height * y] as const;
    const plates = page.locator("[data-testid^='plate-handle-']");
    const share = page.getByTestId("plate-ocean-share");
    const details = page.getByTestId("plate-details");
    await expect(plates).toHaveCount(1);
    await expect(share).toHaveText("Ocean 100%");
    await expect(page.getByTestId("plate-tool-hint")).toContainText("Split this ocean");
    await expect(page.getByTestId("keep-ocean-toggle")).toHaveCount(0);
    await shot(page, "32_blank_start");

    // The only plate stays and has no reach to change.
    await page.getByTestId("plate-handle-0").click();
    await expect(page.getByTestId("remove-plate-btn")).toBeDisabled();
    await expect(page.getByRole("slider", { name: "Reach" })).toHaveCount(0);
    await shot(page, "33_blank_selected");

    // Split the ocean in two.
    await page.keyboard.press("s");
    await page.mouse.move(...at(0.45, 0.35));
    await page.mouse.down();
    await page.mouse.move(...at(0.47, 0.7), { steps: 8 });
    await expect(page.getByTestId("plate-cut-line")).toBeVisible();
    await shot(page, "34_blank_split_line");
    await page.mouse.up();
    await expect(plates).toHaveCount(2);
    await page.waitForTimeout(500);
    await shot(page, "35_blank_split");

    // A plate of its own reach, and land on all three.
    await page.keyboard.press("a");
    await page.mouse.click(...at(0.7, 0.35));
    await expect(plates).toHaveCount(3);
    await expect(page.getByRole("slider", { name: "Reach" })).toBeVisible();
    await page.waitForTimeout(500);
    await shot(page, "36_blank_plate");
    await page.keyboard.press("c");
    for (const [x, y] of [
      [0.36, 0.45],
      [0.55, 0.6],
      [0.7, 0.35],
    ] as const) {
      const before = await share.textContent();
      await page.mouse.move(...at(x, y));
      await page.mouse.down();
      await page.mouse.move(at(x, y)[0] + 70, at(x, y)[1] + 20, { steps: 8 });
      await page.mouse.up();
      await expect(share).not.toHaveText(before ?? "");
    }
    await page.keyboard.press("c");
    await page.getByTestId("plate-handle-2").click();
    await expect(details).toContainText("Carries a continent");
    await page.waitForTimeout(500);
    await shot(page, "37_blank_continents");
    await dragBy(page, "plate-motion-handle", -120, 40);
    await page.waitForTimeout(500);
    await shot(page, "38_blank_motion");
    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");
    await page.waitForTimeout(500);
    await shot(page, "39_blank_globe");
    await page.keyboard.press("g");

    // Building makes land and stays one undo step; the sea is where it was when editing again.
    const shown = await share.textContent();
    await page.getByTestId("build-terrain-btn").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation", { timeout: 60_000 });
    await shot(page, "40_blank_built");
    await page.emulateMedia({ colorScheme: "light" });
    await page.keyboard.press("t");
    await expect(share).toHaveText(shown ?? "");
    await expect(page.getByTestId("keep-ocean-toggle")).toBeVisible();
    await shot(page, "41_blank_reopened_light");
    await page.keyboard.press("Escape");
    await page.getByTestId("undo-btn").click();
    await expect(page.getByTestId("undo-btn")).toBeDisabled();
    await page.keyboard.press("t");
    await expect(plates).toHaveCount(1);
    await expect(share).toHaveText("Ocean 100%");
    await shot(page, "42_blank_again_light");
  });

  test("explains boundaries and asks before it gives up work", async ({ page }) => {
    await createPlateWorld(page);
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto("/?skipWelcome=1&glReadback=1");
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    const box = await canvas.boundingBox();
    if (!box) throw new Error("the map is not on screen");

    // A brush stroke is something to lose.
    await page.keyboard.press("1");
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect(page.getByTestId("undo-btn")).toBeEnabled();

    await page.getByTestId("edit-plates-btn").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "plates");
    await expect(page.getByTestId("brush-options-bar")).toHaveCount(0);

    // Somewhere below the middle of the map, a click must meet a boundary.
    const details = page.getByTestId("boundary-details");
    for (let x = 0.3; x < 0.75 && (await details.count()) === 0; x += 0.01) {
      await page.mouse.click(box.x + box.width * x, box.y + box.height * 0.8);
    }
    await expect(details).toBeVisible();
    await expect(page.getByTestId("plate-tool-hint")).toHaveCount(0);
    await shot(page, "08_boundary_light");
    await page.keyboard.press("g");
    await expect(details).toBeVisible();
    await shot(page, "09_boundary_globe_light");
    await page.keyboard.press("g");

    await page.getByTestId("plate-handle-3").click();
    await page.getByTestId("turn-right-btn").click();
    await page.getByTestId("build-terrain-btn").click();
    await expect(page.getByTestId("plate-confirm-dialog")).toContainText("Replace your terrain edits?");
    await shot(page, "10_replace_dialog");
    await page.getByRole("button", { name: "Keep editing" }).click();

    await page.getByTestId("cancel-plates-btn").click();
    await expect(page.getByTestId("plate-confirm-dialog")).toContainText("Discard your plate changes?");
    await page.getByTestId("plate-confirm-btn").click();
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    await expect(page.getByTestId("undo-btn")).toBeEnabled();

    // Cancelling a build keeps the changes.
    await page.getByTestId("undo-btn").click();
    await page.keyboard.press("t");
    await page.getByTestId("plate-handle-3").click();
    await page.getByTestId("turn-right-btn").click();
    await page.getByTestId("build-terrain-btn").click();
    await page.getByTestId("cancel-world-build-btn").click();
    await expect(page.getByTestId("build-terrain-btn")).toBeEnabled();
  });

  test("shows read-only plates layer and plate boundary overlay", async ({ page }) => {
    await createPlateWorld(page);
    await page.goto("/?skipWelcome=1&glReadback=1");
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");

    await page.keyboard.press("l");
    await expect(page.getByTestId("layer-btn-plates")).toBeEnabled();
    await expect(page.getByTestId("overlay-btn-plateBoundaries")).toBeEnabled();
    await shot(page, "43_readonly_popover");

    await page.getByTestId("overlay-btn-plateBoundaries").click();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("plate-legend")).toBeVisible();
    await page.waitForTimeout(300);
    await shot(page, "44_lines_over_elevation");

    await page.keyboard.press("l");
    await page.getByTestId("layer-btn-plates").click();
    await page.keyboard.press("Escape");
    await page.waitForTimeout(300);
    await shot(page, "45_readonly_layer");

    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");
    await page.waitForTimeout(300);
    await shot(page, "46_readonly_globe");
  });
});
