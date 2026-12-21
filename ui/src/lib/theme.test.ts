import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  applyThemePreference,
  initTheme,
  persistThemePreference,
  readStoredThemePreference,
  resolveTheme,
  THEME_STORAGE_KEY,
} from "./theme";

function mockMatchMedia(prefersLight: boolean): void {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("light") ? prefersLight : !prefersLight,
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(),
    onchange: null,
  }));
}

describe("theme helpers", () => {
  beforeEach(() => {
    window.localStorage.clear();
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.style.colorScheme = "";
    mockMatchMedia(false);
  });

  it("falls back to dark when OS preference is unknown or dark", () => {
    expect(readStoredThemePreference()).toBe("system");
    expect(resolveTheme("system")).toBe("dark");
    const state = initTheme();
    expect(state).toEqual({ preference: "system", resolved: "dark" });
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
    expect(document.documentElement.style.colorScheme).toBe("dark");
  });

  it("follows OS light preference when no manual override is stored", () => {
    mockMatchMedia(true);
    const state = initTheme();
    expect(state).toEqual({ preference: "system", resolved: "light" });
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
    expect(document.documentElement.style.colorScheme).toBe("light");
  });

  it("persists and applies explicit dark/light overrides over OS preference", () => {
    mockMatchMedia(true);
    persistThemePreference("dark");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
    expect(initTheme()).toEqual({ preference: "dark", resolved: "dark" });
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");

    persistThemePreference("light");
    applyThemePreference("light");
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    expect(document.documentElement.style.colorScheme).toBe("light");
  });
});
