import type { RegionFrame } from "../../bridge";
import type { LatLon } from "../../lib/globe";
import {
  FRAME_GRIPS,
  frameBetween,
  frameCenter,
  gripPoint,
  isInFrame,
  moveFrame,
  resizeFrame,
  type FrameGrip,
} from "../../lib/regions";
import { fromScreen, toScreen, type MapView, type ScreenPoint } from "../../webgl/mapView";

/** How close to a grip a press takes hold of it. */
const GRIP_REACH_PX = 10;
/** How close to the middle of a frame a press moves it, however small the frame is. */
const MOVE_REACH_PX = 10;
/** Sides shorter than this only have grips at their ends. */
const SIDE_GRIP_MIN_PX = 48;
/** Frames smaller than this have no grips. */
const GRIP_MIN_PX = 14;

export interface PlacedGrip {
  grip: FrameGrip;
  at: ScreenPoint;
}

function distancePx(a: ScreenPoint, b: ScreenPoint): number {
  return Math.hypot(a.x - b.x, a.y - b.y);
}

/** Grips of a frame that can be seen and are far enough apart to be used. */
export function placedGrips(view: MapView, frame: RegionFrame): PlacedGrip[] {
  const lengthPx = (a: FrameGrip, b: FrameGrip) => {
    const [from, to] = [toScreen(view, gripPoint(frame, a)), toScreen(view, gripPoint(frame, b))];
    return from && to ? distancePx(from, to) : Infinity;
  };
  const widthPx = lengthPx({ east: -1, north: 0 }, { east: 1, north: 0 });
  const heightPx = lengthPx({ east: 0, north: -1 }, { east: 0, north: 1 });
  if (Math.max(widthPx, heightPx) < GRIP_MIN_PX) return [];
  return FRAME_GRIPS.flatMap((grip) => {
    if (grip.east === 0 && widthPx < SIDE_GRIP_MIN_PX) return [];
    if (grip.north === 0 && heightPx < SIDE_GRIP_MIN_PX) return [];
    const at = toScreen(view, gripPoint(frame, grip));
    return at ? [{ grip, at }] : [];
  });
}

/** What a press at `pointer` takes hold of; `null` beside the frame. */
export function framePartAt(
  view: MapView,
  frame: RegionFrame,
  pointer: ScreenPoint,
): PlacedGrip | "inside" | null {
  const nearest = placedGrips(view, frame)
    .map((placed) => ({ placed, px: distancePx(placed.at, pointer) }))
    .filter(({ px }) => px <= GRIP_REACH_PX)
    .sort((a, b) => a.px - b.px)[0];
  if (nearest) return nearest.placed;
  const point = fromScreen(view, pointer);
  if (point && isInFrame(frame, point)) return "inside";
  const middle = toScreen(view, frameCenter(frame));
  return middle && distancePx(middle, pointer) <= MOVE_REACH_PX ? "inside" : null;
}

const RESIZE_CURSORS = ["ew-resize", "nwse-resize", "ns-resize", "nesw-resize"] as const;

/** Cursor that shows what a press at `pointer` would do. */
export function frameCursor(view: MapView, frame: RegionFrame | null, pointer: ScreenPoint): string {
  if (!frame) return fromScreen(view, pointer) ? "crosshair" : "grab";
  const part = framePartAt(view, frame, pointer);
  if (part === null) return "grab";
  if (part === "inside") return "move";
  // On the globe a frame may stand at any angle.
  const middle = toScreen(view, frameCenter(frame));
  if (!middle) return "move";
  const angle = Math.atan2(part.at.y - middle.y, part.at.x - middle.x);
  const { east, north } = part.grip;
  // Corners pull along the diagonal, whatever the shape of the frame.
  const eighths =
    east !== 0 && north !== 0 && view.viewMode === "2d"
      ? east === north
        ? 3
        : 1
      : Math.round(angle / (Math.PI / 4));
  return RESIZE_CURSORS[((eighths % 4) + 4) % 4] ?? "move";
}

/** A frame being drawn, moved, or resized. */
export interface FrameDrag {
  /** The frame as it was, to go back to when the drag is broken off. */
  before: RegionFrame | null;
  /** The frame while the pointer is over `to`. */
  follow: (to: LatLon) => RegionFrame;
}

/** Starts to drag what lies under the pointer; `null` where that is just the map. */
export function startFrameDrag(
  view: MapView,
  frame: RegionFrame | null,
  pointer: ScreenPoint,
): FrameDrag | null {
  const from = fromScreen(view, pointer);
  if (!frame) return from && { before: null, follow: (to) => frameBetween(from, to) };
  const part = framePartAt(view, frame, pointer);
  if (part === null) return null;
  if (part === "inside") {
    return from && { before: frame, follow: (to) => moveFrame(frame, from, to) };
  }
  return { before: frame, follow: (to) => resizeFrame(frame, part.grip, to) };
}
