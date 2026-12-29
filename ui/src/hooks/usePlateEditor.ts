import { useCallback, useMemo, useState } from "react";

import type { EngineBridge, PlateEdit, PlateInfo } from "../bridge";
import { withPendingEdit } from "../lib/plates";
import { usePlateMapClick, usePlatePicking, usePlateStrokes } from "./plate-editor/usePlateActions";
import { usePlateDrawing } from "./plate-editor/usePlateDrawing";
import { usePlateHistory } from "./plate-editor/usePlateHistory";
import { usePlatePreview } from "./plate-editor/usePlatePreview";
import { usePlateSelection } from "./plate-editor/usePlateSelection";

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
  const history = usePlateHistory();
  const { steps, undone, apply, drop, reset: resetHistory } = history;
  const drawing = usePlateDrawing();
  const { tool, setTool, putDownTool } = drawing;

  const onReject = useCallback(
    (edit: PlateEdit, message: string, isLatest: boolean) => {
      onShowToast(message);
      drop(edit);
      // A line that missed is best drawn again at once, unless the user has moved on.
      if (isLatest && edit.kind === "split_plate") setTool("split");
    },
    [drop, onShowToast, setTool],
  );
  const onFail = useCallback(
    (message: string) => {
      onShowToast(message);
      setEditedWorldId(null);
    },
    [onShowToast],
  );
  const live = usePlatePreview({ bridge, active, steps, draft: drawing.draft, onReject, onFail });
  const { preview, clear: clearPreview, reset: resetPreview } = live;

  const plates = useMemo<readonly PlateInfo[]>(
    () => withPendingEdit(preview?.plates ?? [], steps[steps.length - 1]?.edit),
    [preview, steps],
  );
  const selection = usePlateSelection(preview, plates);
  const { selected, boundary, selectPlate } = selection;

  const actionArgs = { preview, drawing, selection, apply, onShowToast };
  const { drawLine, cutLine, paintLand } = usePlateStrokes(actionArgs);
  const { joinPlates, pickPlate, removeContinent } = usePlatePicking(actionArgs);
  const clickMap = usePlateMapClick({ ...actionArgs, pickPlate, paintLand });

  const start = useCallback(() => {
    resetHistory();
    resetPreview();
    selectPlate(null);
    putDownTool();
    setEditedWorldId(worldId);
  }, [putDownTool, resetHistory, resetPreview, selectPlate, worldId]);

  const stop = useCallback(() => {
    setEditedWorldId(null);
    clearPreview();
  }, [clearPreview]);

  /** Takes one step back from the current mode or selection; `false` when there is none. */
  const escape = useCallback((): boolean => {
    if (tool !== "select") putDownTool();
    else if (selected || boundary) selectPlate(null);
    else return false;
    return true;
  }, [boundary, putDownTool, selectPlate, selected, tool]);

  return {
    active,
    start,
    stop,
    preview: active ? preview : null,
    request: live.request,
    plates,
    selected,
    boundary,
    tool,
    toggleTool: drawing.toggleTool,
    cutLine,
    drawLine,
    geology: drawing.geology,
    setGeology: drawing.setGeology,
    widthKm: drawing.widthKm,
    setWidthKm: drawing.setWidthKm,
    stroke: drawing.stroke,
    paintLand,
    /** Whether the world is a single plate of ocean floor, on which nothing was built yet. */
    isBlank: plates.length === 1 && plates[0]?.continents === 0,
    removeContinent,
    joinPlates,
    pickPlate,
    keepOceanShare: live.keepOceanShare,
    setKeepOceanShare: live.setKeepOceanShare,
    changeCount: steps.length,
    canUndo: steps.length > 0,
    canRedo: undone.length > 0,
    undo: history.undo,
    redo: history.redo,
    apply,
    clickMap,
    escape,
  };
}

export type PlateEditor = ReturnType<typeof usePlateEditor>;
