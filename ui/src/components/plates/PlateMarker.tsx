import type { PlateInfo } from "../../bridge";
import { cssRgb } from "../../lib/colorscales";
import { plateColor, plateName } from "../../lib/plates";
import type { ScreenPoint } from "../../webgl/mapView";
import type { PlateDrag } from "./usePlateDrag";

const HANDLE_RADIUS_PX = 11;

function markerHint({ id, continents }: PlateInfo, isSelected: boolean): string {
  if (!isSelected) return `Select ${plateName(id)}`;
  if (continents === 0) return "Drag to move this ocean plate";
  return `Drag to move ${continents === 1 ? "this continent" : "these continents"}`;
}

/** Ring and arrowheads around the marker of the selected plate: it can be dragged. */
function MoveRing() {
  return (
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
  );
}

interface PlateMarkerProps {
  info: PlateInfo;
  at: ScreenPoint;
  isSelected: boolean;
  /** Class that lets the marker take presses, if it may. */
  grab: string;
  drag: PlateDrag;
  onSelect: (id: number) => void;
}

/** The numbered handle of a plate: a click selects it, and then it can be dragged. */
export function PlateMarker({ info, at, isSelected, grab, drag, onSelect }: PlateMarkerProps) {
  return (
    <g
      data-testid={`plate-handle-${info.id}`}
      data-selected={isSelected}
      data-lat={info.lat_deg.toFixed(2)}
      data-lon={info.lon_deg.toFixed(2)}
      transform={`translate(${at.x} ${at.y})`}
      className={`${grab} touch-none ${isSelected ? "cursor-move" : "cursor-pointer"}`}
      onPointerDown={(e) => {
        if (isSelected) drag.startDrag(e, "move", at);
      }}
      onClick={() => {
        if (!isSelected) onSelect(info.id);
      }}
      {...(isSelected ? drag.dragHandlers : {})}
    >
      <title>{markerHint(info, isSelected)}</title>
      {isSelected && <MoveRing />}
      <circle
        r={HANDLE_RADIUS_PX}
        fill={cssRgb(plateColor(info.id))}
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
  );
}
