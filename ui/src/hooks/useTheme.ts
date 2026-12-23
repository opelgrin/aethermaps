import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

import {
  applyThemePreference,
  getSystemTheme,
  persistThemePreference,
  readStoredThemePreference,
  subscribeSystemTheme,
} from "../lib/theme";
import type { ThemePreference } from "../lib/theme";

/** The stored theme preference resolved against the live OS theme, plus the explicit choice. */
export function useTheme() {
  const [preference, setPreference] = useState<ThemePreference>(readStoredThemePreference);
  const systemTheme = useSyncExternalStore(subscribeSystemTheme, getSystemTheme);
  const theme = preference === "system" ? systemTheme : preference;

  // `theme` is a dependency so that an OS theme change re-applies `color-scheme`.
  useEffect(() => {
    applyThemePreference(preference);
  }, [preference, theme]);

  const changeTheme = useCallback((next: ThemePreference) => {
    persistThemePreference(next);
    setPreference(next);
  }, []);

  return { theme, preference, changeTheme };
}
