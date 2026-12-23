import path from "node:path";
import { expect, test } from "@playwright/test";

test("preferences persist locally, report graphics and restore defaults", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/?skipWelcome=1");
  await page.getByTestId("app-menu-btn").click();
  await page.getByTestId("menu-preferences").click();
  const dialog = page.getByRole("dialog", { name: "Preferences" });
  const capture = (name: string) =>
    dialog.screenshot({
      path: path.resolve(
        import.meta.dirname,
        "../../../target/agent-reports/ui-visual",
        name + ".png",
      ),
    });
  const width = dialog.getByLabel("Remember panel width");
  const welcome = dialog.getByLabel("Show welcome screen on startup");
  await capture("preferences_general");
  await width.uncheck();
  await welcome.uncheck();
  await dialog.getByRole("tab", { name: "Appearance" }).click();
  await dialog.getByText("Light", { exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await capture("preferences_appearance");
  await dialog.getByRole("tab", { name: "Rendering" }).click();
  await expect(dialog).toContainText("WebGL 2");
  await capture("preferences_rendering");
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await page.goto("/");
  await expect(page.getByTestId("app-menu-btn")).toBeVisible();
  await expect(page.getByTestId("welcome-modal")).toBeHidden();
  await page.keyboard.press("Control+,");
  await expect(width).not.toBeChecked();
  await expect(welcome).not.toBeChecked();
  await dialog.getByText("Restore defaults").click();
  await expect(width).toBeChecked();
  await expect(welcome).toBeChecked();
  await expect(page.locator("html")).not.toHaveAttribute("data-theme");
  await dialog.getByText("Done").click();
  await page.reload();
  await expect(page.getByTestId("welcome-modal")).toBeVisible();
});

test("quality controls resize the map, adapt to dragging and persist", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 600 });
  await page.goto("/?skipWelcome=1&glReadback=1");
  const canvas = page.getByTestId("map-webgl-canvas");
  const dialog = page.getByRole("dialog", { name: "Preferences" });
  const open = async () => {
    await page.keyboard.press("Control+,");
    await dialog.getByRole("tab", { name: "Rendering" }).click();
  };
  const drag = async (target: number) => {
    await page.mouse.move(450, 300);
    await page.mouse.down();
    await page.mouse.move(480, 300);
    await expect(canvas).toHaveAttribute("width", String(target));
    await page.mouse.up();
    await expect(canvas).toHaveAttribute("width", "1800");
  };
  await expect(canvas).toBeVisible();
  await open();
  for (const [quality, width] of [
    ["Performance", 900],
    ["Balanced", 1350],
    ["High", 1800],
  ] as const) {
    await dialog.getByText(quality, { exact: true }).click();
    await expect(canvas).toHaveAttribute("width", String(width));
    await expect(dialog.getByText("Graphics information")).toContainText(String(width));
    expect((await canvas.boundingBox())?.width).toBe(900);
  }
  await dialog.getByText("Done").click();
  await drag(900);
  await open();
  await expect(dialog.getByRole("radio", { name: "Scientific" })).toBeChecked();
  await dialog.getByText("Cartographic", { exact: true }).click();
  await dialog.getByRole("checkbox", { name: /Adaptive quality/ }).uncheck();
  await page.keyboard.press("Escape");
  await page.reload();
  await expect(canvas).toHaveAttribute("width", "1800");
  await drag(1800);
  await open();
  await expect(dialog.getByRole("radio", { name: "Cartographic" })).toBeChecked();
  await expect(dialog.getByRole("radio", { name: "High" })).toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: /Adaptive quality/ })).not.toBeChecked();
  await dialog.getByText("Restore defaults").click();
  await expect(dialog.getByRole("radio", { name: "Scientific" })).toBeChecked();
  await expect(dialog.getByRole("radio", { name: "Auto" })).toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: /Adaptive quality/ })).toBeChecked();
});
