import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

const shot = (page: Page, name: string) =>
  page.screenshot({ path: path.join(SCREENSHOT_DIR, `globe_brush_${name}.png`), animations: "disabled" });

/** Point on screen at an offset from the middle of the globe (`px`). */
async function globePoint(page: Page, dx: number, dy: number) {
  const box = await page.getByTestId("map-webgl-canvas").boundingBox();
  if (!box) throw new Error("the globe is not on screen");
  return { x: box.x + box.width / 2 + dx, y: box.y + box.height / 2 + dy };
}

async function drag(page: Page, from: [number, number], to: [number, number], right = false) {
  const [a, b] = [await globePoint(page, ...from), await globePoint(page, ...to)];
  const button = right ? "right" : "left";
  await page.mouse.move(a.x, a.y);
  await page.mouse.down({ button });
  await page.mouse.move(b.x, b.y, { steps: 20 });
  await page.mouse.up({ button });
}

/** Height of the ground at a point on screen, as the footer shows it. */
async function elevationAt(page: Page, dx: number, dy: number) {
  const at = await globePoint(page, dx, dy);
  await page.mouse.move(at.x, at.y);
  const text = await page.getByText(/elev −?[\d,]+/).first().textContent();
  return Number(/elev (−?[\d,]+)/.exec(text ?? "")?.[1]?.replace("−", "-").replace(",", ""));
}

/** Width and height of the brush ring on screen. */
async function ringSize(page: Page, dx: number, dy: number) {
  const at = await globePoint(page, dx, dy);
  await page.mouse.move(at.x, at.y);
  const box = await page.getByTestId("brush-ring").locator("path").last().boundingBox();
  if (!box) throw new Error("the brush ring is hidden");
  return box;
}

test.describe("Terrain brushes on the globe", () => {
  test.beforeAll(() => {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
  });

  test("sculpts on the globe, turns it, and works at the pole", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?skipWelcome=1&glReadback=1");
    const canvas = page.getByTestId("map-webgl-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    await page.keyboard.press("g");
    await expect(canvas).toHaveAttribute("data-view-mode", "3d");

    // The ring lies on the ground: round in the middle, narrow at the edge of the globe.
    await page.keyboard.press("1");
    await expect(page.getByTestId("globe-turn-hint")).toBeVisible();
    const middle = await ringSize(page, 0, 0);
    expect(middle.width / middle.height).toBeCloseTo(1, 1);
    const edge = await ringSize(page, 255, 0);
    expect(edge.width / edge.height).toBeLessThan(0.7);
    await shot(page, "01_edge_ring");

    // A stroke that leaves the globe stops at its edge, and is one step to undo.
    const undo = page.getByTestId("undo-btn");
    const before = await elevationAt(page, 200, 45);
    for (let i = 0; i < 3; i++) await drag(page, [-120, 60], [330, 40]);
    await expect(undo).toBeEnabled();
    await expect(page.getByTestId("brush-ring")).toBeHidden();
    await expect.poll(() => elevationAt(page, 200, 45)).toBeGreaterThan(before + 500);
    await shot(page, "02_raised");

    // Turn the globe with the right button, then beside it, without changing the ground.
    await drag(page, [0, 0], [0, 260], true);
    await drag(page, [-420, 0], [-420, 60]);
    await ringSize(page, 0, -100);
    await shot(page, "03_pole");
    // Land across the pole first, so that the other brushes have something to work on.
    await page.keyboard.press("3");
    for (let i = 0; i < 6; i++) await page.keyboard.press("]");
    for (let i = 0; i < 4; i++) await drag(page, [-160, -60], [160, -60]);
    await shot(page, "04_pole_land");
    await page.keyboard.press("6");
    for (let i = 0; i < 6; i++) await page.keyboard.press("[");
    await drag(page, [-160, -60], [160, -60]);
    await drag(page, [-120, -140], [120, -20]);
    await shot(page, "05_pole_ridge");
    await page.keyboard.press("5");
    for (let i = 0; i < 4; i++) await drag(page, [-160, -60], [160, -60]);
    await shot(page, "06_pole_smooth");
    await page.keyboard.press("7");
    for (let i = 0; i < 3; i++) await drag(page, [-120, -140], [120, -20]);
    await shot(page, "07_pole_erode");

    // On the flat map the same brush widens towards the pole.
    await page.keyboard.press("g");
    const equator = await ringSize(page, 0, 0);
    const north = await ringSize(page, 0, -200);
    // The drawing repeats with the map, two worlds wide; the ring is round at the equator.
    const repeats = equator.width - equator.height;
    expect(north.width - repeats).toBeGreaterThan(1.4 * equator.height);
    await shot(page, "08_map_ring");
    await ringSize(page, -450, -290);
    await shot(page, "09_map_pole_ring");

    // Every stroke is one step, so undoing as many leaves nothing behind.
    for (let i = 0; i < 3 + 4 + 2 + 4 + 3; i++) {
      await expect(undo).toBeEnabled();
      await undo.click();
      await page.waitForTimeout(60);
    }
    await page.keyboard.press("0");
    await page.keyboard.press("g");
    await page.keyboard.press("0");
    await expect.poll(() => elevationAt(page, 200, 45)).toBe(before);
  });
});
