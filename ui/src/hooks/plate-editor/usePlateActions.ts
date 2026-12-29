import { useCallback, useMemo } from "react";

import type { PlateEdit, PlatePreview } from "../../bridge";
import { DEFAULT_PLATE_EDIT } from "../../lib/engine.generated";
import type { LatLon } from "../../lib/globe";
import {
  areNeighbours,
  nearestBoundary,
  newGesture,
  plateAt,
  plateName,
  splitLine,
  type DrawPhase,
} from "../../lib/plates";
import type { PlateDrawing } from "./usePlateDrawing";
import type { PlateSelection } from "./usePlateSelection";

interface PlateActionArgs {
  preview: PlatePreview | null;
  drawing: PlateDrawing;
  selection: PlateSelection;
  apply: (edit: PlateEdit, gesture: string) => void;
  onShowToast: (message: string) => void;
}

/** Turns what is drawn on the map into changes. */
export function usePlateStrokes({ preview, drawing, selection, apply }: PlateActionArgs) {
  const { drawnLine, setDrawnLine, setTool, extendLand } = drawing;
  const { selectPlate } = selection;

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
      selectPlate(preview.next_plate_id);
      setTool("select");
    },
    [apply, preview, selectPlate, setDrawnLine, setTool],
  );
  const cutLine = useMemo(
    () => (preview && drawnLine ? splitLine(preview, ...drawnLine) : null),
    [drawnLine, preview],
  );

  /**
   * Follows the stroke painted with the continent tool; it becomes a change once it is "done". The
   * tool stays in hand, because further strokes extend the continent.
   */
  const paintLand = useCallback(
    (from: LatLon, to: LatLon, phase: DrawPhase) => {
      const painted = extendLand(from, to, phase);
      if (painted && preview) apply(painted, newGesture());
    },
    [apply, extendLand, preview],
  );

  return { drawLine, cutLine, paintLand };
}

/** Changes to the plates picked by clicking them or their handles. */
export function usePlatePicking(args: PlateActionArgs) {
  const { preview, drawing, selection, apply, onShowToast } = args;
  const { tool, setTool } = drawing;
  const { selected, selectPlate } = selection;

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
    [apply, onShowToast, preview, selectPlate, setTool],
  );

  /** Handles a click on a plate or its handle. */
  const pickPlate = useCallback(
    (id: number) => {
      if (tool === "join" && selected) joinPlates(selected.id, id);
      else selectPlate(id);
    },
    [joinPlates, selectPlate, selected, tool],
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
  }, [apply, selected, setTool]);

  return { joinPlates, pickPlate, removeContinent };
}

interface MapClickArgs extends PlateActionArgs {
  pickPlate: (id: number) => void;
  paintLand: (from: LatLon, to: LatLon, phase: DrawPhase) => void;
}

/** Handles a click on the map: `reachDeg` is how near a boundary it must be to mean that one. */
export function usePlateMapClick(args: MapClickArgs) {
  const { preview, drawing, selection, apply, onShowToast, pickPlate, paintLand } = args;
  const { tool, setTool } = drawing;
  const { selected, selectPlate, selectBoundary } = selection;

  return useCallback(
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
        selectPlate(preview.next_plate_id);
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
      if (piece) selectBoundary(point, piece);
      else pickPlate(under.id);
    },
    [apply, onShowToast, paintLand, pickPlate, preview, selectBoundary, selectPlate, selected, setTool, tool],
  );
}
