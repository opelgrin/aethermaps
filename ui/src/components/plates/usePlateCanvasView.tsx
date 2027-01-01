import { useCallback, useMemo } from "react";

import type { PlateInfo } from "../../bridge";
import type { PlateEditor } from "../../hooks/usePlateEditor";
import type { LatLon } from "../../lib/globe";
import { buildBoundaryGeometry, buildPlateLut, plateClassIds } from "../../webgl/plateLayer";
import type { OverlayOptions } from "../../webgl/types";
import type { PlateCanvasView } from "../WebGLMapCanvas";
import { BoundaryLegend } from "./PlateInfoPanel";

const NO_PLATES: readonly PlateInfo[] = [];

/** What the map shows while plates are being edited; `null` when they are not. */
export interface PlateMap {
  view: PlateCanvasView;
  width: number;
  height: number;
  elevation: Uint8Array;
  classIds: Uint8Array;
}

/** Turns the state of the plate editor into props of the map. `locked` hides the handles. */
export function usePlateCanvasView(editor: PlateEditor, locked: boolean): PlateMap | null {
  const { preview, plates, selected, boundary, tool, cutLine, stroke, widthKm } = editor;
  const { apply, pickPlate, clickMap, drawLine, paintLand } = editor;
  const selectedId = selected?.id ?? null;
  const [low, high] = [boundary?.lower ?? null, boundary?.upper ?? null];

  const litId = cutLine?.plate ?? selectedId;
  const lut = useMemo(() => buildPlateLut(litId), [litId]);
  const classIds = useMemo(() => (preview ? plateClassIds(preview.plate) : null), [preview]);
  const boundaries = useMemo(
    () =>
      preview
        ? buildBoundaryGeometry(preview, low === null || high === null ? null : [low, high])
        : null,
    [preview, low, high],
  );
  const legend = useMemo(() => <BoundaryLegend />, []);
  const onMove = useCallback(
    (plate: number, to: LatLon, gesture: string) =>
      apply({ kind: "move", plate, lat_deg: to.lat, lon_deg: to.lon }, gesture),
    [apply],
  );
  const onSetMotion = useCallback<PlateCanvasView["onSetMotion"]>(
    ({ id, spin_deg_per_myr }, motion, gesture) =>
      apply({ kind: "set_motion", plate: id, spin_deg_per_myr, ...motion }, gesture),
    [apply],
  );
  const onClickMap = useCallback<PlateCanvasView["onClickMap"]>(
    (point, reachDeg) => {
      if (!locked) clickMap(point, reachDeg);
    },
    [clickMap, locked],
  );

  const onDraw = locked
    ? null
    : tool === "split"
      ? drawLine
      : tool === "continent"
        ? paintLand
        : null;
  // Two plates are joined by clicking them, handles included.
  const pressThrough = onDraw !== null || tool === "remove_continent";
  const pointerRadiusKm = tool === "continent" && !locked ? widthKm / 2 : null;

  return useMemo(() => {
    if (!preview || !classIds) return null;
    return {
      view: {
        plates: locked ? NO_PLATES : plates,
        selected: locked ? null : selected,
        lut,
        boundaries,
        legend,
        cutLine,
        stroke,
        pressThrough,
        pointerRadiusKm,
        onDraw,
        onSelect: pickPlate,
        onMove,
        onSetMotion,
        onClickMap,
      },
      width: preview.width,
      height: preview.height,
      elevation: preview.elevation,
      classIds,
    };
  }, [
    boundaries, classIds, cutLine, legend, locked, lut, onClickMap, onDraw, onMove, onSetMotion,
    pickPlate, plates, pointerRadiusKm, pressThrough, preview, selected, stroke,
  ]);
}

/** Overlays that make sense on bare plates, following the user's own choices where they do. */
export function platesOverlays(overlays: OverlayOptions): OverlayOptions {
  return {
    ...overlays,
    coastlines: true,
    isolines: false,
    lakes: false,
    rivers: false,
    winds: false,
    oceanCurrents: false,
    plateBoundaries: false,
    borders: false,
    routes: false,
    cities: false,
    labels: false,
  };
}
