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
