import { describe, expect, it } from "vitest";

import { detectPlatform } from "./platform";
import type { Platform } from "./platform";
import { SHORTCUT_IDS, matchShortcut, shortcutLabel } from "./shortcuts";

const PLATFORMS: readonly Platform[] = ["macos", "windows", "linux"];

/** Presses exactly what a label tells the user to press. */
function pressLabel(label: string): KeyboardEvent {
  const key = label.replace(/^⇧?⌘|^Ctrl\+(Shift\+)?/, "");
  return new KeyboardEvent("keydown", {
    key: key === "↵" ? "Enter" : key,
    metaKey: label.includes("⌘"),
    ctrlKey: label.includes("Ctrl"),
    shiftKey: /⇧|Shift/.test(label),
  });
}

describe("platform detection", () => {
  it("recognises the desktop webview user agents", () => {
    expect(detectPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)")).toBe("macos");
    expect(detectPlatform("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).toBe("windows");
    expect(detectPlatform("Mozilla/5.0 (X11; Linux x86_64)")).toBe("linux");
  });
});

describe("shortcut labels", () => {
  it("follows each platform's notation", () => {
    const labels = (platform: Platform) =>
      (["file.save_as", "edit.redo", "world.simulate", "app.preferences"] as const).map((id) =>
        shortcutLabel(id, platform),
      );
    expect(labels("macos")).toEqual(["⇧⌘S", "⇧⌘Z", "⌘↵", "⌘,"]);
    expect(labels("windows")).toEqual(["Ctrl+Shift+S", "Ctrl+Y", "Ctrl+Enter", "Ctrl+,"]);
    expect(labels("linux")).toEqual(["Ctrl+Shift+S", "Ctrl+Shift+Z", "Ctrl+Enter", "Ctrl+,"]);
  });

  it.each(PLATFORMS)("advertises unique keys that trigger their own action on %s", (platform) => {
    const labels = SHORTCUT_IDS.map((id) => shortcutLabel(id, platform));
    expect(new Set(labels).size).toBe(SHORTCUT_IDS.length);
    expect(labels.map((label) => matchShortcut(pressLabel(label)))).toEqual(SHORTCUT_IDS);
  });

  it("ignores unmodified keys and extra modifiers", () => {
    expect(matchShortcut(new KeyboardEvent("keydown", { key: "s" }))).toBeNull();
    expect(
      matchShortcut(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, altKey: true })),
    ).toBeNull();
  });
});
