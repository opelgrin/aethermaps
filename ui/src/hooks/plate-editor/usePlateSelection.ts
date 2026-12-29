import { useCallback, useMemo, useState } from "react";

import type { PlateInfo, PlatePreview } from "../../bridge";
import type { LatLon } from "../../lib/globe";
import { nearestBoundary, type BoundaryPiece, type PlatePair } from "../../lib/plates";

/** How far a selected boundary may shift in one change and still be found again (`deg`). */
const BOUNDARY_SEARCH_DEG = 15;

interface BoundaryPick {
  point: LatLon;
  pair: PlatePair;
}

/** The plate or the boundary that is selected, never both, followed through changes. */
export function usePlateSelection(preview: PlatePreview | null, plates: readonly PlateInfo[]) {
  const [selectedPlate, setSelectedPlate] = useState<number | null>(null);
  const [boundaryPick, setBoundaryPick] = useState<BoundaryPick | null>(null);

  const selected = plates.find((plate) => plate.id === selectedPlate) ?? null;
  const boundary = useMemo<BoundaryPiece | null>(() => {
    if (!preview || !boundaryPick) return null;
    const { point, pair } = boundaryPick;
    return nearestBoundary(preview, point, BOUNDARY_SEARCH_DEG, pair);
  }, [boundaryPick, preview]);

  const selectPlate = useCallback((id: number | null) => {
    setSelectedPlate(id);
    setBoundaryPick(null);
  }, []);

  const selectBoundary = useCallback((point: LatLon, { lower, upper }: BoundaryPiece) => {
    setBoundaryPick({ point, pair: [lower, upper] });
    setSelectedPlate(null);
  }, []);

  return { selected, boundary, selectPlate, selectBoundary };
}

export type PlateSelection = ReturnType<typeof usePlateSelection>;
