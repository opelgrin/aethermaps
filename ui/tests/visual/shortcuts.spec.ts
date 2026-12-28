import path from "node:path";
import { expect, test } from "@playwright/test";

const PLATFORMS = [
  {
    name: "macos",
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
    saveAll: "⌘N / ⌘O / ⌘S",
    redo: "⇧⌘Z",
    foreign: /Ctrl/,
  },
  {
    name: "windows",
    userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
    saveAll: "Ctrl+N / Ctrl+O / Ctrl+S",
    redo: "Ctrl+Y",
    foreign: /[⌘⇧]/,
  },
  {
    name: "linux",
    userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15",
    saveAll: "Ctrl+N / Ctrl+O / Ctrl+S",
    redo: "Ctrl+Shift+Z",
    foreign: /[⌘⇧]/,
  },
] as const;

for (const { name, userAgent, saveAll, redo, foreign } of PLATFORMS) {
  test.describe(name, () => {
    test.use({ userAgent });

    test(`shows ${name} shortcuts in menus, tooltips and the guide`, async ({ page }) => {
      const capture = (view: string) =>
        page.screenshot({
          path: path.resolve(
            import.meta.dirname,
            "../../../target/agent-reports/ui-visual",
            `shortcuts_${name}_${view}.png`,
          ),
        });

      await page.goto("/");
      await expect(page.getByTestId("welcome-modal")).toBeVisible();
      await expect(page.getByTestId("welcome-modal")).not.toContainText(foreign);
      await capture("welcome");

      await page.goto("/?skipWelcome=1");
      await expect(page.getByTestId("redo-btn")).toHaveAttribute(
        "title",
        `Redo terrain edit (${redo})`,
      );
      await page.getByTestId("app-menu-btn").click();
      await expect(page.getByTestId("app-menu-dropdown")).not.toContainText(foreign);
      await capture("menu");
      await page.keyboard.press("Escape");

      await page.getByTestId("shortcuts-help-btn").click();
      const guide = page.getByTestId("shortcuts-modal");
      await expect(guide).toContainText(saveAll);
      await expect(guide).toContainText(redo);
      await expect(guide).not.toContainText(foreign);
      await capture("guide");
    });
  });
}
