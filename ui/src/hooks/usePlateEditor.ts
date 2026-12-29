import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { toBridgeError } from "../bridge";
import type {
  ContinentGeology,
  EngineBridge,
  PlateEdit,
  PlateEditRequest,
  PlateInfo,
  PlatePreview,
} from "../bridge";
import {
  areNeighbours,
  extendStroke,
  nearestBoundary,
  newGesture,
  plateAt,
  plateName,
  splitLine,
  strokeWidthKm,
  withPendingEdit,
  withStep,
  type BoundaryPiece,
  type DrawPhase,
  type LandStroke,
  type PlatePair,
  type PlateStep,
} from "../lib/plates";
import type { LatLon } from "../lib/globe";
import { CONTINENT_GEOLOGIES, DEFAULT_PLATE_EDIT } from "../lib/engine.generated";

/** What a click or drag on the map does. */
export type PlateTool = "select" | "add" | "continent" | "split" | "join" | "remove_continent";

/** Grid of the live preview: the largest the engine offers, still about ten a second. */
const PREVIEW_WIDTH = 512;
const PREVIEW_HEIGHT = 256;
/** How far a selected boundary may shift in one change and still be found again (`deg`). */
const BOUNDARY_SEARCH_DEG = 15;

function paintEdit({ points, widthKm }: LandStroke, geology: ContinentGeology): PlateEdit {
  return {
    kind: "paint_continent",
    points: points.map(({ lat, lon }) => [lat, lon] as const),
    width_km: widthKm,
    geology,
  };
}

interface History {
  steps: readonly PlateStep[];
  undone: readonly PlateStep[];
}

const NO_HISTORY: History = { steps: [], undone: [] };

/** What the preview should show. */
interface Wanted extends PlateEditRequest {
  /** Whether a stroke is still being painted, so that it does not count as a change yet. */
  isDraft: boolean;
}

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
  const [tool, setTool] = useState<PlateTool>("select");
  /** Ends of the line being drawn with the split tool. */
  const [drawnLine, setDrawnLine] = useState<readonly [LatLon, LatLon] | null>(null);
  /** The land being painted with the continent tool; the ref holds the latest, also between renders. */
  const [stroke, setStroke] = useState<LandStroke | null>(null);
  const strokeRef = useRef<LandStroke | null>(null);
  const [geology, setGeology] = useState<ContinentGeology>(CONTINENT_GEOLOGIES[0].id);
  const [widthKm, setAnyWidthKm] = useState<number>(DEFAULT_PLATE_EDIT.continent_width_km);

  const request = useMemo<PlateEditRequest | null>(() => {
    if (!active) return null;
    const edits = steps.map((step) => step.edit);
    return keepOceanShare || startSeaLevelKm === null
      ? { edits }
      : { edits, sea_level_crust_km: startSeaLevelKm };
  }, [active, keepOceanShare, startSeaLevelKm, steps]);
  /** The same, with the stroke being painted. */
  const wanted = useMemo<Wanted | null>(() => {
    if (!request) return null;
    const edits = stroke ? [...request.edits, paintEdit(stroke, geology)] : request.edits;
    return { ...request, edits, isDraft: stroke !== null };
  }, [geology, request, stroke]);

  // One preview runs at a time; when it is done, the latest request follows and older ones are skipped.
  const wantedRef = useRef<Wanted | null>(null);
  const runningRef = useRef(false);
  /** Counts how often the task was started, so that a late preview cannot reach the next one. */
  const taskRef = useRef(0);

  /** Forgets the stroke or line being drawn: its tool may be gone before the pointer is let go. */
  const dropDrawing = useCallback(() => {
    strokeRef.current = null;
    setStroke(null);
    setDrawnLine(null);
  }, []);

  const start = useCallback(() => {
    taskRef.current += 1;
    setHistory(NO_HISTORY);
    setPreview(null);
    setStartSeaLevelKm(null);
    setKeepOceanShare(false);
    setSelectedPlate(null);
    setBoundaryPick(null);
    setTool("select");
    dropDrawing();
    setEditedWorldId(worldId);
  }, [dropDrawing, worldId]);

  const stop = useCallback(() => {
    setEditedWorldId(null);
    setPreview(null);
  }, []);

  const runPreviews = useCallback(async () => {
    if (runningRef.current) return;
    runningRef.current = true;
    let shown: Wanted | null = null;
    /** Changes already taken back, which requests from before that may still hold. */
    const takenBack = new Set<PlateEdit>();
    while (wantedRef.current !== null && wantedRef.current !== shown) {
      const next: Wanted = wantedRef.current;
      shown = next;
      const { isDraft, ...plates } = next;
      const task = taskRef.current;
      try {
        const result = await bridge.previewPlates({
          ...plates,
          width: PREVIEW_WIDTH,
          height: PREVIEW_HEIGHT,
        });
        if (wantedRef.current === null || task !== taskRef.current) continue;
        setPreview(result);
        setStartSeaLevelKm((level) => level ?? result.sea_level_crust_km);
      } catch (err) {
        const latest = wantedRef.current;
        if (latest === null || task !== taskRef.current) continue;
        const { editIndex, message } = toBridgeError(err);
        // Changes made since then may be fine, so only the engine can tell which one is at fault.
        if (editIndex === undefined && latest !== next) continue;
        const last = plates.edits.length - 1;
        // A stroke may well start on land and only then lead to open water.
        if (isDraft && (editIndex ?? last) === last) continue;
        const rejected = plates.edits[editIndex ?? last];
        if (!rejected) {
          if (latest !== next) continue;
          onShowToast(message);
          stop();
          continue;
        }
        if (takenBack.has(rejected) || !latest.edits.includes(rejected)) continue;
        takenBack.add(rejected);
        onShowToast(message);
        setHistory(({ steps: all }) => ({
          steps: all.filter((step) => step.edit !== rejected),
          undone: [],
        }));
        // A line that missed is best drawn again at once, unless the user has moved on.
        const isLatest = latest.edits[latest.edits.length - 1] === rejected;
        if (isLatest && rejected.kind === "split_plate") setTool("split");
      }
    }
    runningRef.current = false;
  }, [bridge, onShowToast, stop]);

  useEffect(() => {
    wantedRef.current = wanted;
    if (wanted) void runPreviews();
  }, [runPreviews, wanted]);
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

  /** Selects the plate that the next change creates: the engine hands out the lowest free number. */
  const selectNewPlate = useCallback(() => {
    const used = new Set(plates.map((plate) => plate.id));
    let id = 0;
    while (used.has(id)) id++;
    selectPlate(id);
  }, [plates, selectPlate]);

  const joinPlates = useCallback(
    (plate: number, other: number) => {
      if (!preview || plate === other) return;
      if (!areNeighbours(preview, [plate, other])) {
        onShowToast(`${plateName(plate)} and ${plateName(other)} do not touch. Now pick a neighbour of ${plateName(other)}.`);
        selectPlate(other);
        return;
      }
      apply({ kind: "join_plates", plate, with: other }, newGesture());
      selectPlate(plate);
      setTool("select");
    },
    [apply, onShowToast, preview, selectPlate],
  );

  /** Handles a click on a plate or its handle. */
  const pickPlate = useCallback(
    (id: number) => {
      if (tool === "join" && selected) joinPlates(selected.id, id);
      else selectPlate(id);
    },
    [joinPlates, selectPlate, selected, tool],
  );

  /** Follows the line drawn with the split tool; the plate is split once it is "done". */
  const drawLine = useCallback(
    (from: LatLon, to: LatLon, phase: DrawPhase) => {
      setDrawnLine(phase === "drawing" ? [from, to] : null);
      if (phase !== "done" || !preview) return;
      const split: PlateEdit = {
        kind: "split_plate",
        plate: splitLine(preview, from, to).plate,
        from_lat_deg: from.lat,
        from_lon_deg: from.lon,
        to_lat_deg: to.lat,
        to_lon_deg: to.lon,
      };
      apply(split, newGesture());
      selectNewPlate();
      setTool("select");
    },
    [apply, preview, selectNewPlate],
  );
  const cutLine = useMemo(
    () => (preview && drawnLine ? splitLine(preview, ...drawnLine) : null),
    [drawnLine, preview],
  );

  const setWidthKm = useCallback((next: number) => setAnyWidthKm(strokeWidthKm(next)), []);

  /**
   * Follows the stroke painted with the continent tool; it becomes a change once it is "done". The
   * tool stays in hand, because further strokes extend the continent.
   */
  const paintLand = useCallback(
    (from: LatLon, to: LatLon, phase: DrawPhase) => {
      const begun = strokeRef.current ?? {
        points: [{ lat: from.lat, lon: from.lon }],
        widthKm,
      };
      const drawn = extendStroke(begun, to);
      strokeRef.current = phase === "drawing" ? drawn : null;
      setStroke(strokeRef.current);
      if (phase === "done" && preview) apply(paintEdit(drawn, geology), newGesture());
    },
    [apply, geology, preview, widthKm],
  );

  /** Removes the continent of the selected plate, or asks which one if there are several. */
  const removeContinent = useCallback(() => {
    if (!selected || selected.continents === 0) return;
    if (selected.continents > 1) {
      setTool("remove_continent");
      return;
    }
    const { id: plate, lat_deg, lon_deg } = selected;
    apply({ kind: "remove_continent", plate, lat_deg, lon_deg }, newGesture());
  }, [apply, selected]);

  /** Handles a click on the map: `reachDeg` is how near a boundary it must be to mean that one. */
  const clickMap = useCallback(
    (point: LatLon, reachDeg: number) => {
      if (!preview) return;
      const under = plateAt(preview, point);
      if (tool === "add") {
        if (under.isLand) {
          onShowToast("Continents keep their own plates. Click open ocean instead.");
          return;
        }
        setTool("select");
        const added: PlateEdit = {
          kind: "add_ocean_plate",
          lat_deg: point.lat,
          lon_deg: point.lon,
          radius_km: DEFAULT_PLATE_EDIT.radius_km,
        };
        apply(added, newGesture());
        selectNewPlate();
        return;
      }
      if (tool === "continent") {
        paintLand(point, point, "done");
        return;
      }
      if (tool === "remove_continent" && selected) {
        if (!under.isLand || under.id !== selected.id) {
          onShowToast(`Click one of the continents of ${plateName(selected.id)}.`);
          return;
        }
        const removed: PlateEdit = {
          kind: "remove_continent",
          plate: selected.id,
          lat_deg: point.lat,
          lon_deg: point.lon,
        };
        apply(removed, newGesture());
        setTool("select");
        return;
      }
      if (tool === "split") {
        onShowToast("Drag a line across the plate you want to split.");
        return;
      }
      // Two plates are picked by clicking them, however close to their boundary.
      const piece = tool === "join" ? null : nearestBoundary(preview, point, reachDeg);
      if (piece) {
        setBoundaryPick({ point, pair: [piece.lower, piece.upper] });
        setSelectedPlate(null);
      } else {
        pickPlate(under.id);
      }
    },
    [apply, onShowToast, paintLand, pickPlate, preview, selectNewPlate, selected, tool],
  );

  /** Takes up a tool, or puts it down if it is already in use. */
  const toggleTool = useCallback(
    (next: PlateTool) => {
      dropDrawing();
      setTool((current) => (current === next ? "select" : next));
    },
    [dropDrawing],
  );

  /** Takes one step back from the current mode or selection; `false` when there is none. */
  const escape = useCallback((): boolean => {
    if (tool !== "select") {
      dropDrawing();
      setTool("select");
    } else if (selected || boundary) {
      selectPlate(null);
    } else {
      return false;
    }
    return true;
  }, [boundary, dropDrawing, selectPlate, selected, tool]);

  return {
    active,
    start,
    stop,
    preview: active ? preview : null,
    request,
    plates,
    selected,
    boundary,
    tool,
    toggleTool,
    cutLine,
    drawLine,
    geology,
    setGeology,
    widthKm,
    setWidthKm,
    stroke,
    paintLand,
    /** Whether the world is a single plate of ocean floor, on which nothing was built yet. */
    isBlank: plates.length === 1 && plates[0]?.continents === 0,
    removeContinent,
    joinPlates,
    pickPlate,
    keepOceanShare,
    setKeepOceanShare,
    changeCount: steps.length,
    canUndo: steps.length > 0,
    canRedo: undone.length > 0,
    undo,
    redo,
    apply,
    clickMap,
    escape,
  };
}

export type PlateEditor = ReturnType<typeof usePlateEditor>;
