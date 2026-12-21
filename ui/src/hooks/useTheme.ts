import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

import {
  applyThemePreference,
  getSystemTheme,
  persistThemePreference,
  readStoredThemePreference,
  subscribeSystemTheme,
} from "../lib/theme";
import type { ResolvedTheme, ThemePreference } from "../lib/theme";

/** The stored theme preference resolved against the live OS theme, plus a dark/light toggle. */
export function useTheme(): { theme: ResolvedTheme; toggleTheme: () => void } {
  const [preference, setPreference] = useState<ThemePreference>(readStoredThemePreference);
  const systemTheme = useSyncExternalStore(subscribeSystemTheme, getSystemTheme);
  const theme = preference === "system" ? systemTheme : preference;

  // `theme` is a dependency so that an OS theme change re-applies `color-scheme`.
  useEffect(() => {
    applyThemePreference(preference);
  }, [preference, theme]);

  const toggleTheme = useCallback(() => {
    const next: ResolvedTheme = theme === "dark" ? "light" : "dark";
    persistThemePreference(next);
    setPreference(next);
  }, [theme]);

  return { theme, toggleTheme };
}
