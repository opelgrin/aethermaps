import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

import { DEFAULT_TECTONIC_PARAMS } from "../../src/lib/engine.generated";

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
    const bar = page.getByTestId("plate-options-bar");
    await expect(page.getByTestId("selected-plate")).toHaveText("Plate 2");
    const speed = bar.getByRole("slider", { name: "Speed" });
    const speedBefore = Number(await speed.getAttribute("aria-valuenow"));
    await dragBy(page, "plate-motion-handle", 90, 60);
    await expect.poll(async () => Number(await speed.getAttribute("aria-valuenow"))).not.toBe(
      speedBefore,
    );
    await shot(page, "02_motion");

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
    await bar.getByRole("slider", { name: "Reach" }).press("End");
    await shot(page, "05_ocean_plate");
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
});
