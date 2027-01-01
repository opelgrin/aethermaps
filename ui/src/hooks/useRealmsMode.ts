import { useCallback, useEffect, useMemo, useState } from "react";

import type {
  CellClimateReport,
  EngineBridge,
  RealmEdit,
  RealmSettings,
  RealmsProgress,
} from "../bridge";
import { DEFAULT_REALMS, MAX_REALMS } from "../lib/engine.generated";
import type { LatLon } from "../lib/globe";
import type { ToolHotkeys } from "../lib/hotkeys";
import {
  createPoliticalGuide,
  hasPick,
  pickAt,
  pickedProvinces,
  type RealmsPick,
  type RealmsSelection,
} from "../lib/realmSelection";
import { parseSeed } from "../lib/seed";
import { useRealmsEditor, type RealmsEditor } from "./useRealmsEditor";
import { simulationIssue } from "./useRegionMode";
import type { WorldSession } from "./useWorldSession";

/** What the user has set for the next political map. */
export interface RealmsDraft {
  population: number;
  city_spacing_days: number;
  wilderness: number;
  /** Text of the field for the number of realms; empty for as many as the provinces suggest. */
  realms: string;
  /** Text of the seed field. */
  seed: string;
}

/** What the map shows and tells for the political map. */
export interface RealmsCanvasView {
  selectedCity: number | null;
  /** Ids of the provinces that are selected, alone or as a realm. */
  selectedProvinces: readonly number[];
  /** `city` is the one whose symbol was clicked. */
  onClickMap: (point: LatLon & { isLand: boolean }, city: number | null) => void;
}

const FIRST_SETTINGS: RealmSettings = { ...DEFAULT_REALMS, realms: null, seed: 1 };

function draftOf({ realms, seed, ...rest }: RealmSettings): RealmsDraft {
  return { ...rest, realms: realms === null ? "" : String(realms), seed: String(seed) };
}

/** Number of realms in a text; `null` for an empty one, `undefined` if it cannot be used. */
function parseRealms(text: string): number | null | undefined {
  if (text.trim() === "") return null;
  const count = Number(text);
  return Number.isInteger(count) && count >= 1 && count <= MAX_REALMS ? count : undefined;
}

export function parseRealmsDraft({ realms, seed, ...rest }: RealmsDraft): RealmSettings | null {
  const [count, seedValue] = [parseRealms(realms), parseSeed(seed)];
  return count === undefined || seedValue === null
    ? null
    : { ...rest, realms: count, seed: seedValue };
}

/** Something being made or changed on the political map. */
interface RealmsJob {
  kind: "generate" | "update" | "edit";
  /** Finished share; `null` for changes that take effect at once. */
  fraction: number | null;
}

const noop = () => {};

/** Tool keys while editing realms: those that change terrain or open other tasks rest. */
function realmsHotkeys(terrain: ToolHotkeys, { toggleTool }: RealmsEditor): ToolHotkeys {
  return {
    ...terrain,
    selectTool: (tool) => {
      if (tool === "inspect") toggleTool("select");
    },
    selectRealmTool: toggleTool,
    toggleLastBrush: noop,
    adjustBrushRadius: noop,
    toggleErosionPopover: noop,
    editPlates: undefined,
    toggleRegionTool: undefined,
  };
}

/** Marks what belongs to one world, which ends with it. */
interface InWorld {
  world: number;
}

/** Climate at a city, from the last simulation of the open world. */
function useCityClimate(
  bridge: EngineBridge,
  place: LatLon | null,
  session: WorldSession,
): CellClimateReport | null {
  const { reportError, worldCount, simSummary, simStale } = session;
  const [loaded, setLoaded] = useState<{ key: string; report: CellClimateReport } | null>(null);
  const [lat, lon] = [place?.lat ?? null, place?.lon ?? null];
  const key = lat === null || lon === null ? null : `${worldCount}/${lat}/${lon}`;
  useEffect(() => {
    if (key === null || lat === null || lon === null) return;
    let isCurrent = true;
    bridge.inspectPoint(lat, lon).then(
      (report) => {
        if (isCurrent) setLoaded({ key, report });
      },
      (err: unknown) => {
        if (isCurrent) reportError(err);
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [bridge, key, lat, lon, reportError, simSummary, simStale]);
  return loaded && loaded.key === key ? loaded.report : null;
}

interface UseRealmsModeArgs {
  bridge: EngineBridge;
  session: WorldSession;
  onShowToast: (message: string) => void;
  /** Clears away the tools and panels of the world map. */
  onLeaveTools: () => void;
  /** Called when a click on the normal map picks a political item to inspect. */
  onOpenInspector?: () => void;
  /** Called when a click on the normal map should inspect a regular cell. */
  onInspectCell?: (lat: number, lon: number) => void;
  /** True while the read-only Plates base layer hides the underlying political layer. */
  suppressPoliticalLayer?: boolean;
}

/**
 * Edit Realms mode (Plate-style task: swapped rail, options bar, edit panel) plus read-only
 * realm/province/city inspection on the normal map.
 */
export function useRealmsMode({
  bridge,
  session,
  onShowToast,
  onLeaveTools,
  onOpenInspector,
  onInspectCell,
  suppressPoliticalLayer = false,
}: UseRealmsModeArgs) {
  const { worldCount, politicalMap, meta, activeLayer } = session;
  const { handleGenerateRealms, handleUpdateRealms, handleEditRealms } = session;
  const { handleUndoRealms, handleRedoRealms, handleCancelRealms, handleSelectLayer } = session;
  const saved = meta?.realms ?? null;

  // Another world ends whatever was going on in the last one.
  const [state, setState] = useState<InWorld & { active: boolean }>({ world: 0, active: false });
  const active = state.active && state.world === worldCount;
  const setActive = useCallback(
    (next: boolean) => setState({ world: worldCount, active: next }),
    [worldCount],
  );
  const [draft, setDraft] = useState(() => draftOf(FIRST_SETTINGS));
  const [picked, setPicked] = useState<(InWorld & { selection: RealmsSelection }) | null>(null);
  const [inspectedState, setInspectedState] = useState<
    (InWorld & { selection: RealmsSelection }) | null
  >(null);
  const [job, setJob] = useState<RealmsJob | null>(null);

  const guide = useMemo(() => politicalMap && createPoliticalGuide(politicalMap), [politicalMap]);
  // A new map may no longer have what was picked on the last one.
  const selection =
    active && guide && picked?.world === worldCount && hasPick(guide, picked.selection)
      ? picked.selection
      : null;
  const inspected =
    !active && guide && inspectedState?.world === worldCount && hasPick(guide, inspectedState.selection)
      ? inspectedState.selection
      : null;

  const setSelection = useCallback(
    (next: RealmsSelection | null) => setPicked(next && { world: worldCount, selection: next }),
    [worldCount],
  );
  const select = useCallback(
    (pick: RealmsPick | null) => setSelection(pick && { ...pick, clickedAt: null }),
    [setSelection],
  );
  const setInspected = useCallback(
    (next: RealmsSelection | null) =>
      setInspectedState(next && { world: worldCount, selection: next }),
    [worldCount],
  );
  const selectInspected = useCallback(
    (pick: RealmsPick | null) => setInspected(pick && { ...pick, clickedAt: null }),
    [setInspected],
  );

  const busy = job !== null;
  const issue = simulationIssue(session);
  const canBuild = issue === null && !busy && !session.simRunning && !session.eroding;
  const settings = parseRealmsDraft(draft);
  const isSameMap =
    saved !== null &&
    !session.realmsOutdated &&
    settings !== null &&
    saved.fixed_city_count === 0 &&
    (Object.keys(settings) as (keyof RealmSettings)[]).every(
      (key) => settings[key] === saved.settings[key],
    );

  const run = useCallback(
    async (kind: RealmsJob["kind"], build: (track: (p: RealmsProgress) => void) => Promise<boolean>) => {
      setJob({ kind, fraction: kind === "edit" ? null : 0 });
      const isDone = await build(({ fraction }) => setJob({ kind, fraction }));
      setJob(null);
      return isDone;
    },
    [],
  );
  const generate = useCallback(async () => {
    if (!settings || !canBuild) return;
    await run("generate", (track) => handleGenerateRealms(settings, track));
  }, [canBuild, handleGenerateRealms, run, settings]);
  const update = useCallback(async () => {
    if (canBuild) await run("update", handleUpdateRealms);
  }, [canBuild, handleUpdateRealms, run]);
  const applyEdit = useCallback(
    (edit: RealmEdit) => run("edit", (track) => handleEditRealms(edit, track)),
    [handleEditRealms, run],
  );
  const editor = useRealmsEditor({
    active: active && saved !== null,
    saved,
    guide,
    selection,
    select,
    canMoveLand: issue === null,
    busy,
    onEdit: applyEdit,
    onShowToast,
  });
  const { applyToolAt, putDown, tool } = editor;

  /** Opens Edit Realms with what the inspector shows, or with `first`. */
  const open = useCallback((first: RealmsPick | null) => {
    const carried = first ? { ...first, clickedAt: null } : inspected;
    onLeaveTools();
    setDraft(draftOf(saved?.settings ?? FIRST_SETTINGS));
    // Carry any currently inspected political item straight into Edit Realms.
    setPicked(carried && { world: worldCount, selection: carried });
    setInspected(null);
    putDown();
    setActive(true);
    if (saved && activeLayer !== "realms") void handleSelectLayer("realms");
  }, [
    activeLayer,
    handleSelectLayer,
    inspected,
    onLeaveTools,
    putDown,
    saved,
    setActive,
    setInspected,
    worldCount,
  ]);
  const start = useCallback(() => open(null), [open]);

  /** Holds back what would get in the way of the map being made. */
  const blocks = useCallback((): boolean => {
    const waits = active && busy;
    if (waits) onShowToast("Wait for the realms, or cancel them first");
    return waits;
  }, [active, busy, onShowToast]);

  /** Leaves Edit Realms back to the normal map; `false` while a map is made. */
  const leave = useCallback((): boolean => {
    if (blocks()) return false;
    putDown();
    if (selection) {
      setInspectedState({ world: worldCount, selection });
      onOpenInspector?.();
    }
    setPicked(null);
    setActive(false);
    return true;
  }, [blocks, onOpenInspector, putDown, selection, setActive, worldCount]);

  const [undoDepth, redoDepth] = [meta?.realms_undo_depth ?? 0, meta?.realms_redo_depth ?? 0];
  /** History of the political map; `null` leaves undo to the terrain. */
  const history = active
    ? {
        canUndo: undoDepth > 0 && !busy,
        canRedo: redoDepth > 0 && !busy,
        undo: () => {
          if (undoDepth > 0 && !busy) void handleUndoRealms();
        },
        redo: () => {
          if (redoDepth > 0 && !busy) void handleRedoRealms();
        },
      }
    : null;

  /** Takes one step back; `false` when Escape is not for the realms. */
  const escape = useCallback((): boolean => {
    if (!active) {
      if (!inspected) return false;
      setInspected(null);
      return true;
    }
    // A map being made is cancelled with its own button, not by accident.
    if (busy) return true;
    if (tool !== "select") putDown();
    else if (selection) setSelection(null);
    else leave();
    return true;
  }, [active, busy, inspected, leave, putDown, selection, setInspected, setSelection, tool]);

  const isPoliticalLayer =
    !suppressPoliticalLayer && (activeLayer === "realms" || activeLayer === "population");

  const clickMap = useCallback<RealmsCanvasView["onClickMap"]>(
    ({ isLand, lat, lon }, city) => {
      if (!guide) {
        onInspectCell?.(lat, lon);
        return;
      }
      if (active) {
        if (applyToolAt({ lat, lon }, city)) return;
        const isNothing = city === null && !isLand;
        setSelection(isNothing ? null : pickAt(guide, selection, { lat, lon }, city));
        return;
      }
      // On the normal map: clicking a city symbol anywhere, or land on political layers, inspects politically.
      if (city !== null || (isPoliticalLayer && isLand)) {
        const next = pickAt(guide, inspected, { lat, lon }, city);
        setInspected(next);
        onOpenInspector?.();
        return;
      }
      setInspected(null);
      onInspectCell?.(lat, lon);
    },
    [
      active,
      applyToolAt,
      guide,
      inspected,
      isPoliticalLayer,
      onInspectCell,
      onOpenInspector,
      selection,
      setInspected,
      setSelection,
    ],
  );

  const shownPick = active ? selection : inspected;
  const canvasView = useMemo<RealmsCanvasView | null>(
    () =>
      active || guide
        ? {
            selectedCity: shownPick?.kind === "city" ? shownPick.id : null,
            selectedProvinces: guide && shownPick ? pickedProvinces(guide, shownPick) : [],
            onClickMap: clickMap,
          }
        : null,
    [active, clickMap, guide, shownPick],
  );

  // Climate only loads for a city in read-only Inspector mode.
  const inspectedCity =
    !active && inspected?.kind === "city" ? guide?.cities.get(inspected.id) : undefined;
  const cityClimatePlace = useMemo<LatLon | null>(
    () => (inspectedCity ? { lat: inspectedCity.lat_deg, lon: inspectedCity.lon_deg } : null),
    [inspectedCity],
  );
  const climate = useCityClimate(bridge, cityClimatePlace, session);

  return {
    available: active || Boolean(meta?.has_simulation) || saved !== null,
    /** Whether Edit Realms mode is open. */
    active,
    saved,
    isOutdated: session.realmsOutdated,
    draft,
    changeDraft: useCallback(
      (change: Partial<RealmsDraft>) => setDraft((before) => ({ ...before, ...change })),
      [],
    ),
    hasValidCount: parseRealms(draft.realms) !== undefined,
    simulationIssue: issue,
    isSameMap,
    canGenerate: canBuild && settings !== null,
    canUpdate: canBuild && saved !== null,
    generate,
    update,
    cancel: useCallback(() => void handleCancelRealms(), [handleCancelRealms]),
    busy,
    job,
    guide,
    selection,
    select,
    /** Read-only political item currently inspected on the normal map. */
    inspected,
    selectInspected,
    clearInspected: useCallback(() => setInspected(null), [setInspected]),
    climate,
    toggle: useCallback(() => {
      if (active) leave();
      else start();
    }, [active, leave, start]),
    start,
    edit: open,
    leave,
    blocks,
    escape,
    canvasView,
    editor,
    history,
    hotkeysOver: (terrain: ToolHotkeys): ToolHotkeys | null =>
      active ? realmsHotkeys(terrain, editor) : null,
  };
}

export type RealmsMode = ReturnType<typeof useRealmsMode>;
