import { createContext, useCallback, useContext, useState } from "react";

import {
  persistUnitSystem,
  readStoredUnitSystem,
  type UnitSystem,
} from "../lib/units";

export const UnitSystemContext = createContext<UnitSystem>("metric");

/** Top-level unit system state persisted in `localStorage`. */
export function useUnitSystemState(): {
  unitSystem: UnitSystem;
  setUnitSystem: (next: UnitSystem) => void;
  toggleUnitSystem: () => void;
} {
  const [unitSystem, setUnitSystemRaw] = useState<UnitSystem>(readStoredUnitSystem);

  const setUnitSystem = useCallback((next: UnitSystem) => {
    persistUnitSystem(next);
    setUnitSystemRaw(next);
  }, []);

  const toggleUnitSystem = useCallback(() => {
    setUnitSystemRaw((prev) => {
      const next: UnitSystem = prev === "metric" ? "imperial" : "metric";
      persistUnitSystem(next);
      return next;
    });
  }, []);

  return { unitSystem, setUnitSystem, toggleUnitSystem };
}

/** Reads the active display unit system (`"metric"` default outside a provider). */
export function useUnitSystem(): UnitSystem {
  return useContext(UnitSystemContext);
}
