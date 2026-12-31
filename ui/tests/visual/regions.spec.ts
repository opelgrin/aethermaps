import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

import { DEFAULT_REGION, DEFAULT_TECTONIC_PARAMS } from "../../src/lib/engine.generated";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);
const API = "http://127.0.0.1:41731/api/world";

const shot = (page: Page, name: string) =>
  page.screenshot({
    path: path.join(SCREENSHOT_DIR, `regions_${name}.png`),
    animations: "disabled",
  });

async function createWorld(page: Page) {
  const created = await page.request.post(`${API}/new`, {
    data: {
      mode: "tectonic",
      name: "Regions",
      width: 1024,
      height: 512,
      tectonics: { ...DEFAULT_TECTONIC_PARAMS, layout_seed: 2, detail_seed: 2 },
    },
  });
  expect(await created.text()).toContain('"complete"');
}

/** Position on the page of a place on the world map, with the whole map in view. */
async function onMap(page: Page, lat: number, lon: number) {
  const box = await page.getByTestId("map-webgl-canvas").boundingBox();
  if (!box) throw new Error("the map is not on screen");
  const halfLon = Math.max(180, (90 * box.width) / box.height) * 1.03;
  const pxPerDeg = box.width / (2 * halfLon);
  return { x: box.x + box.width / 2 + lon * pxPerDeg, y: box.y + box.height / 2 - lat * pxPerDeg };
}

async function drag(page: Page, from: { x: number; y: number }, to: { x: number; y: number }) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 12 });
  await page.mouse.up();
}

async function frame(page: Page) {
  const g = page.getByTestId("region-frame");
  const number = async (name: string) => Number(await g.getAttribute(name));
  return {
    lat: await number("data-lat"),
    lon: await number("data-lon"),
    width: await number("data-width-km"),
    height: await number("data-height-km"),
  };
}

async function gripAt(page: Page, east: number, north: number) {
  const box = await page.getByTestId(`region-grip-${east}:${north}`).boundingBox();
  if (!box) throw new Error("the grip is not on screen");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

test.describe("Regional maps", () => {
  test.beforeEach(({ page }) => page.setDefaultTimeout(8_000));

  test("picks a place, makes the map, and shows it", async ({ page }) => {
    test.setTimeout(180_000);
    const errors: string[] = [];
    page.on("console", (message) => {
      if (message.type() === "error") errors.push(message.text());
    });
    await createWorld(page);
    await page.goto("/?skipWelcome=1&glReadback=1");
    await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute("data-rendered-layer", "elevation");

    // Maps require a simulated world, so the tool stays unavailable until Simulate runs.
    await expect(page.getByTestId("region-tool-btn")).toBeDisabled();
    await page.keyboard.press("r");
    await expect(page.getByTestId("region-setup-panel")).toHaveCount(0);

    await page.getByTestId("simulate-button").click();
    await expect(page.getByTestId("region-tool-btn")).toBeEnabled({ timeout: 60_000 });

    await page.keyboard.press("r");
    await expect(page.getByTestId("region-setup-panel")).toBeVisible();
    await shot(page, "01_tool");

    await drag(page, await onMap(page, 45, -30), await onMap(page, 30, -12));
    const drawn = await frame(page);
    expect(drawn.width).toBeGreaterThan(1300);
    expect(drawn.height).toBeGreaterThan(1300);
    await shot(page, "02_frame");

    // The opposite corner stays where it is while one is dragged.
    const fixed = await gripAt(page, -1, 1);
    const corner = await gripAt(page, 1, -1);
    await drag(page, corner, { x: corner.x - 14, y: corner.y - 16 });
    const smaller = await frame(page);
    expect(smaller.width).toBeLessThan(drawn.width);
    expect(smaller.height).toBeLessThan(drawn.height);
    const after = await gripAt(page, -1, 1);
    expect(Math.hypot(after.x - fixed.x, after.y - fixed.y)).toBeLessThan(2);

    const middle = await onMap(page, smaller.lat, smaller.lon);
    await drag(page, middle, { x: middle.x + 30, y: middle.y });
    const moved = await frame(page);
    expect(moved.width).toBe(smaller.width);
    expect(moved.lon).toBeGreaterThan(smaller.lon + 5);

    await expect(page.getByTestId("region-needs-simulation")).toHaveCount(0);
    await expect(page.getByTestId("region-create")).toBeEnabled();

    await page.keyboard.press("Escape");
    await expect(page.getByTestId("region-frame")).toHaveCount(0);
    const place = await onMap(page, 7, -30);
    await page.mouse.click(place.x, place.y);
    expect(await frame(page)).toMatchObject({
      width: DEFAULT_REGION.width_km,
      height: DEFAULT_REGION.height_km,
    });
    await page.getByTestId("region-zoom-to-frame").click();
    await shot(page, "04_zoomed");
    await page.getByTestId("region-width_km").fill("700");
    await page.getByTestId("region-width_km").press("Enter");
    await page.getByTestId("region-height_km").fill("520");
    await page.getByTestId("region-height_km").press("Enter");
    expect(await frame(page)).toMatchObject({ width: 700, height: 520 });
    await page.keyboard.press("g");
    await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute("data-view-mode", "3d");
    await page.waitForTimeout(300);
    await shot(page, "05_globe");
    await page.keyboard.press("g");

    await page.getByTestId("region-name").fill("Westmark");
    await page.getByTestId("region-variation").fill("7");
    await page.getByTestId("region-create").click();
    await expect(page.getByTestId("region-title")).toHaveText("Westmark", { timeout: 60_000 });
    const canvas = page.getByTestId("region-canvas");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");
    await page.waitForTimeout(400);
    await shot(page, "06_biome");

    await page.keyboard.press("l");
    await expect(page.getByTestId("layer-btn-sst")).toHaveCount(0);
    await shot(page, "07_layers");
    await page.getByTestId("layer-btn-elevation").click();
    await page.keyboard.press("Escape");
    await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
    await shot(page, "08_elevation");

    const box = await canvas.boundingBox();
    if (!box) throw new Error("the region is not on screen");
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    await page.mouse.move(x, y);
    for (let i = 0; i < 5; i++) await page.mouse.wheel(0, -260);
    await page.waitForTimeout(400);
    await shot(page, "09_close");
    await page.mouse.click(x + 40, y + 30);
    await expect(page.getByTestId("region-inspector").getByTestId("cell-inspector")).toBeVisible();
    await shot(page, "10_inspector");

    await page.keyboard.press("0");
    await page.keyboard.press("l");
    await page.getByTestId("layer-btn-temperature").click();
    await page.keyboard.press("Escape");
    await page.getByTestId("month-btn-0").click();
    await expect(canvas).toHaveAttribute("data-rendered-month", "0");
    await shot(page, "11_january");

    // An open map is exported in place of the world.
    await page.getByTestId("export-btn").click();
    await expect(page.getByTestId("export-modal")).toContainText("Export Westmark");
    const download = page.waitForEvent("download");
    await page.getByTestId("export-submit-btn").click();
    expect((await download).suggestedFilename()).toMatch(/^westmark.*\.png$/i);
    await expect(page.getByTestId("export-success-banner")).toBeVisible();
    await shot(page, "13_export");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("export-modal")).toHaveCount(0);

    // The map is still there after a look at the world.
    await page.getByTestId("region-back-btn").click();
    await expect(page.getByTestId("region-view")).toHaveCount(0);
    await page.keyboard.press("r");
    await shot(page, "12_existing");
    await page.getByTestId("region-open").click();
    await expect(page.getByTestId("region-title")).toHaveText("Westmark");
    expect(errors).toEqual([]);
  });

  test("draws frames anywhere, and lakes and coasts within them", async ({ page }) => {
    test.setTimeout(90_000);
    await page.addInitScript(() => localStorage.setItem("aethermaps.theme", "dark"));
    await createWorld(page);
    const params = (await (await page.request.get(`${API}/meta`)).json()).params;
    const simulated = await page.request.post(`${API}/simulate`, {
      data: { params, sim_width: 180, sim_height: 90 },
    });
    expect(simulated.ok()).toBe(true);
    await page.goto("/?skipWelcome=1");
    await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute("data-rendered-layer", /./);
    await page.keyboard.press("r");

    // Across the date line, after the right button has moved it to the middle.
    const [start, end] = [await onMap(page, -60, 90), await onMap(page, -60, -90)];
    await page.mouse.move(start.x, start.y);
    await page.mouse.down({ button: "right" });
    await page.mouse.move(end.x, end.y, { steps: 6 });
    await page.mouse.up({ button: "right" });
    await drag(page, await onMap(page, 50, -8), await onMap(page, 38, 6));
    expect(Math.abs((await frame(page)).lon)).toBeGreaterThan(172);
    await shot(page, "20_date_line");
    await page.keyboard.press("Escape");
    // Around a pole.
    const place = await onMap(page, 87, 20);
    await page.mouse.click(place.x, place.y);
    await page.getByTestId("region-width_km").fill("1800");
    await page.getByTestId("region-width_km").press("Enter");
    await page.getByTestId("region-height_km").fill("1500");
    await page.getByTestId("region-height_km").press("Enter");
    await shot(page, "21_pole");
    await page.keyboard.press("g");
    await page.getByTestId("region-zoom-to-frame").click();
    await page.waitForTimeout(300);
    await shot(page, "22_pole_globe");
    await page.keyboard.press("g");

    const spots = [
      { name: "Lakes", lat: 62, lon: -120, width: 900, height: 650 },
      { name: "Coast", lat: 23, lon: -45, width: 380, height: 280 },
    ];
    for (const { name, lat, lon, width, height } of spots) {
      const made = await page.request.post("http://127.0.0.1:41731/api/region/new", {
        data: {
          name,
          center_lat_deg: lat,
          center_lon_deg: lon,
          width_km: width,
          height_km: height,
          variation: 3,
          ruggedness: 1,
        },
      });
      expect(await made.text()).toContain('"meta"');
      await page.reload();
      await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute("data-rendered-layer", /./);
      await page.keyboard.press("r");
      await page.getByRole("button", { name, exact: true }).click();
      const canvas = page.getByTestId("region-canvas");
      await expect(canvas).toHaveAttribute("data-rendered-layer", "elevation");
      await page.waitForTimeout(400);
      await shot(page, `23_${name}_elevation`);
      await page.keyboard.press("l");
      await page.getByTestId("layer-btn-biome").click();
      await page.keyboard.press("Escape");
      await expect(canvas).toHaveAttribute("data-rendered-layer", "biome");
      const box = await canvas.boundingBox();
      if (!box) throw new Error("the region is not on screen");
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      for (let i = 0; i < 4; i++) await page.mouse.wheel(0, -260);
      await page.waitForTimeout(400);
      await shot(page, `24_${name}_biome_close`);
    }

    // The smallest window of the app.
    await page.setViewportSize({ width: 1024, height: 680 });
    await page.keyboard.press("i");
    await expect(page.getByTestId("region-inspector")).toBeVisible();
    await page.waitForTimeout(300);
    await shot(page, "30_small_view");
    await page.keyboard.press("r");
    await page.keyboard.press("r");
    const spot = await onMap(page, 10, -40);
    await page.mouse.click(spot.x, spot.y);
    await expect(page.getByTestId("region-create")).toBeInViewport({ ratio: 1 });
    await shot(page, "31_small_pick");
  });
});
