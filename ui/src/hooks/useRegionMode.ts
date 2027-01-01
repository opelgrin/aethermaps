import { useCallback, useMemo, useState } from "react";

import type {
  EngineBridge,
  RegionDetail,
  RegionFocus,
  RegionFrame,
  RegionMeta,
  RegionProgress,
} from "../bridge";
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
  /** Optional world province or realm this frame was sized around. */
  focus?: RegionFocus | null;
}

/** Why the last simulation of the world cannot serve a new map, if so. */
export type SimulationIssue = "missing" | "outdated" | "running" | null;

export function simulationIssue({ meta, simStale, simRunning }: WorldSession): SimulationIssue {
  if (meta?.has_simulation && !simStale) return null;
  if (simRunning) return "running";
  return meta?.has_simulation ? "outdated" : "missing";
}

/** A map being made, or the saved region `id` being updated, and the finished share of the work. */
interface RegionJob {
  id: string | null;
  fraction: number;
}

interface UseRegionModeArgs {
  bridge?: EngineBridge;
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
    focus: null,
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
    handleCancelRegion,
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
  const [job, setJob] = useState<RegionJob | null>(null);
  /** Saved region that is being recalculated before it can be shown. */
  const [opening, setOpening] = useState<string | null>(null);

  const savedRegions = useMemo<readonly RegionMeta[]>(
    () => session.meta?.regions ?? [],
    [session.meta?.regions],
  );
  const picking = phase === "pick";
  const viewed = phase === "view" ? (session.meta?.region ?? null) : null;
  const busy = job !== null || opening !== null;
  const defaultName = nextName(savedRegions);

  const start = useCallback(() => {
    onLeaveTools();
    setFrame(null);
    setDraft(newDraft());
    setPhase("pick");
  }, [onLeaveTools, setPhase]);

  const startFromFocus = useCallback(
    async (focus: RegionFocus, label: string, onShowFrame?: (f: RegionFrame) => void) => {
      if (!bridge) return;
      try {
        const fitted = await bridge.regionFrameFromFocus(focus);
        onLeaveTools();
        setDraft({ ...newDraft(), name: label, focus });
        setFrame(fitted);
        setPhase("pick");
        onShowFrame?.(fitted);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onShowToast(msg);
      }
    },
    [bridge, onLeaveTools, onShowToast, setPhase],
  );

  /** Holds back what would get in the way of the map being made, updated, or opened. */
  const blocks = useCallback((): boolean => {
    const waits = picking && busy;
    if (waits) {
      onShowToast(
        opening === null
          ? "Wait for the regional map, or cancel it first"
          : "Wait for the regional map to open",
      );
    }
    return waits;
  }, [busy, onShowToast, opening, picking]);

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
    async (id: string) => {
      if (busy) return;
      if (session.meta?.region?.id !== id) {
        setOpening(id);
        const opened = await handleOpenRegion(id);
        setOpening(null);
        if (!opened) return;
      }
      enterView();
    },
    [busy, enterView, handleOpenRegion, session.meta?.region?.id],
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
    const { name, ruggedness, detail, focus } = draft;
    const track = ({ fraction }: RegionProgress) => setJob({ id: null, fraction });
    track({ fraction: 0 });
    const spec = {
      ...frame,
      name: name.trim() || defaultName,
      ruggedness,
      variation,
      detail,
      focus,
    };
    const created = await handleCreateRegion(spec, track);
    setJob(null);
    if (created) enterView();
  }, [defaultName, draft, enterView, frame, handleCreateRegion, variation]);

  const update = useCallback(
    async (id: string) => {
      if (!canUpdate) return;
      const track = ({ fraction }: RegionProgress) => setJob({ id, fraction });
      track({ fraction: 0 });
      await handleUpdateRegion(id, track);
      setJob(null);
    },
    [canUpdate, handleUpdateRegion],
  );

  const cancelBuild = useCallback(() => void handleCancelRegion(), [handleCancelRegion]);
  const changeDraft = useCallback(
    (change: Partial<RegionDraft>) => setDraft((before) => ({ ...before, ...change })),
    [],
  );

  /** Takes one step back; `false` when Escape is not for the regions. */
  const escape = useCallback((): boolean => {
    if (!picking) return viewed !== null;
    // A map being made is cancelled with its own button, not by accident, and one being opened is
    // about to show.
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
    rename: handleRenameRegion,
    remove: handleDeleteRegion,
    /** Whether a map is being made, updated, or opened. */
    busy,
    /** Progress of the map being made. */
    build: picking && job?.id === null ? { fraction: job.fraction } : null,
    /** Region currently being updated, and its progress. */
    updating: picking && job?.id ? { id: job.id, fraction: job.fraction } : null,
    /** Saved region that is being opened. */
    opening: picking ? opening : null,
    cancelBuild,
    toggle,
    startFromFocus,
    open,
    leave,
    blocks,
    blocksWorld,
    escape,
    canvasView,
  };
}

export type RegionMode = ReturnType<typeof useRegionMode>;
