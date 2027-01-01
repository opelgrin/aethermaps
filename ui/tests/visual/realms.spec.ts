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
    path: path.join(SCREENSHOT_DIR, `realms_${name}.png`),
    animations: "disabled",
  });

const names = (page: Page) => page.getByTestId("political-names");
const count = async (page: Page, kind: "cities" | "labels") =>
  Number(await names(page).getAttribute(`data-${kind}`));

/** Opens a new world made from plates and simulates it. */
async function openSimulatedWorld(page: Page) {
  const created = await page.request.post(`${API}/new`, {
    data: {
      mode: "tectonic",
      name: "Realms",
      width: 1024,
      height: 512,
      tectonics: { ...DEFAULT_TECTONIC_PARAMS, layout_seed: 2, detail_seed: 2 },
    },
  });
  expect(await created.text()).toContain('"complete"');
  await page.goto("/?skipWelcome=1&glReadback=1");
  const map = page.getByTestId("map-webgl-canvas");
  await expect(map).toHaveAttribute("data-rendered-layer", "elevation");
  return map;
}

async function simulate(page: Page) {
  await page.getByTestId("simulate-button").click();
  // The first simulation switches to the biomes.
  await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute(
    "data-rendered-layer",
    "biome",
    { timeout: 60_000 },
  );
}

/** Generates the first realms of the open world and closes the task. */
async function makeRealms(page: Page) {
  await page.keyboard.press("k");
  await page.getByTestId("realms-generate").click();
  await expect(page.getByTestId("realms-overview")).toBeVisible({ timeout: 60_000 });
  await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute("data-rendered-layer", "realms");
}

function collectErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  return errors;
}

test("shows realms on the map and the globe", async ({ page }) => {
  test.setTimeout(180_000);
  page.setDefaultTimeout(15_000);
  const errors = collectErrors(page);
  const map = await openSimulatedWorld(page);

  // Realms need the climate, so everything about them waits for the first simulation.
  await page.keyboard.press("l");
  await expect(page.getByTestId("realms-tool-btn")).toBeDisabled();
  await expect(page.getByTestId("layer-btn-realms")).toBeDisabled();
  await expect(page.getByTestId("overlay-btn-borders")).toBeDisabled();
  await page.keyboard.press("Escape");
  await simulate(page);

  await page.getByTestId("realms-tool-btn").click();
  await expect(page.getByTestId("realms-panel")).toBeVisible();
  await shot(page, "settings");
  await page.keyboard.press("k");
  await expect(page.getByTestId("realms-panel")).toHaveCount(0);
  await makeRealms(page);
  await shot(page, "made");
  await page.keyboard.press("k");
  await expect(names(page)).toBeVisible();
  const farCities = await count(page, "cities");
  expect(farCities).toBeGreaterThan(5);
  expect(await count(page, "labels")).toBeGreaterThan(5);
  await shot(page, "world");

  // Closer views show more of the same map.
  await page.mouse.move(845, 370);
  for (const step of ["near", "nearer", "nearest"]) {
    for (let i = 0; i < 4; i++) await page.mouse.wheel(0, -200);
    await page.waitForTimeout(250);
    await shot(page, step);
  }
  expect(await count(page, "cities")).toBeGreaterThan(farCities);

  await page.getByTestId("reset-view-btn").click();
  await page.keyboard.press("g");
  await expect(map).toHaveAttribute("data-view-mode", "3d");
  await page.waitForTimeout(250);
  await shot(page, "globe");
  await page.mouse.move(640, 300);
  await page.mouse.down();
  await page.mouse.move(870, 200, { steps: 8 });
  await page.mouse.up();
  for (let i = 0; i < 2; i++) await page.getByTestId("zoom-in-btn").click();
  await page.waitForTimeout(250);
  await shot(page, "globe_near");

  await page.keyboard.press("g");
  await page.keyboard.press("l");
  await shot(page, "layers_popover");
  await page.getByTestId("layer-btn-population").click();
  await expect(map).toHaveAttribute("data-rendered-layer", "population");
  await page.keyboard.press("Escape");
  await shot(page, "population");

  await page.keyboard.press("l");
  await page.getByTestId("layer-btn-biome").click();
  await expect(map).toHaveAttribute("data-rendered-layer", "biome");
  await page.keyboard.press("Escape");
  await shot(page, "over_biomes");

  // Every part of the political map can be hidden.
  await page.keyboard.press("l");
  for (const key of ["borders", "routes", "cities", "labels"]) {
    await page.getByTestId(`overlay-btn-${key}`).click();
  }
  await expect(names(page)).toHaveCount(0);
  await page.keyboard.press("Escape");
  await shot(page, "hidden");
  expect(errors).toEqual([]);
});

/** Checks that no month is cut off beside the open panel. */
async function expectWholeTimeline(page: Page) {
  const slot = page.getByTestId("hud-center");
  expect(await slot.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  await expect(page.getByTestId("month-btn-11")).toBeInViewport({ ratio: 1 });
}

/** Checks that the tools (when visible) and the panel fit without overflowing in the smallest window. */
async function expectFitsSmallestWindow(page: Page, name: string, checkButton = "realms-generate") {
  const before = page.viewportSize();
  await page.setViewportSize({ width: 1024, height: 680 });
  await page.waitForTimeout(250);
  const footer = await page.locator("footer").boundingBox();
  const rail = page.getByTestId("realms-tool-rail");
  const ids = (await rail.count()) > 0 ? ["realms-tool-rail", checkButton] : [checkButton];
  for (const id of ids) {
    const box = await page.getByTestId(id).boundingBox();
    if (!footer || !box) throw new Error(`${id} is not on screen`);
    expect(box.y + box.height, `${id}, ${name}`).toBeLessThanOrEqual(footer.y - 12);
  }
  await expectPanelNoScroll(page, `${name}@1024`);
  await expectWholeTimeline(page);
  await shot(page, `smallest_${name}`);
  if (before) await page.setViewportSize(before);
}

/** Asserts that the Realms panel body fits inside the viewport with zero vertical scrolling. */
async function expectPanelNoScroll(page: Page, label: string) {
  const overflow = await page
    .getByTestId("realms-panel")
    .locator("div.overflow-y-auto")
    .evaluate((el) => el.scrollHeight - el.clientHeight);
  expect(overflow, `realms panel overflow (${label})`).toBeLessThanOrEqual(1);
}

/** The legend of a colour ramp leaves the least room for the timeline. */
async function expectTimelineBesideInspector(page: Page) {
  const map = page.getByTestId("map-webgl-canvas");
  const before = page.viewportSize();
  await page.keyboard.press("i");
  await expect(page.getByTestId("right-panel")).toBeVisible();
  await page.keyboard.press("l");
  await page.getByTestId("layer-btn-precipitation").click();
  await expect(map).toHaveAttribute("data-rendered-layer", "precipitation");
  await page.keyboard.press("Escape");
  await page.setViewportSize({ width: 1024, height: 680 });
  await page.waitForTimeout(250);
  await expectWholeTimeline(page);
  await shot(page, "smallest_inspector");
  if (before) await page.setViewportSize(before);
  await page.keyboard.press("k");
  await expect(map).toHaveAttribute("data-rendered-layer", "realms");
}

/** Middle of the map between the tool rail and the panel. */
const CLICK_AREA = { left: 120, right: 960, top: 120, bottom: 640 };

/** Clicks places on a grid until the panel shows a selection of the wanted kind. */
async function clickUntil(
  page: Page,
  kind: "city" | "realm" | "province",
  stepPx: number,
  { left, right, top, bottom } = CLICK_AREA,
) {
  const selection = page.getByTestId("realms-selection");
  for (let y = top; y < bottom; y += stepPx) {
    for (let x = left; x < right; x += stepPx) {
      await page.mouse.click(x, y);
      if ((await selection.count()) && (await selection.getAttribute("data-kind")) === kind) {
        return { x, y };
      }
    }
  }
  throw new Error(`found no ${kind}`);
}

test("selects cities, provinces, and realms and tells about them", async ({ page }) => {
  test.setTimeout(180_000);
  page.setDefaultTimeout(15_000);
  const errors = collectErrors(page);
  const map = await openSimulatedWorld(page);
  await simulate(page);
  await makeRealms(page);
  await expectFitsSmallestWindow(page, "made", "realms-overview");
  await page.getByTestId("realms-tab-generate").click();
  await expectFitsSmallestWindow(page, "generate", "realms-generate");
  await page.getByTestId("realms-tab-overview").click();
  await expectTimelineBesideInspector(page);
  const selection = page.getByTestId("realms-selection");
  const climate = page.getByTestId("realms-climate");

  // Leave Edit Realms to inspect read-only on the normal map.
  await page.keyboard.press("k");
  await expect(page.getByTestId("realms-panel")).toHaveCount(0);
  const at = await clickUntil(page, "realm", 60);
  const realm = await page.getByTestId("realms-selection-name").textContent();
  await expect(page.getByTestId("realms-edits")).toHaveCount(0);
  await expect(page.getByTestId("realms-rename")).toHaveCount(0);
  await expect(climate).toHaveCount(0);
  await shot(page, "select_realm");
  await page.mouse.click(at.x, at.y);
  await expect(selection).toHaveAttribute("data-kind", "province");
  await expect(selection.getByTestId("realms-link-realm")).toHaveText(realm ?? "");
  await expect(climate).toHaveCount(0);
  await shot(page, "select_province");

  await selection.getByTestId("realms-link-city").first().click();
  await expect(selection).toHaveAttribute("data-kind", "city");
  await expect(page.getByTestId("realms-city-reason").locator("p")).toHaveText(/[A-Za-z].+\./);
  await expect(climate.locator("svg")).toBeVisible();
  await shot(page, "select_city");
  // The symbol of a city on the map can be clicked as well.
  await page.keyboard.press("k");
  await expect(page.getByTestId("realms-panel")).toBeVisible();
  await expect(climate).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(selection).toHaveCount(0);
  await clickUntil(page, "city", 14);

  await page.keyboard.press("Escape");
  await page.keyboard.press("g");
  await expect(map).toHaveAttribute("data-view-mode", "3d");
  await clickUntil(page, "realm", 60);
  await shot(page, "select_globe");
  await page.keyboard.press("Escape");
  await page.keyboard.press("g");

  // Terrain edits leave the realms behind; a new simulation lets them catch up.
  await page.keyboard.press("1");
  await expect(page.getByTestId("realms-panel"), "brushes rest meanwhile").toBeVisible();
  await page.keyboard.press("k");
  await expect(page.getByTestId("realms-panel")).toHaveCount(0);
  await page.keyboard.press("1");
  await page.mouse.move(500, 380);
  await page.mouse.down();
  await page.mouse.move(560, 400, { steps: 5 });
  await page.mouse.up();
  await expect(page.getByTestId("realms-tool-btn-mark")).toBeVisible();
  await page.keyboard.press("k");
  await expect(page.getByTestId("realms-panel-outdated")).toBeVisible();
  await expect(page.getByTestId("realms-needs-simulation")).toBeVisible();
  await shot(page, "outdated");
  await expectFitsSmallestWindow(page, "outdated", "realms-panel-outdated");
  await page.getByTestId("realms-tab-generate").click();
  await expect(page.getByTestId("realms-generate")).toBeDisabled();
  await page.getByTestId("realms-tab-overview").click();
  await page.getByTestId("simulate-button").click();
  // The button waits for the new simulation.
  await expect(page.getByTestId("realms-update")).toBeEnabled({ timeout: 60_000 });
  await expectFitsSmallestWindow(page, "update", "realms-update");
  await page.getByTestId("realms-update").click();
  await expect(page.getByTestId("realms-panel-outdated")).toHaveCount(0, { timeout: 60_000 });
  await expect(map).toHaveAttribute("data-rendered-layer", "realms");
  expect(errors).toEqual([]);
});

interface SavedMeta {
  realms: { revision: number; city_count: number; next_ids: { city: number } };
  realms_undo_depth: number;
}
const savedMeta = async (page: Page) =>
  (await (await page.request.get(`${API}/meta`)).json()) as SavedMeta;

/** Waits for a change to the realms, and tells how long it took (`ms`). */
async function changeRealms(page: Page, act: () => Promise<unknown>): Promise<number> {
  const before = (await savedMeta(page)).realms.revision;
  const start = Date.now();
  await act();
  await expect
    .poll(async () => (await savedMeta(page)).realms.revision, { timeout: 60_000, intervals: [50] })
    .toBeGreaterThan(before);
  await expect(page.getByTestId("realms-progress")).toHaveCount(0);
  return Date.now() - start;
}

test("rearranges a realm that survives generating again", async ({ page }) => {
  test.setTimeout(180_000);
  page.setDefaultTimeout(15_000);
  const errors = collectErrors(page);
  await openSimulatedWorld(page);
  await simulate(page);
  await makeRealms(page);
  const name = page.getByTestId("realms-selection-name");
  const selection = page.getByTestId("realms-selection");
  const rename = async (text: string) => {
    await page.getByTestId("realms-rename").click();
    await page.getByTestId("realms-name-field").fill(text);
    await changeRealms(page, () => page.keyboard.press("Enter"));
    await expect(name).toHaveText(text);
  };

  // makeRealms leaves us right inside Edit Realms (Plate-style workflow).
  await expect(page.getByTestId("realms-tool-rail")).toBeVisible();
  await expect(page.getByTestId("realms-options-bar")).toBeVisible();

  // Away from the coast, where a new city falls to the realm that was clicked.
  const at = await clickUntil(page, "realm", 60, { ...CLICK_AREA, left: 540, top: 270 });
  await rename("Heronland");
  await expect(page.getByTestId("realms-kept-mark")).toBeVisible();
  await page.getByTestId("realms-color-trigger").click();
  await expect(page.getByTestId("realms-color-popover")).toBeVisible();
  await shot(page, "edit_realm_color");
  await changeRealms(page, () => page.getByTestId("realms-color-6").click());
  await changeRealms(page, () => page.getByTestId("realms-lock").click());
  await expect(page.getByTestId("realms-locked-mark")).toBeVisible();
  await expectPanelNoScroll(page, "edit_realm");
  await shot(page, "edit_realm");

  await page.mouse.click(at.x, at.y);
  await expect(selection).toHaveAttribute("data-kind", "province");
  await expectPanelNoScroll(page, "edit_province");
  await shot(page, "edit_province");
  await page.keyboard.press("a");
  await expect(page.getByTestId("realm-tool-hint")).toContainText("found a city");
  const tookMs = await changeRealms(page, () => page.mouse.click(at.x + 6, at.y + 6));
  console.log(`founding a city took ${tookMs} ms`);
  await expect(selection).toHaveAttribute("data-kind", "city");
  await page.keyboard.press("v");
  await rename("Heronsgate");
  await changeRealms(page, () => page.getByTestId("realms-make-capital").click());
  await expect(selection).toContainText("Capital of the realm");
  await expectPanelNoScroll(page, "edit_city");
  await shot(page, "edit_city");

  await page.keyboard.press("h");
  await expect(page.getByTestId("realm-tool-hint")).toContainText("Heronland");
  await shot(page, "hand_over");
  await page.keyboard.press("Escape");
  await page.getByTestId("realms-list-tab-cities").click();
  const cities = await selection.textContent();
  await page.getByTestId("realms-list-tab-provinces").click();
  const provinces = await selection.textContent();

  await page.keyboard.press("Escape");
  await expect(page.getByTestId("realms-kept")).toContainText(/Keeps \d+ cit(y|ies) and \d+ realms?/);
  await expectFitsSmallestWindow(page, "kept", "realms-kept");
  await page.getByTestId("realms-tab-generate").click();
  await page.locator("#realms-seed").fill("77");
  await changeRealms(page, () => page.getByTestId("realms-generate").click());
  await page.mouse.click(at.x + 6, at.y + 6);
  await expect(name).toHaveText("Heronsgate");
  await selection.getByTestId("realms-link-realm").click();
  await expect(name).toHaveText("Heronland");
  await page.getByTestId("realms-list-tab-cities").click();
  await expect(page.getByTestId("realms-link-city").first()).toHaveText("Heronsgate");
  expect(cities).toContain("Heronsgate");
  await page.getByTestId("realms-list-tab-provinces").click();
  const listed = (text: string | null) => /Provinces \(\d+\)/.exec(text ?? "")?.[0];
  expect(listed(await selection.textContent())).toBe(listed(provinces));
  await shot(page, "edit_survives");

  // Undo goes back through all of it, and leaves the terrain alone.
  const depth = (await savedMeta(page)).realms_undo_depth;
  expect(depth).toBeGreaterThan(5);
  await page.getByTestId("undo-btn").click();
  await expect.poll(async () => (await savedMeta(page)).realms_undo_depth).toBe(depth - 1);
  await page.getByTestId("redo-btn").click();
  await expect.poll(async () => (await savedMeta(page)).realms_undo_depth).toBe(depth);
  await page.getByTestId("realms-done-editing").click();
  await expect(page.getByTestId("realms-tool-rail")).toHaveCount(0);
  await expect(page.getByTestId("undo-btn")).toBeDisabled();
  expect(errors).toEqual([]);
});
