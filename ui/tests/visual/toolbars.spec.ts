import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

const shot = (page: Page, name: string) =>
  page.screenshot({ path: path.join(SCREENSHOT_DIR, `toolbars_${name}.png`), animations: "disabled" });

const BRUSHES = ["raise", "lower", "set_altitude", "flatten", "smooth", "mountain_ridge", "erode"];

test.describe("Options bar of the brushes", () => {
  test.beforeAll(() => mkdirSync(SCREENSHOT_DIR, { recursive: true }));

  test.beforeEach(async ({ page }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/?skipWelcome=1&glReadback=1");
    await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute(
      "data-rendered-layer",
      "elevation",
    );
  });

  test("puts a brush down by its key, its button, and the bar", async ({ page }) => {
    const bar = page.getByTestId("brush-options-bar");
    const [raise, hand] = [page.getByTestId("tool-btn-raise"), page.getByTestId("tool-btn-inspect")];
    const putDown = [
      () => page.keyboard.press("1"),
      () => page.keyboard.press("v"),
      () => page.keyboard.press("Escape"),
      () => raise.click(),
      () => page.getByTestId("put-down-tool-btn").click(),
    ];
    for (const act of putDown) {
      await page.keyboard.press("1");
      await expect(bar).toBeVisible();
      await act();
      await expect(bar).toHaveCount(0);
      await expect(hand).toHaveAttribute("aria-pressed", "true");
    }
    // Another brush takes the place of the one in hand.
    await page.keyboard.press("1");
    await page.keyboard.press("2");
    await expect(page.getByTestId("tool-btn-lower")).toHaveAttribute("aria-pressed", "true");
  });

  test("shows the full width of the ground that a brush reaches", async ({ page }) => {
    await page.keyboard.press("1");
    const width = page.getByRole("slider", { name: "Width" });
    await expect(width).toHaveAttribute("aria-valuenow", "700");
    await expect(page.getByTestId("brush-options-bar")).toContainText("700km");
    const canvas = await page.getByTestId("map-webgl-canvas").boundingBox();
    if (!canvas) throw new Error("the map is not on screen");
    await width.press("End");
    await page.mouse.move(canvas.x + canvas.width / 2, canvas.y + canvas.height / 2);
    // The map is as wide as the equator is long, and repeats sideways, so its rings are measured
    // from north to south.
    const ring = await page.getByTestId("brush-ring").locator("path").last().boundingBox();
    const reachKm = ((ring?.height ?? 0) / canvas.width) * 40_030;
    expect(Math.abs(reachKm - 3600)).toBeLessThan(200);
  });

  test("keeps every control in sight, however little room there is", async ({ page }) => {
    const bar = page.getByTestId("brush-options-bar");
    const heights: Partial<Record<string, number[]>> = {};
    for (const [name, width, panel] of [
      ["normal", 1280, false],
      ["normal_panel", 1280, true],
      ["small", 1024, false],
      ["small_panel", 1024, true],
    ] as const) {
      await page.setViewportSize({ width, height: 680 });
      if (panel !== (await page.getByTestId("right-panel").isVisible())) {
        await page.keyboard.press("i");
      }
      await page.waitForTimeout(250);
      heights[name] = [];
      for (const kind of BRUSHES) {
        await page.getByTestId(`tool-btn-${kind}`).click();
        const outer = await bar.boundingBox();
        if (!outer) throw new Error("the bar is not on screen");
        for (const control of await bar.locator("button, [role=slider]").all()) {
          const box = await control.boundingBox();
          expect(box && box.x >= outer.x && box.x + box.width <= outer.x + outer.width).toBe(true);
          expect(box && box.y + box.height <= outer.y + outer.height).toBe(true);
        }
        expect(await bar.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
        heights[name].push(Math.round(outer.height));
        if (kind === "set_altitude" || kind === "erode") await shot(page, `${name}_${kind}`);
      }
    }
    const oneRow = (kinds: number[] | undefined) => kinds?.every((height) => height < 45);
    expect([heights.normal, heights.normal_panel, heights.small].every(oneRow)).toBe(true);
    // The two brushes with a setting of their own take a second row there.
    expect(heights.small_panel?.filter((height) => height > 45)).toHaveLength(2);
  });
});
