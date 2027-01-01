import { useCallback, useState } from "react";

import type { EngineBridge } from "../bridge";
import type { ToolHotkeys } from "../lib/hotkeys";
import { usePlateEditor, type PlateEditor } from "./usePlateEditor";
import type { WorldSession } from "./useWorldSession";

/** What the user is asked before something they made is given up. */
export type PlateQuestion = "replace" | "discard";

interface UsePlateModeArgs {
  bridge: EngineBridge;
  session: WorldSession;
  onShowToast: (message: string) => void;
  /** Clears away what belongs to finished terrain, before plate editing starts. */
  onLeaveTerrain: () => void;
  /** Puts down a brush that was taken up while the terrain settled. */
  onPutDownBrush: () => void;
}

const noop = () => {};

/** Tool keys while plates are edited: those for finished terrain rest. */
function plateHotkeys(editor: PlateEditor, rebuilding: boolean): ToolHotkeys {
  const { tool, toggleTool, widthKm, setWidthKm } = editor;
  return {
    selectTool: (next) => {
      if (next === "inspect" && tool !== "select") toggleTool("select");
    },
    selectPlateTool: rebuilding ? undefined : toggleTool,
    adjustBrushRadius: (scale) => {
      if (tool === "continent") setWidthKm(widthKm * scale);
    },
    toggleLastBrush: noop,
    toggleZenMode: noop,
    toggleErosionPopover: noop,
    toggleLayersPopover: noop,
    toggleRightPanel: noop,
    togglePlayTimeline: noop,
    stepMonth: noop,
  };
}

/**
 * The "Edit plates" task within the app: when it can start, how it ends, and what it holds back or
 * takes over from the rest of the app meanwhile. The changes themselves are up to `editor`.
 */
export function usePlateMode(args: UsePlateModeArgs) {
  const { bridge, session, onShowToast, onLeaveTerrain, onPutDownBrush } = args;
  const { rebuildingPlates: rebuilding, handleRebuildPlates, settleTerrain } = session;
  const editor = usePlateEditor({ bridge, worldId: session.worldCount, onShowToast });
  const { active, start: startEditor, stop, changeCount, request, escape: escapeEditor } = editor;
  const [question, setQuestion] = useState<PlateQuestion | null>(null);
  const closeQuestion = useCallback(() => setQuestion(null), []);

  const available = Boolean(session.meta?.has_plates);
  const busy = session.eroding || session.simRunning || session.creatingWorld;
  const start = useCallback(async () => {
    onLeaveTerrain();
    setQuestion(null);
    // The preview takes the place of the terrain on the map, so brush stamps have to land first.
    if (!(await settleTerrain())) return;
    onPutDownBrush();
    startEditor();
  }, [onLeaveTerrain, onPutDownBrush, settleTerrain, startEditor]);

  /** Holds back actions on the whole project while plate changes are neither built nor dropped. */
  const blocks = useCallback((): boolean => {
    if (active) onShowToast("Build the terrain or cancel your plate changes first");
    return active;
  }, [active, onShowToast]);

  const discard = useCallback(() => {
    setQuestion(null);
    stop();
  }, [stop]);
  /** Ends the task, after asking if there are changes to lose. */
  const cancel = useCallback(() => {
    if (changeCount > 0) setQuestion("discard");
    else stop();
  }, [changeCount, stop]);

  const build = useCallback(async () => {
    setQuestion(null);
    if (request && (await handleRebuildPlates(request))) stop();
  }, [handleRebuildPlates, request, stop]);
  const replacesSculpting = editor.preview?.sculpted ?? false;
  /** Builds the terrain, after asking if it would replace sculpting. */
  const requestBuild = useCallback(() => {
    if (replacesSculpting) setQuestion("replace");
    else void build();
  }, [build, replacesSculpting]);

  /** Takes one step back from whatever is open; `false` when Escape is not for the plates. */
  const escape = useCallback((): boolean => {
    if (question) setQuestion(null);
    else if (!active) return false;
    else if (!rebuilding && !escapeEditor()) cancel();
    return true;
  }, [active, cancel, escapeEditor, question, rebuilding]);

  return {
    editor,
    active,
    rebuilding,
    available,
    busy,
    start,
    blocks,
    cancel,
    requestBuild,
    build,
    discard,
    question: active ? question : null,
    closeQuestion,
    escape,
    hasChanges: active && changeCount > 0,
    /** Tool keys while plates are edited; `null` leaves them to the terrain. */
    hotkeys: active ? plateHotkeys(editor, rebuilding) : null,
  };
}

export type PlateMode = ReturnType<typeof usePlateMode>;

export interface EditHistory {
  canUndo: boolean;
  canRedo: boolean;
  undo: () => void;
  redo: () => void;
}

/** The history that undo and redo act on: that of the plates or realms while they are edited. */
export function useActiveHistory(
  { editor, active, rebuilding }: PlateMode,
  realms: EditHistory | null,
  session: WorldSession,
): EditHistory {
  const { undo: undoPlates, redo: redoPlates } = editor;
  const { handleUndo: undoTerrain, handleRedo: redoTerrain } = session;
  const undo = useCallback(() => {
    if (!active) undoTerrain();
    else if (!rebuilding) undoPlates();
  }, [active, rebuilding, undoPlates, undoTerrain]);
  const redo = useCallback(() => {
    if (!active) redoTerrain();
    else if (!rebuilding) redoPlates();
  }, [active, rebuilding, redoPlates, redoTerrain]);
  if (realms) return realms;
  return {
    canUndo: active ? editor.canUndo && !rebuilding : session.canUndo,
    canRedo: active ? editor.canRedo && !rebuilding : session.canRedo,
    undo,
    redo,
  };
}
