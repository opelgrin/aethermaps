import { createContext, useCallback, useContext, useState } from "react";

import {
  persistUnitSystem,
  readStoredUnitSystem,
  type UnitSystem,
} from "../lib/units";

export const UnitSystemContext = createContext<UnitSystem>("metric");

/** Top-level unit system state persisted in `localStorage`. */
export function useUnitSystemState() {
  const [unitSystem, setUnitSystem] = useState<UnitSystem>(readStoredUnitSystem);

  const changeUnitSystem = useCallback((next: UnitSystem) => {
    persistUnitSystem(next);
    setUnitSystem(next);
  }, []);

  return { unitSystem, changeUnitSystem };
}

/** Reads the active display unit system (`"metric"` default outside a provider). */
export function useUnitSystem(): UnitSystem {
  return useContext(UnitSystemContext);
}
