import { mkdirSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);
const API = "http://127.0.0.1:41731/api/world";

/** Plates are what New Project opens on. */
async function openNewProject(page: Page) {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/");
  await expect(page.getByTestId("welcome-modal")).toBeVisible();
  await page.getByRole("button", { name: "New Project…" }).click();
  await expect(page.getByTestId("tectonic-preview-status")).toHaveText("71% ocean");
}

const previewPixels = (page: Page) =>
  page
    .getByTestId("tectonic-preview-canvas")
    .evaluate((canvas: HTMLCanvasElement) => canvas.toDataURL());

const shot = (page: Page, name: string) =>
  page.screenshot({ path: path.join(SCREENSHOT_DIR, `tectonics-${name}.png`) });

test.describe("Plate tectonic worlds", () => {
  test.beforeAll(() => mkdirSync(SCREENSHOT_DIR, { recursive: true }));

  test("previews the layout while its controls change", async ({ page }) => {
    await openNewProject(page);
    await shot(page, "land");
    const land = await previewPixels(page);

    await page.getByTestId("tectonic-view-provinces").click();
    await expect(page.getByText("Ancient shield")).toBeVisible();
    await shot(page, "provinces");
    await page.getByTestId("tectonic-view-plates").click();
    await expect(page.getByText("Spreading")).toBeVisible();
    await shot(page, "plates");
    await page.getByTestId("tectonic-view-land").click();
    expect(await previewPixels(page)).toBe(land);

    await page.getByTestId("tectonic-archetype-oceanic").click();
    await expect(page.getByTestId("tectonic-preview-status")).toHaveText("88% ocean");
    expect(await previewPixels(page)).not.toBe(land);

    await page.getByRole("slider", { name: "Ocean Coverage" }).press("Home");
    await expect(page.getByTestId("tectonic-preview-status")).toHaveText("40% ocean");
    await page.getByTestId("tectonic-reset").click();
    await expect(page.getByTestId("tectonic-preview-status")).toHaveText("88% ocean");
    await expect(page.getByTestId("tectonic-reset")).toHaveCount(0);

    await page.getByTestId("tectonic-seed").fill("not a seed");
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByText("The seed must be a non-negative whole number.")).toBeVisible();
  });

  test("shows named stages and cancels without touching the open project", async ({ page }) => {
    await openNewProject(page);
    const before: unknown = await (await page.request.get(`${API}/meta`)).json();
    await page.getByTestId("project-name-input").fill("Never Finished");
    await page.getByTestId("tectonic-archetype-colliding").click();
    await page.getByTestId("res-btn-4096").click();
    await page.getByTestId("create-world-submit-btn").click();

    const progress = page.getByTestId("world-build-progress");
    await expect(progress).toContainText("Raising and wearing down mountains", { timeout: 30_000 });
    await expect(progress).toContainText("Step 2 of 3");
    await shot(page, "progress");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("new-world-modal")).toBeVisible();

    await page.getByTestId("cancel-world-build-btn").click();
    await expect(progress).toHaveCount(0, { timeout: 30_000 });
    // The dialog is back as it was, and the engine still holds the same world.
    await expect(page.getByTestId("project-name-input")).toHaveValue("Never Finished");
    await expect(page.getByTestId("tectonic-archetype-colliding")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(await (await page.request.get(`${API}/meta`)).json()).toEqual(before);
  });

  test("creates and simulates a world with the previewed ocean share", async ({ page }) => {
    await openNewProject(page);
    await page.getByTestId("project-name-input").fill("Plate World");
    await page.getByTestId("auto-simulate-checkbox").check();
    await page.getByTestId("create-world-submit-btn").click();
    await expect(page.getByTestId("new-world-modal")).toHaveCount(0, { timeout: 60_000 });

    const meta = (await (await page.request.get(`${API}/meta`)).json()) as {
      name: string;
      land_fraction: number;
    };
    expect(meta.name).toBe("Plate World");
    expect(meta.land_fraction).toBeCloseTo(0.29, 2);
    await shot(page, "created");
    await expect(page.getByTestId("map-webgl-canvas")).toHaveAttribute(
      "data-rendered-layer",
      "biome",
      { timeout: 60_000 },
    );
    await shot(page, "simulated");
  });

  test("shows progress for a sample world and keeps the open one on cancel", async ({ page }) => {
    await page.goto("/");
    await expect(page.getByTestId("welcome-modal")).toBeVisible();
    const before: unknown = await (await page.request.get(`${API}/meta`)).json();
    await page.getByTestId("welcome-sample-earth-like").click();

    const card = page.getByTestId("world-build-card");
    await expect(card).toContainText("Raising and wearing down mountains", { timeout: 30_000 });
    await shot(page, "sample-progress");
    await card.getByRole("button", { name: "Cancel" }).click();
    await expect(card).toHaveCount(0, { timeout: 30_000 });
    expect(await (await page.request.get(`${API}/meta`)).json()).toEqual(before);
  });
});
