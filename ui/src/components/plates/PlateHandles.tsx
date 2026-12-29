import { memo } from "react";

import type { PlateInfo } from "../../bridge";
import { arrowScale, type LandStroke, type SplitLine } from "../../lib/plates";
import { degreesPerPixel } from "../../webgl/camera";
import { toScreen, type MapView } from "../../webgl/mapView";
import { PlateArrow } from "./PlateArrow";
import { CutLine, PaintedStroke } from "./PlateDrawings";
import { PlateMarker } from "./PlateMarker";
import { usePlateDrag, type PlateDragTarget } from "./usePlateDrag";

export interface PlateHandlesProps extends Pick<PlateDragTarget, "onMove" | "onSetMotion"> {
  plates: readonly PlateInfo[];
  selected: PlateInfo | null;
  /** The line being drawn to split a plate. */
  cutLine: SplitLine | null;
  /** The land being painted. */
  stroke: LandStroke | null;
  /** Whether the current tool works on the map itself, so that handles let every press through. */
  pressThrough: boolean;
  onSelect: (id: number) => void;
}

/**
 * Handles of the plates being edited, drawn above the map. Positions are always converted to and
 * from the globe, so the flat map and the globe work alike.
 */
export const PlateHandles = memo(function PlateHandles(props: PlateHandlesProps & MapView) {
  const { plates, selected, cutLine, stroke, pressThrough, onSelect, onMove, onSetMotion } = props;
  const { viewMode, widthPx, heightPx } = props;
  const scale = arrowScale(degreesPerPixel(viewMode, widthPx, heightPx, props.cam2d, props.cam3d));
  const drag = usePlateDrag(props, { selected, scale, onMove, onSetMotion });
  if (widthPx <= 0 || heightPx <= 0) return null;

  const grab = pressThrough ? "" : "pointer-events-auto";
  // The selected plate comes last, above all others.
  const ordered = [...plates].sort(
    (a, b) => Number(a.id === selected?.id) - Number(b.id === selected?.id),
  );
  return (
    <svg
      data-testid="plate-handles"
      className="pointer-events-none absolute inset-0 h-full w-full overflow-hidden"
    >
      {stroke && <PaintedStroke view={props} stroke={stroke} />}
      {ordered.map((info) => {
        const isSelected = info.id === selected?.id;
        const at = toScreen(props, { lat: info.lat_deg, lon: info.lon_deg });
        if (!at) return null;
        const shared = { info, isSelected, grab, drag };
        return (
          <g key={info.id} opacity={isSelected || !selected ? 1 : 0.7}>
            <PlateArrow {...shared} view={props} scale={scale} />
            <PlateMarker {...shared} at={at} onSelect={onSelect} />
          </g>
        );
      })}
      {cutLine && <CutLine view={props} line={cutLine} />}
    </svg>
  );
});
