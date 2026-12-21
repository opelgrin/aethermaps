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
  toggleUnitSystem: () => void;
} {
  const [unitSystem, setUnitSystem] = useState<UnitSystem>(readStoredUnitSystem);

  const toggleUnitSystem = useCallback(() => {
    const next: UnitSystem = unitSystem === "metric" ? "imperial" : "metric";
    persistUnitSystem(next);
    setUnitSystem(next);
  }, [unitSystem]);

  return { unitSystem, toggleUnitSystem };
}

/** Reads the active display unit system (`"metric"` default outside a provider). */
export function useUnitSystem(): UnitSystem {
  return useContext(UnitSystemContext);
}
