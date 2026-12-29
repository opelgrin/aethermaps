import { memo, useEffect, useRef } from "react";

import type { PlateInfo } from "../../bridge";
import {
  arrowLengthDeg,
  arrowScale,
  destination,
  motionFromTip,
  newGesture,
  plateColor,
  plateName,
  type DrawPhase,
  type GlobePath,
  type LatLon,
  type SplitLine,
} from "../../lib/plates";
import {
  degreesPerPixel,
  latLonToScreen2D,
  latLonToScreen3D,
  screenToLatLon2D,
  screenToLatLon3D,
  wrapLonDeg,
  worldHalfSpan2D,
} from "../../webgl/camera";
import type { Camera2D, Camera3D, ViewMode } from "../../webgl/types";

export interface PlateHandlesProps {
  plates: readonly PlateInfo[];
  selected: PlateInfo | null;
  /** The line being drawn to split a plate. */
  cutLine: SplitLine | null;
  /**
   * Set while the user can draw a line, which then takes the place of panning. The handles let
   * every press through to the map meanwhile.
   */
  onDrawLine: ((from: LatLon, to: LatLon, phase: DrawPhase) => void) | null;
  onSelect: (id: number) => void;
  onMove: (id: number, to: LatLon, gesture: string) => void;
  onSetMotion: (
    info: PlateInfo,
    motion: { speed_cm_yr: number; bearing_deg: number },
    gesture: string,
  ) => void;
}

interface ViewProps {
  viewMode: ViewMode;
  widthPx: number;
  heightPx: number;
  cam2d: Camera2D;
  cam3d: Camera3D;
}

interface ScreenPoint {
  x: number;
  y: number;
}

/** Points along an arrow's shaft, enough to follow its curve on the map. */
const SHAFT_POINTS = 12;
const HANDLE_RADIUS_PX = 11;
const TIP_RADIUS_PX = 9;
/** Speeds below this get no arrow (`cm/yr`); it still shows on the selected plate, to be dragged. */
const MIN_ARROW_CM_YR = 0.05;

function toScreen(view: ViewProps, point: LatLon): ScreenPoint | null {
  const aspect = view.widthPx / view.heightPx;
  const { nx, ny, visible } =
    view.viewMode === "2d"
      ? latLonToScreen2D(point.lat, point.lon, aspect, view.cam2d)
      : latLonToScreen3D(point.lat, point.lon, aspect, view.cam3d);
  return visible ? { x: nx * view.widthPx, y: ny * view.heightPx } : null;
}

/** Screen positions of a path; `null` where the globe hides a point. */
function pathOnScreen(view: ViewProps, { points, middle }: GlobePath): (ScreenPoint | null)[] {
  if (view.viewMode === "3d") return points.map((point) => toScreen(view, point));
  const aspect = view.widthPx / view.heightPx;
  const pxPerLonDeg = view.widthPx / (2 * worldHalfSpan2D(aspect, view.cam2d.zoom).halfLonDeg);
  const flat = points.map(({ lat, lon }) => {
    const { nx, ny } = latLonToScreen2D(lat, lon, aspect, view.cam2d);
    return { x: nx * view.widthPx, y: ny * view.heightPx };
  });
  // Follow the path across the edge of the map instead of jumping to its other side.
  const follow = (at: number, previous: number) => {
    const [point, before] = [points[at], points[previous]];
    const [here, there] = [flat[at], flat[previous]];
    if (!point || !before || !here || !there) return;
    here.x = there.x + wrapLonDeg(point.lon - before.lon) * pxPerLonDeg;
  };
  for (let i = middle + 1; i < points.length; i++) follow(i, i - 1);
  for (let i = middle - 1; i >= 0; i--) follow(i, i + 1);
  return flat;
}

/** Path on the screen from a handle to `tip`; `null` where the globe hides part of it. */
function arrowPath(view: ViewProps, info: PlateInfo, lengthDeg: number): ScreenPoint[] | null {
  const from = { lat: info.lat_deg, lon: info.lon_deg };
  if (!toScreen(view, from)) return null;
  const points = Array.from({ length: SHAFT_POINTS + 1 }, (_, i) =>
    destination(from, info.bearing_deg, (lengthDeg * i) / SHAFT_POINTS),
  );
  const path = pathOnScreen(view, { points, middle: 0 }).filter((point) => point !== null);
  return path.length === points.length ? path : null;
}

/** SVG path data of the visible stretches of a path. */
function visiblePath(path: readonly (ScreenPoint | null)[]): string {
  return path
    .map((p, i) => (p ? `${path[i - 1] ? "L" : "M"}${p.x.toFixed(1)} ${p.y.toFixed(1)}` : ""))
    .join("");
}

/** The line being drawn, and the course on which the cut carries on through the plate. */
function CutLine({ view, line }: { view: ViewProps; line: SplitLine }) {
  const cut = visiblePath(pathOnScreen(view, line.cut));
  const drawn = visiblePath(pathOnScreen(view, line.drawn));
  return (
    <g data-testid="plate-cut-line" data-plate={line.plate} fill="none" strokeLinecap="round">
      <path d={cut} stroke="#000" strokeOpacity={0.55} strokeWidth={4.5} strokeDasharray="7 8" />
      <path d={cut} stroke="#fff" strokeWidth={2} strokeDasharray="7 8" />
      <path d={drawn} stroke="#000" strokeOpacity={0.55} strokeWidth={6} />
      <path d={drawn} stroke="#fff" strokeWidth={3} />
    </g>
  );
}

function headPoints(tip: ScreenPoint, before: ScreenPoint, size: number): string {
  const angle = Math.atan2(tip.y - before.y, tip.x - before.x);
  const corner = (turn: number, length: number) =>
    `${tip.x + length * Math.cos(angle + turn)},${tip.y + length * Math.sin(angle + turn)}`;
  return [corner(0, size), corner(2.45, size), corner(-2.45, size)].join(" ");
}

const cssColor = (id: number) => `rgb(${plateColor(id).join(" ")})`;

/**
 * Handles of the plates being edited, drawn above the map. Positions are always converted to and
 * from the globe, so the flat map and the globe work alike.
 */
export const PlateHandles = memo(function PlateHandles(props: PlateHandlesProps & ViewProps) {
  const { plates, selected, cutLine, onDrawLine, onSelect, onMove, onSetMotion } = props;
  const { viewMode, widthPx, heightPx } = props;
  const grab = onDrawLine ? "" : "pointer-events-auto";
  const frameRef = useRef<number | null>(null);
  const dragRef = useRef<{ kind: "move" | "tip"; gesture: string; dx: number; dy: number } | null>(
    null,
  );
  useEffect(
    () => () => {
      if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
    },
    [],
  );
  if (widthPx <= 0 || heightPx <= 0) return null;

  const scale = arrowScale(degreesPerPixel(viewMode, widthPx, heightPx, props.cam2d, props.cam3d));

  const startDrag = (
    event: React.PointerEvent<SVGElement>,
    kind: "move" | "tip",
    at: ScreenPoint,
  ) => {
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
    const nx = (event.clientX + current.dx) / widthPx;
    const ny = (event.clientY + current.dy) / heightPx;
    if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
    frameRef.current = window.requestAnimationFrame(() => {
      frameRef.current = null;
      const aspect = widthPx / heightPx;
      let point: LatLon;
      if (viewMode === "2d") {
        point = screenToLatLon2D(nx, ny, aspect, props.cam2d);
      } else {
        const hit = screenToLatLon3D(nx, ny, aspect, props.cam3d);
        // Beyond the edge of the globe there is nowhere to go until the user turns it.
        if (!hit.hit) return;
        point = hit;
      }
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
  const dragHandlers = {
    onPointerMove: drag,
    onPointerUp: endDrag,
    onPointerCancel: endDrag,
    onLostPointerCapture: endDrag,
  };

  // The selected plate comes last, above all others.
  const ordered = [...plates].sort(
    (a, b) => Number(a.id === selected?.id) - Number(b.id === selected?.id),
  );
  return (
    <svg
      data-testid="plate-handles"
      className="pointer-events-none absolute inset-0 h-full w-full overflow-hidden"
    >
      {ordered.map((info) => {
        const isSelected = info.id === selected?.id;
        const at = toScreen(props, { lat: info.lat_deg, lon: info.lon_deg });
        if (!at) return null;
        const lengthDeg = arrowLengthDeg(info.speed_cm_yr, scale);
        const path =
          isSelected || info.speed_cm_yr >= MIN_ARROW_CM_YR
            ? arrowPath(props, info, lengthDeg)
            : null;
        const tip = path?.[path.length - 1];
        const before = path?.[path.length - 2];
        const line = path?.map((p) => `${p.x},${p.y}`).join(" ");
        return (
          <g key={info.id} opacity={isSelected || !selected ? 1 : 0.7}>
            {tip && before && (
              <>
                <g fill="none" strokeLinecap="round" strokeLinejoin="round">
                  <polyline points={line} stroke="#000" strokeOpacity={0.55} strokeWidth={isSelected ? 6 : 4.5} />
                  <polyline points={line} stroke="#fff" strokeWidth={isSelected ? 3 : 2} />
                </g>
                <polygon
                  points={headPoints(tip, before, isSelected ? 10 : 7)}
                  fill="#fff"
                  stroke="#000"
                  strokeOpacity={0.55}
                  strokeWidth={1.5}
                  strokeLinejoin="round"
                />
                {isSelected && (
                  <circle
                    data-testid="plate-motion-handle"
                    cx={tip.x}
                    cy={tip.y}
                    r={TIP_RADIUS_PX + 6}
                    fill="transparent"
                    className={`${grab} cursor-grab touch-none active:cursor-grabbing`}
                    onPointerDown={(e) => startDrag(e, "tip", tip)}
                    {...dragHandlers}
                  >
                    <title>Drag to set direction and speed</title>
                  </circle>
                )}
              </>
            )}
            <g
              data-testid={`plate-handle-${info.id}`}
              data-selected={isSelected}
              data-lat={info.lat_deg.toFixed(2)}
              data-lon={info.lon_deg.toFixed(2)}
              transform={`translate(${at.x} ${at.y})`}
              className={`${grab} touch-none ${isSelected ? "cursor-move" : "cursor-pointer"}`}
              onPointerDown={(e) => {
                if (isSelected) startDrag(e, "move", at);
              }}
              onClick={() => {
                if (!isSelected) onSelect(info.id);
              }}
              {...(isSelected ? dragHandlers : {})}
            >
              <title>
                {isSelected
                  ? `Drag to move ${info.continents === 0 ? "this ocean plate" : info.continents === 1 ? "this continent" : "these continents"}`
                  : `Select ${plateName(info.id)}`}
              </title>
              {isSelected && (
                <>
                  <circle r={HANDLE_RADIUS_PX + 6} fill="#000" fillOpacity={0.35} stroke="#fff" strokeWidth={2} />
                  {[0, 90, 180, 270].map((turn) => (
                    <path
                      key={turn}
                      d={`M-3.5 ${-HANDLE_RADIUS_PX - 9} L0 ${-HANDLE_RADIUS_PX - 14} L3.5 ${-HANDLE_RADIUS_PX - 9} Z`}
                      transform={`rotate(${turn})`}
                      fill="#fff"
                      stroke="#000"
                      strokeOpacity={0.55}
                    />
                  ))}
                </>
              )}
              <circle
                r={HANDLE_RADIUS_PX}
                fill={cssColor(info.id)}
                stroke={isSelected ? "#fff" : "#000"}
                strokeOpacity={isSelected ? 1 : 0.6}
                strokeWidth={isSelected ? 2 : 1.5}
              />
              <text
                textAnchor="middle"
                dominantBaseline="central"
                fontSize={11}
                fontWeight={700}
                fill="#fff"
                stroke="#000"
                strokeOpacity={0.6}
                strokeWidth={2.5}
                paintOrder="stroke"
                className="select-none"
              >
                {info.id + 1}
              </text>
            </g>
          </g>
        );
      })}
      {cutLine && <CutLine view={props} line={cutLine} />}
    </svg>
  );
});
