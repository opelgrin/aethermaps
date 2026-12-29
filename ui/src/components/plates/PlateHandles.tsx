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
  type LatLon,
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

/** Path on the screen from a handle to `tip`; `null` where the globe hides part of it. */
function arrowPath(view: ViewProps, info: PlateInfo, lengthDeg: number): ScreenPoint[] | null {
  const from = { lat: info.lat_deg, lon: info.lon_deg };
  const start = toScreen(view, from);
  if (!start) return null;
  const pxPerLonDeg =
    view.widthPx / (2 * worldHalfSpan2D(view.widthPx / view.heightPx, view.cam2d.zoom).halfLonDeg);
  const path = [start];
  let previous = from;
  let x = start.x;
  for (let i = 1; i <= SHAFT_POINTS; i++) {
    const point = destination(from, info.bearing_deg, (lengthDeg * i) / SHAFT_POINTS);
    if (view.viewMode === "3d") {
      const screen = toScreen(view, point);
      if (!screen) return null;
      path.push(screen);
    } else {
      // Follow the shaft across the edge of the map instead of jumping to its other side.
      x += wrapLonDeg(point.lon - previous.lon) * pxPerLonDeg;
      const aspect = view.widthPx / view.heightPx;
      path.push({ x, y: latLonToScreen2D(point.lat, point.lon, aspect, view.cam2d).ny * view.heightPx });
      previous = point;
    }
  }
  return path;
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
  const { plates, selected, onSelect, onMove, onSetMotion, viewMode, widthPx, heightPx } = props;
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
                    className="pointer-events-auto cursor-grab touch-none active:cursor-grabbing"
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
              className={`pointer-events-auto touch-none ${isSelected ? "cursor-move" : "cursor-pointer"}`}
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
                  ? `Drag to move ${info.radius_km === null ? "this continent" : "this ocean plate"}`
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
    </svg>
  );
});
