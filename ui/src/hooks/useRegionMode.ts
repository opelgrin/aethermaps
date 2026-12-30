import { useCallback, useMemo, useState } from "react";

import type { EngineBridge, RegionDetail, RegionFrame, RegionMeta, RegionProgress } from "../bridge";
import type { RegionCanvasView } from "../components/regions/RegionFrames";
import { parseSeed, randomSeed } from "../lib/seed";
import { DEFAULT_REGION, DEFAULT_REGION_DETAIL } from "../lib/engine.generated";
import { regionCellM } from "../lib/regions";
import type { WorldSession } from "./useWorldSession";

type RegionPhase = "off" | "pick" | "view";

/** What the user has set for the next regional map. */
export interface RegionDraft {
  /** Empty for a name chosen by the app. */
  name: string;
  ruggedness: number;
  /** Text of the seed field. */
  variation: string;
  /** Working-cell budget that determines the cell size. */
  detail: RegionDetail;
}

/** Why the last simulation of the world cannot serve a new map, if so. */
export type SimulationIssue = "missing" | "outdated" | "running" | null;

function simulationIssue({ meta, simStale, simRunning }: WorldSession): SimulationIssue {
  if (meta?.has_simulation && !simStale) return null;
  if (simRunning) return "running";
  return meta?.has_simulation ? "outdated" : "missing";
}

interface UseRegionModeArgs {
  bridge: EngineBridge;
  session: WorldSession;
  onShowToast: (message: string) => void;
  /** Clears away the tools and panels of the world map. */
  onLeaveTools: () => void;
}

function newDraft(): RegionDraft {
  return {
    name: "",
    ruggedness: DEFAULT_REGION.ruggedness,
    variation: String(randomSeed()),
    detail: DEFAULT_REGION_DETAIL,
  };
}

/** Name for a new map, counting on from existing `Region <n>` names. */
function nextName(regions: readonly RegionMeta[]): string {
  const used = regions.reduce((max, region) => {
    const number = /^Region (\d+)$/.exec(region.name)?.[1];
    return number ? Math.max(max, Number(number)) : max;
  }, 0);
  return `Region ${used + 1}`;
}

/**
 * Regional maps within the app: picking the place of a new one, making it, and managing saved
 * ones. What the open map shows is up to `useRegionMap`.
 */
export function useRegionMode({ bridge, session, onShowToast, onLeaveTools }: UseRegionModeArgs) {
  const {
    worldCount,
    handleCreateRegion,
    handleOpenRegion,
    handleUpdateRegion,
    handleRenameRegion,
    handleDeleteRegion,
  } = session;
  // Another world ends whatever was going on in the last one.
  const [state, setState] = useState<{ phase: RegionPhase; world: number }>({
    phase: "off",
    world: worldCount,
  });
  const phase = state.world === worldCount ? state.phase : "off";
  const setPhase = useCallback(
    (next: RegionPhase) => setState({ phase: next, world: worldCount }),
    [worldCount],
  );
  const [frame, setFrame] = useState<RegionFrame | null>(null);
  const [draft, setDraft] = useState(newDraft);
  const [build, setBuild] = useState<RegionProgress | null>(null);
  const [updatingId, setUpdatingId] = useState<string | null>(null);

  const savedRegions = useMemo<readonly RegionMeta[]>(
    () => session.meta?.regions ?? [],
    [session.meta?.regions],
  );
  const existing: RegionMeta | null = session.meta?.region ?? savedRegions.at(-1) ?? null;
  const picking = phase === "pick";
  const viewed = phase === "view" ? (session.meta?.region ?? null) : null;
  const building = picking && build !== null && updatingId === null;
  const updating = picking && build !== null && updatingId !== null;
  const busy = build !== null;
  const defaultName = nextName(savedRegions);

  const start = useCallback(() => {
    onLeaveTools();
    setFrame(null);
    setDraft(newDraft());
    setPhase("pick");
  }, [onLeaveTools, setPhase]);

  /** Holds back what would get in the way of the map being made or updated. */
  const blocks = useCallback((): boolean => {
    if (building || updating) onShowToast("Wait for the regional map, or cancel it first");
    return building || updating;
  }, [building, onShowToast, updating]);

  /** Holds back work on the world while it is out of sight, too. */
  const blocksWorld = useCallback((): boolean => {
    if (viewed) onShowToast("Go back to the world map first");
    return viewed !== null || blocks();
  }, [blocks, onShowToast, viewed]);

  /** Goes back to the world map, with none of its tools in hand; `false` while a map is made. */
  const leave = useCallback((): boolean => {
    if (blocks()) return false;
    setFrame(null);
    setPhase("off");
    return true;
  }, [blocks, setPhase]);

  const toggle = useCallback(() => {
    if (picking) leave();
    else start();
  }, [leave, picking, start]);

  const enterView = useCallback(() => {
    onLeaveTools();
    setFrame(null);
    setPhase("view");
  }, [onLeaveTools, setPhase]);

  const open = useCallback(
    async (id?: string) => {
      const targetId = id ?? existing?.id;
      if (!targetId) return;
      if (session.meta?.region?.id !== targetId) {
        const opened = await handleOpenRegion(targetId);
        if (!opened) return;
      }
      enterView();
    },
    [enterView, existing?.id, handleOpenRegion, session.meta?.region?.id],
  );

  const variation = parseSeed(draft.variation);
  const issue = simulationIssue(session);
  const worldIsBusy = busy || session.simRunning || session.eroding;
  const canUpdate = issue === null && !worldIsBusy;
  const canCreate = canUpdate && frame !== null && variation !== null;
  const editHeight = session.meta?.edit_height ?? 512;
  const cellM = frame ? regionCellM(frame, draft.detail, editHeight) : null;
  const create = useCallback(async () => {
    if (!frame || variation === null) return;
    const { name, ruggedness, detail } = draft;
    setUpdatingId(null);
    setBuild({ fraction: 0 });
    const spec = { ...frame, name: name.trim() || defaultName, ruggedness, variation, detail };
    const created = await handleCreateRegion(spec, setBuild);
    setBuild(null);
    if (created) enterView();
  }, [defaultName, draft, enterView, frame, handleCreateRegion, variation]);

  const update = useCallback(
    async (id: string) => {
      if (!canUpdate) return;
      setUpdatingId(id);
      setBuild({ fraction: 0 });
      await handleUpdateRegion(id, setBuild);
      setBuild(null);
      setUpdatingId(null);
    },
    [canUpdate, handleUpdateRegion],
  );

  const rename = useCallback(
    (id: string, name: string) => handleRenameRegion(id, name),
    [handleRenameRegion],
  );

  const remove = useCallback(
    (id: string) => handleDeleteRegion(id),
    [handleDeleteRegion],
  );

  const cancelBuild = useCallback(() => void bridge.cancelCreateRegion(), [bridge]);
  const changeDraft = useCallback(
    (change: Partial<RegionDraft>) => setDraft((before) => ({ ...before, ...change })),
    [],
  );

  /** Takes one step back; `false` when Escape is not for the regions. */
  const escape = useCallback((): boolean => {
    if (!picking) return viewed !== null;
    // A map being made is cancelled with its own button, not by accident.
    if (busy) return true;
    if (frame) setFrame(null);
    else leave();
    return true;
  }, [busy, frame, leave, picking, viewed]);

  const canvasView = useMemo<RegionCanvasView | null>(
    () =>
      picking ? { frame, cellM, saved: savedRegions, onChange: busy ? null : setFrame } : null,
    [busy, cellM, frame, picking, savedRegions],
  );

  return {
    /** Whether `toggle` has anything to do: worlds need a simulation or saved regions. */
    available: picking || Boolean(session.meta?.has_simulation) || savedRegions.length > 0,
    picking,
    /** The regional map that takes the place of the world map. */
    viewed,
    existing,
    savedRegions,
    frame,
    setFrame,
    cellM,
    draft,
    changeDraft,
    defaultName,
    simulationIssue: issue,
    canCreate,
    canUpdate,
    create,
    update,
    rename,
    remove,
    /** Progress of the map being made. */
    build: building ? build : null,
    /** Region currently being updated, and its progress. */
    updating: updating && updatingId ? { id: updatingId, fraction: build.fraction } : null,
    cancelBuild,
    toggle,
    open,
    leave,
    blocks,
    blocksWorld,
    escape,
    canvasView,
  };
}

export type RegionMode = ReturnType<typeof useRegionMode>;
