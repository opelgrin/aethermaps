import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { errorText } from "../bridge";
import type {
  EngineBridge,
  PlateEdit,
  PlateEditRequest,
  PlateInfo,
  PlatePreview,
} from "../bridge";
import {
  nearestBoundary,
  newGesture,
  plateAt,
  withPendingEdit,
  withStep,
  type BoundaryPiece,
  type LatLon,
  type PlatePair,
  type PlateStep,
} from "../lib/plates";
import { DEFAULT_PLATE_EDIT } from "../lib/engine.generated";

/** Grid of the live preview: the largest the engine offers, still about ten a second. */
const PREVIEW_WIDTH = 512;
const PREVIEW_HEIGHT = 256;
/** How far a selected boundary may shift in one change and still be found again (`deg`). */
const BOUNDARY_SEARCH_DEG = 15;

interface History {
  steps: readonly PlateStep[];
  undone: readonly PlateStep[];
}

const NO_HISTORY: History = { steps: [], undone: [] };

interface BoundaryPick {
  point: LatLon;
  pair: PlatePair;
}

interface UsePlateEditorArgs {
  bridge: EngineBridge;
  /** Changes when another world is opened, which ends the task. */
  worldId: number;
  onShowToast: (message: string) => void;
}

/**
 * The "Edit plates" task: a list of changes to the open world's plates and a live preview of them.
 * The world itself stays as it is until `request` is handed to `EngineBridge.rebuildPlates`.
 */
export function usePlateEditor({ bridge, worldId, onShowToast }: UsePlateEditorArgs) {
  const [editedWorldId, setEditedWorldId] = useState<number | null>(null);
  const active = editedWorldId === worldId;
  const [preview, setPreview] = useState<PlatePreview | null>(null);
  const [{ steps, undone }, setHistory] = useState<History>(NO_HISTORY);
  /** Sea level at the start of the task, held while plates change. */
  const [startSeaLevelKm, setStartSeaLevelKm] = useState<number | null>(null);
  const [keepOceanShare, setKeepOceanShare] = useState(false);
  const [selectedPlate, setSelectedPlate] = useState<number | null>(null);
  const [boundaryPick, setBoundaryPick] = useState<BoundaryPick | null>(null);
  const [adding, setAdding] = useState(false);

  const request = useMemo<PlateEditRequest | null>(() => {
    if (!active) return null;
    const edits = steps.map((step) => step.edit);
    return keepOceanShare || startSeaLevelKm === null
      ? { edits }
      : { edits, sea_level_crust_km: startSeaLevelKm };
  }, [active, keepOceanShare, startSeaLevelKm, steps]);

  // One preview runs at a time; when it is done, the latest request follows and older ones are skipped.
  const wantedRef = useRef<PlateEditRequest | null>(null);
  const runningRef = useRef(false);
  /** Counts how often the task was started, so that a late preview cannot reach the next one. */
  const taskRef = useRef(0);

  const start = useCallback(() => {
    taskRef.current += 1;
    setHistory(NO_HISTORY);
    setPreview(null);
    setStartSeaLevelKm(null);
    setKeepOceanShare(false);
    setSelectedPlate(null);
    setBoundaryPick(null);
    setAdding(false);
    setEditedWorldId(worldId);
  }, [worldId]);

  const stop = useCallback(() => {
    setEditedWorldId(null);
    setPreview(null);
  }, []);

  const runPreviews = useCallback(async () => {
    if (runningRef.current) return;
    runningRef.current = true;
    let shown: PlateEditRequest | null = null;
    while (wantedRef.current !== null && wantedRef.current !== shown) {
      const wanted: PlateEditRequest = wantedRef.current;
      shown = wanted;
      const task = taskRef.current;
      try {
        const next = await bridge.previewPlates({
          ...wanted,
          width: PREVIEW_WIDTH,
          height: PREVIEW_HEIGHT,
        });
        if (wantedRef.current === null || task !== taskRef.current) continue;
        setPreview(next);
        setStartSeaLevelKm((level) => level ?? next.sea_level_crust_km);
      } catch (err) {
        if (wantedRef.current !== wanted) continue;
        onShowToast(errorText(err));
        if (wanted.edits.length === 0) {
          stop();
        } else {
          setHistory(({ steps: all }) => ({ steps: all.slice(0, -1), undone: [] }));
        }
      }
    }
    runningRef.current = false;
  }, [bridge, onShowToast, stop]);

  useEffect(() => {
    wantedRef.current = request;
    if (request) void runPreviews();
  }, [request, runPreviews]);
  useEffect(
    () => () => {
      wantedRef.current = null;
    },
    [],
  );

  const apply = useCallback((edit: PlateEdit, gesture: string) => {
    setHistory(({ steps: all }) => ({ steps: withStep(all, { edit, gesture }), undone: [] }));
  }, []);

  const undo = useCallback(() => {
    setHistory(({ steps: all, undone: later }) => {
      const last = all[all.length - 1];
      return last ? { steps: all.slice(0, -1), undone: [...later, last] } : { steps: all, undone: later };
    });
  }, []);

  const redo = useCallback(() => {
    setHistory(({ steps: all, undone: later }) => {
      const next = later[later.length - 1];
      return next ? { steps: [...all, next], undone: later.slice(0, -1) } : { steps: all, undone: later };
    });
  }, []);

  const plates = useMemo<readonly PlateInfo[]>(
    () => withPendingEdit(preview?.plates ?? [], steps[steps.length - 1]?.edit),
    [preview, steps],
  );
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

  /** Handles a click on the map: `reachDeg` is how near a boundary it must be to mean that one. */
  const clickMap = useCallback(
    (point: LatLon, reachDeg: number) => {
      if (!preview) return;
      const under = plateAt(preview, point);
      if (adding) {
        if (under.isLand) {
          onShowToast("Continents keep their own plates. Click open ocean instead.");
          return;
        }
        setAdding(false);
        const added: PlateEdit = {
          kind: "add_ocean_plate",
          lat_deg: point.lat,
          lon_deg: point.lon,
          radius_km: DEFAULT_PLATE_EDIT.radius_km,
        };
        apply(added, newGesture());
        // The engine hands out the lowest free number.
        const used = new Set(plates.map((plate) => plate.id));
        let id = 0;
        while (used.has(id)) id++;
        selectPlate(id);
        return;
      }
      const piece = nearestBoundary(preview, point, reachDeg);
      if (piece) {
        setBoundaryPick({ point, pair: [piece.lower, piece.upper] });
        setSelectedPlate(null);
      } else {
        selectPlate(under.id);
      }
    },
    [adding, apply, onShowToast, plates, preview, selectPlate],
  );

  const toggleAdding = useCallback(() => setAdding((on) => !on), []);

  /** Takes one step back from the current mode or selection; `false` when there is none. */
  const escape = useCallback((): boolean => {
    if (adding) {
      setAdding(false);
    } else if (selected || boundary) {
      selectPlate(null);
    } else {
      return false;
    }
    return true;
  }, [adding, boundary, selectPlate, selected]);

  return {
    active,
    start,
    stop,
    preview: active ? preview : null,
    request,
    plates,
    selected,
    boundary,
    adding,
    toggleAdding,
    keepOceanShare,
    setKeepOceanShare,
    changeCount: steps.length,
    canUndo: steps.length > 0,
    canRedo: undone.length > 0,
    undo,
    redo,
    apply,
    selectPlate,
    clickMap,
    escape,
  };
}

export type PlateEditor = ReturnType<typeof usePlateEditor>;
