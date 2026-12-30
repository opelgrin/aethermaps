import { memo } from "react";

import { useUnitSystem } from "../../hooks/useUnitSystem";
import { scaleBarLength } from "../../lib/units";
import { kmPerPx, northDeg, type RegionMapView } from "../../webgl/regionCamera";

/** Longest scale bar. */
const BAR_MAX_PX = 130;

/** Scale bar and north arrow of a regional map. */
export const RegionScale = memo(function RegionScale({ view }: { view: RegionMapView }) {
  const units = useUnitSystem();
  const metresPerPx = 1000 * kmPerPx(view);
  const { lengthM, label } = scaleBarLength(BAR_MAX_PX * metresPerPx, units);
  const turnDeg = northDeg(view);
  return (
    <div className="pointer-events-none flex items-center gap-2.5 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-ink shadow-atlas backdrop-blur-md">
      <svg
        role="img"
        aria-label={`North is ${Math.round(turnDeg)}° clockwise from the top`}
        data-testid="region-north"
        viewBox="0 0 20 28"
        className="h-7 w-5"
        style={{ transform: `rotate(${turnDeg.toFixed(1)}deg)` }}
      >
        <path d="M10 9 L15 26 L10 22 Z" className="fill-ink" />
        <path d="M10 9 L5 26 L10 22 Z" className="fill-none stroke-ink" strokeLinejoin="round" />
        <text x="10" y="7" textAnchor="middle" className="fill-ink text-[8px] font-semibold">
          N
        </text>
      </svg>
      <div className="flex flex-col items-start gap-0.5">
        <span data-testid="region-scale-label" className="font-mono text-[10px]">
          {label}
        </span>
        <span
          aria-hidden="true"
          style={{ width: lengthM / metresPerPx }}
          className="block h-1.5 border-x border-b border-ink"
        />
      </div>
    </div>
  );
});
