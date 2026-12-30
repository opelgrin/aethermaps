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

/** Name for the map after one called `last`, counting on from names given by the app. */
function nextName(last = ""): string {
  const number = /^Region (\d+)$/.exec(last)?.[1];
  return `Region ${number ? Number(number) + 1 : 1}`;
}

/**
 * Regional maps within the app: picking the place of a new one, making it, and opening it. What the
 * open map shows is up to `useRegionMap`.
 */
export function useRegionMode({ bridge, session, onShowToast, onLeaveTools }: UseRegionModeArgs) {
  const { worldCount, handleCreateRegion } = session;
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

  const existing: RegionMeta | null = session.meta?.region ?? null;
  const picking = phase === "pick";
  const viewed = phase === "view" ? existing : null;
  const building = picking && build !== null;
  const defaultName = nextName(existing?.name);

  const start = useCallback(() => {
    onLeaveTools();
    setFrame(null);
    setDraft(newDraft());
    setPhase("pick");
  }, [onLeaveTools, setPhase]);

  /** Holds back what would get in the way of the map being made. */
  const blocks = useCallback((): boolean => {
    if (building) onShowToast("Wait for the regional map, or cancel it first");
    return building;
  }, [building, onShowToast]);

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

  const open = useCallback(() => {
    onLeaveTools();
    setFrame(null);
    setPhase("view");
  }, [onLeaveTools, setPhase]);

  const variation = parseSeed(draft.variation);
  const issue = simulationIssue(session);
  const worldIsBusy = building || session.simRunning || session.eroding;
  const canCreate = issue === null && !worldIsBusy && frame !== null && variation !== null;
  const editHeight = session.meta?.edit_height ?? 512;
  const cellM = frame ? regionCellM(frame, draft.detail, editHeight) : null;
  const create = useCallback(async () => {
    if (!frame || variation === null) return;
    const { name, ruggedness, detail } = draft;
    setBuild({ fraction: 0 });
    const spec = { ...frame, name: name.trim() || defaultName, ruggedness, variation, detail };
    const created = await handleCreateRegion(spec, setBuild);
    setBuild(null);
    if (created) open();
  }, [defaultName, draft, frame, handleCreateRegion, open, variation]);

  const cancelBuild = useCallback(() => void bridge.cancelCreateRegion(), [bridge]);
  const changeDraft = useCallback(
    (change: Partial<RegionDraft>) => setDraft((before) => ({ ...before, ...change })),
    [],
  );

  /** Takes one step back; `false` when Escape is not for the regions. */
  const escape = useCallback((): boolean => {
    if (!picking) return viewed !== null;
    // A map being made is cancelled with its own button, not by accident.
    if (building) return true;
    if (frame) setFrame(null);
    else leave();
    return true;
  }, [building, frame, leave, picking, viewed]);

  const canvasView = useMemo<RegionCanvasView | null>(
    () => (picking ? { frame, cellM, existing, onChange: building ? null : setFrame } : null),
    [building, cellM, existing, frame, picking],
  );

  return {
    /** Whether `toggle` has anything to do: maps need a world that was simulated before. */
    available: picking || Boolean(session.meta?.has_simulation),
    picking,
    /** The regional map that takes the place of the world map. */
    viewed,
    existing,
    frame,
    setFrame,
    cellM,
    draft,
    changeDraft,
    defaultName,
    simulationIssue: issue,
    canCreate,
    create,
    /** Progress of the map being made. */
    build: building ? build : null,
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
