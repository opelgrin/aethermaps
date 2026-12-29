import { useEffect, useRef } from "react";

import type { PlateInfo } from "../../bridge";
import type { LatLon } from "../../lib/globe";
import { motionFromTip, newGesture, type ArrowScale } from "../../lib/plates";
import { screenToLatLon2D, screenToLatLon3D } from "../../webgl/camera";
import type { MapView, ScreenPoint } from "../../webgl/mapView";

/** What is dragged: the plate itself, or the tip of its arrow. */
type DragKind = "move" | "tip";

export interface PlateDragTarget {
  /** The plate whose handles can be dragged. */
  selected: PlateInfo | null;
  /** How long arrows are for their speed at the current zoom. */
  scale: ArrowScale;
  onMove: (id: number, to: LatLon, gesture: string) => void;
  onSetMotion: (
    info: PlateInfo,
    motion: { speed_cm_yr: number; bearing_deg: number },
    gesture: string,
  ) => void;
}

/** Point under a position within the map; `null` beside the globe. */
function pointAt(view: MapView, at: ScreenPoint): LatLon | null {
  const [nx, ny, aspect] = [at.x / view.widthPx, at.y / view.heightPx, view.widthPx / view.heightPx];
  if (view.viewMode === "2d") return screenToLatLon2D(nx, ny, aspect, view.cam2d);
  const hit = screenToLatLon3D(nx, ny, aspect, view.cam3d);
  // Beyond the edge of the globe there is nowhere to go until the user turns it.
  return hit.hit ? hit : null;
}

/** Drags the handles of the selected plate, at most once per frame. */
export function usePlateDrag(view: MapView, target: PlateDragTarget) {
  const { selected, scale, onMove, onSetMotion } = target;
  const frameRef = useRef<number | null>(null);
  const dragRef = useRef<{ kind: DragKind; gesture: string; dx: number; dy: number } | null>(null);
  useEffect(
    () => () => {
      if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
    },
    [],
  );

  const startDrag = (event: React.PointerEvent<SVGElement>, kind: DragKind, at: ScreenPoint) => {
    if (event.button !== 0) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    // The offset turns pointer positions into positions of the handle within the map, and keeps the
    // point that was grabbed under the pointer.
    dragRef.current = {
      kind,
      gesture: newGesture(),
      dx: at.x - event.clientX,
      dy: at.y - event.clientY,
    };
  };

  const drag = (event: React.PointerEvent<SVGElement>) => {
    const current = dragRef.current;
    if (!current || !selected) return;
    const at = { x: event.clientX + current.dx, y: event.clientY + current.dy };
    if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
    frameRef.current = window.requestAnimationFrame(() => {
      frameRef.current = null;
      const point = pointAt(view, at);
      if (!point) return;
      if (current.kind === "move") {
        onMove(selected.id, { lat: point.lat, lon: point.lon }, current.gesture);
      } else {
        onSetMotion(selected, motionFromTip(selected, point, scale), current.gesture);
      }
    });
  };

  const endDrag = () => {
    dragRef.current = null;
  };

  return {
    startDrag,
    /** For every element that `startDrag` is called on. */
    dragHandlers: {
      onPointerMove: drag,
      onPointerUp: endDrag,
      onPointerCancel: endDrag,
      onLostPointerCapture: endDrag,
    },
  };
}

export type PlateDrag = ReturnType<typeof usePlateDrag>;
