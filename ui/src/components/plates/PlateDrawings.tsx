import { KM_PER_DEG } from "../../lib/globe";
import type { LandStroke, SplitLine } from "../../lib/plates";
import { surfaceBand, surfacePath, type MapView } from "../../webgl/mapView";

/** The line being drawn, and the course on which the cut carries on through the plate. */
export function CutLine({ view, line }: { view: MapView; line: SplitLine }) {
  const cut = surfacePath(view, line.cut);
  const drawn = surfacePath(view, line.drawn);
  return (
    <g data-testid="plate-cut-line" data-plate={line.plate} fill="none" strokeLinecap="round">
      <path d={cut} stroke="#000" strokeOpacity={0.55} strokeWidth={4.5} strokeDasharray="7 8" />
      <path d={cut} stroke="#fff" strokeWidth={2} strokeDasharray="7 8" />
      <path d={drawn} stroke="#000" strokeOpacity={0.55} strokeWidth={6} />
      <path d={drawn} stroke="#fff" strokeWidth={3} />
    </g>
  );
}

/** Softens the edge of a stroke (`px`): it says about where land goes, not where the coast is. */
const STROKE_BLUR_PX = 3;

/** The ground covered by the stroke being painted. */
export function PaintedStroke({ view, stroke }: { view: MapView; stroke: LandStroke }) {
  const discs = surfaceBand(view, stroke.points, stroke.widthKm / 2 / KM_PER_DEG);
  return (
    <g
      data-testid="land-stroke"
      className="fill-pin-ring"
      opacity={0.32}
      style={{ filter: `blur(${STROKE_BLUR_PX}px)` }}
    >
      {discs.map((disc, i) => (
        <path key={i} d={disc} />
      ))}
    </g>
  );
}
