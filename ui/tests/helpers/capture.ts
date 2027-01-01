import { mkdirSync } from "node:fs";
import path from "node:path";
import type { Locator, Page } from "@playwright/test";

export const CAPTURE_ENABLED = process.env.AETHER_CAPTURE === "1";
export const SCREENSHOT_DIR = path.resolve(
  import.meta.dirname,
  "../../../target/agent-reports/ui-visual",
);

let dirReady = false;

function ensureDir(): void {
  if (!dirReady) {
    mkdirSync(SCREENSHOT_DIR, { recursive: true });
    dirReady = true;
  }
}

/** Saves a PNG only when `AETHER_CAPTURE=1` so assertion runs stay fast across machines. */
export async function capture(target: Page | Locator, name: string): Promise<void> {
  if (!CAPTURE_ENABLED) return;
  ensureDir();
  const filename = name.endsWith(".png") ? name : `${name}.png`;
  await target.screenshot({
    path: path.join(SCREENSHOT_DIR, filename),
    animations: "disabled",
  });
}
