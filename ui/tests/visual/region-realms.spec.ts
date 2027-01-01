import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

import type { RegionMeta, RegionRealmsView } from "../../src/bridge";
import { DEFAULT_TECTONIC_PARAMS } from "../../src/lib/engine.generated";
import { mapPointOnScreen, DEFAULT_REGION_CAMERA } from "../../src/webgl/regionCamera";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);
const API = "http://127.0.0.1:41731/api";

const shot = (page: Page, name: string) =>
  page.screenshot({
    path: path.join(SCREENSHOT_DIR, `region_realms_${name}.png`),
    animations: "disabled",
  });

/** Names of the region; those of the world stay below it. */
const names = (page: Page) => page.getByTestId("region-view").getByTestId("political-names");

async function post(page: Page, url: string, data: object) {
  const response = await page.request.post(`${API}${url}`, { data, timeout: 60_000 });
  expect(response.ok(), url).toBe(true);
  return response;
}

const realmsOf = async (page: Page) =>
  (await (await page.request.get(`${API}/region/realms`)).json()) as RegionRealmsView;

/** Makes a world with realms, and a map of its first province that has many settlements. */
async function createRegion(page: Page): Promise<RegionMeta> {
  await post(page, "/world/new", {
    mode: "tectonic",
    name: "Region realms",
    width: 1024,
    height: 512,
    tectonics: { ...DEFAULT_TECTONIC_PARAMS, layout_seed: 2, detail_seed: 2 },
  });
  const { params } = await (await page.request.get(`${API}/world/meta`)).json();
  await post(page, "/world/simulate", { params, sim_width: 180, sim_height: 90 });
  await post(page, "/world/realms/generate", {});
  for (let id = 0; id < 12; id++) {
    const frame = await page.request.post(`${API}/region/frame-from-focus`, {
      data: { focus: { kind: "province", id } },
    });
    if (!frame.ok()) continue;
    await post(page, "/region/new", {
      ...(await frame.json()),
      name: `Province ${id}`,
      variation: 1,
      ruggedness: 1,
      detail: "draft",
    });
    await post(page, "/region/realms/generate", {});
    if ((await realmsOf(page)).settlements.length < 60) continue;
    return (await (await page.request.get(`${API}/world/meta`)).json()).region as RegionMeta;
  }
  throw new Error("no province has many settlements");
}

test("draws and edits settlements like the map of the world", async ({ page }) => {
  test.setTimeout(180_000);
  page.setDefaultTimeout(15_000);
  const errors: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  const region = await createRegion(page);
  await page.goto("/?skipWelcome=1&glReadback=1");
  await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute("data-rendered-layer", /./);
  await page.keyboard.press("r");
  await page.getByRole("button", { name: region.name, exact: true }).click();
  const canvas = page.getByTestId("region-canvas");
  await expect(canvas).toHaveAttribute("data-rendered-layer", /./);
  await expect(names(page)).toBeVisible();
  expect(Number(await names(page).getAttribute("data-labels"))).toBeGreaterThan(5);
  await expect(page.getByTestId("region-tool-inspect")).toHaveAttribute("aria-pressed", "true");
  await shot(page, "map");

  await page.keyboard.press("l");
  await page.getByTestId("layer-btn-realms").click();
  await page.keyboard.press("Escape");
  await expect(canvas).toHaveAttribute("data-rendered-layer", "realms");
  await shot(page, "realms");

  // What is drawn is what a click selects.
  const box = await canvas.boundingBox();
  if (!box) throw new Error("the region is not on screen");
  const { settlements, projected } = await realmsOf(page);
  const town = settlements.reduce((a, b) => (b.population > a.population ? b : a));
  const view = { region, camera: DEFAULT_REGION_CAMERA, widthPx: box.width, heightPx: box.height };
  const at = mapPointOnScreen(view, { eastKm: town.east_m / 1000, northKm: town.north_m / 1000 });
  const [x, y] = [box.x + at.x, box.y + at.y];
  // The land close to the town that is farthest from every symbol.
  const places = [...settlements, ...projected.cities].map(({ east_m, north_m }) =>
    mapPointOnScreen(view, { eastKm: east_m / 1000, northKm: north_m / 1000 }),
  );
  const toSymbol = (p: { x: number; y: number }) =>
    Math.min(...places.map((place) => Math.hypot(place.x - p.x, place.y - p.y)));
  const around = Array.from({ length: 41 * 41 }, (_, i) => ({
    x: at.x + (i % 41) - 20,
    y: at.y + Math.floor(i / 41) - 20,
  }));
  const open = around.reduce((a, b) => (toSymbol(b) > toSymbol(a) ? b : a));
  const land = [box.x + open.x, box.y + open.y] as const;
  await page.mouse.click(x, y);
  const inspector = page.getByTestId("region-inspector").getByTestId("realms-selection");
  await expect(inspector).toHaveAttribute("data-kind", "settlement");
  await expect(inspector.getByTestId("realms-selection-name")).toHaveText(town.name);
  await expect(page.getByTestId("region-pin")).toHaveCount(0);
  await shot(page, "selected");

  // Its province is a link, and comes into view with an outline.
  await inspector.getByTestId("realms-link-province").click();
  await expect(inspector).toHaveAttribute("data-kind", "province");
  await inspector.getByTestId("realms-locate").click();
  await shot(page, "province");
  await page.keyboard.press("Escape");
  await expect(inspector).toHaveCount(0);
  await page.keyboard.press("0");

  // Clicks on land pick the realm first.
  await page.mouse.click(...land);
  await expect(inspector).toHaveAttribute("data-kind", "realm");
  await shot(page, "realm");

  // The first edit shows at once, and the top bar undoes it.
  await page.mouse.click(x, y);
  await expect(page.getByTestId("undo-btn")).toHaveCount(0);
  await page.getByTestId("inspector-edit-realms").click();
  const panel = page.getByTestId("region-realms-panel");
  await expect(panel.getByTestId("realms-selection-name")).toHaveText(town.name);
  // Only the bar at the top finishes the task, as in every other task.
  await expect(page.getByRole("button", { name: "Done", exact: true })).toHaveCount(1);
  await shot(page, "editing");
  await page.getByTestId("region-settlement-remove").click();
  await expect(panel.getByTestId("region-realms-overview")).toBeVisible();
  await expect(page.getByTestId("undo-btn")).toBeEnabled();
  expect((await realmsOf(page)).settlements.some(({ id }) => id === town.id)).toBe(false);
  await shot(page, "removed");
  await page.getByTestId("undo-btn").click();
  await expect(page.getByTestId("redo-btn")).toBeEnabled();

  // Closer views name smaller settlements.
  await page.mouse.move(x, y);
  for (let i = 0; i < 6; i++) await page.mouse.wheel(0, -260);
  await page.waitForTimeout(400);
  await shot(page, "close");

  // Land belongs to the world, whose map opens with it selected.
  await page.keyboard.press("0");
  await page.mouse.click(...land);
  const landName = await panel.getByTestId("realms-selection-name").textContent();
  await panel.getByTestId("region-edit-on-world").click();
  await expect(page.getByTestId("region-view")).toHaveCount(0);
  await expect(page.getByTestId("realms-panel").getByTestId("realms-selection-name")).toHaveText(
    landName ?? "",
  );
  await page.waitForTimeout(400);
  await shot(page, "on_world");
  expect(errors).toEqual([]);
});
