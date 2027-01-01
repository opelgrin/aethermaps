import { memo } from "react";

import type { PlateInfo } from "../../bridge";
import { destination } from "../../lib/globe";
import { arrowLengthDeg, arrowScale, type ArrowScale } from "../../lib/plates";
import { degreesPerPixel } from "../../webgl/camera";
import { pathOnScreen, toScreen, type MapView, type ScreenPoint } from "../../webgl/mapView";
import type { PlateDrag } from "./usePlateDrag";

/** Points along an arrow's shaft, enough to follow its curve on the map. */
const SHAFT_POINTS = 12;
const TIP_RADIUS_PX = 9;
/** Speeds below this get no arrow (`cm/yr`); it still shows on the selected plate, to be dragged. */
const MIN_ARROW_CM_YR = 0.05;

/** Path on the screen from a handle to `tip`; `null` where the globe hides part of it. */
function arrowPath(view: MapView, info: PlateInfo, lengthDeg: number): ScreenPoint[] | null {
  const from = { lat: info.lat_deg, lon: info.lon_deg };
  if (!toScreen(view, from)) return null;
  const points = Array.from({ length: SHAFT_POINTS + 1 }, (_, i) =>
    destination(from, info.bearing_deg, (lengthDeg * i) / SHAFT_POINTS),
  );
  const path = pathOnScreen(view, { points, middle: 0 }).filter((point) => point !== null);
  return path.length === points.length ? path : null;
}

function headPoints(tip: ScreenPoint, before: ScreenPoint, size: number): string {
  const angle = Math.atan2(tip.y - before.y, tip.x - before.x);
  const corner = (turn: number, length: number) =>
    `${tip.x + length * Math.cos(angle + turn)},${tip.y + length * Math.sin(angle + turn)}`;
  return [corner(0, size), corner(2.45, size), corner(-2.45, size)].join(" ");
}

interface PlateArrowProps {
  view: MapView;
  info: PlateInfo;
  isSelected: boolean;
  /** How long arrows are for their speed at the current zoom. */
  scale: ArrowScale;
  /** Class that lets the tip take presses, if it may. */
  grab?: string;
  drag?: PlateDrag;
}

/** Where a plate is going and how fast; the tip can be dragged while the plate is selected. */
export function PlateArrow({ view, info, isSelected, scale, grab = "", drag }: PlateArrowProps) {
  if (!isSelected && info.speed_cm_yr < MIN_ARROW_CM_YR) return null;
  const path = arrowPath(view, info, arrowLengthDeg(info.speed_cm_yr, scale));
  const tip = path?.[path.length - 1];
  const before = path?.[path.length - 2];
  if (!path || !tip || !before) return null;
  const line = path.map((p) => `${p.x},${p.y}`).join(" ");
  return (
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
      {isSelected && drag && (
        <circle
          data-testid="plate-motion-handle"
          cx={tip.x}
          cy={tip.y}
          r={TIP_RADIUS_PX + 6}
          fill="transparent"
          className={`${grab} cursor-grab touch-none active:cursor-grabbing`}
          onPointerDown={(e) => drag.startDrag(e, "tip", tip)}
          {...drag.dragHandlers}
        >
          <title>Drag to set direction and speed</title>
        </circle>
      )}
    </>
  );
}

/** Non-interactive plate motion arrows shown on the read-only Plates layer and Plate Lines overlay. */
export const PlateMotionArrows = memo(function PlateMotionArrows(
  props: { plates: readonly PlateInfo[] } & MapView,
) {
  const { plates, viewMode, widthPx, heightPx } = props;
  if (widthPx <= 0 || heightPx <= 0) return null;
  const scale = arrowScale(degreesPerPixel(viewMode, widthPx, heightPx, props.cam2d, props.cam3d));
  return (
    <svg
      data-testid="plate-motion-arrows"
      aria-hidden="true"
      className="pointer-events-none absolute inset-0 h-full w-full overflow-hidden"
    >
      <g opacity={0.85}>
        {plates.map((info) => (
          <PlateArrow key={info.id} view={props} info={info} isSelected={false} scale={scale} />
        ))}
      </g>
    </svg>
  );
});
