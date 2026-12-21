import { memo, useEffect, useState } from "react";
import { LoaderCircle } from "lucide-react";

import type { SimProgress, SimStage } from "../bridge";

/** Delay before the card appears, so that quick runs don't flash it. */
const SHOW_DELAY_MS = 300;

/** 1-based position of each engine stage, in execution order. */
const STAGE_STEP: Record<SimStage, number> = {
  OceanGyresAndSst: 1,
  SurfacePressureAndWinds: 2,
  SurfaceTemperature: 3,
  MoistureAndPrecipitation: 4,
  HydrologyAndBiomes: 5,
};
const STAGE_COUNT = Object.keys(STAGE_STEP).length;

interface SimProgressCardProps {
  /** `null` until the engine reports its first stage. */
  progress: SimProgress | null;
}

/** Floating map card for a running simulation. Mount it only while the run is in flight. */
export const SimProgressCard = memo(function SimProgressCard({ progress }: SimProgressCardProps) {
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    const timer = window.setTimeout(() => setVisible(true), SHOW_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, []);

  if (!visible) return null;

  const percent = Math.round((progress?.fraction ?? 0) * 100);
  const label = progress?.stage_label ?? "Starting simulation";

  return (
    <div
      data-testid="sim-progress"
      className="w-72 max-w-full rounded-md border border-line-strong/80 bg-panel/92 px-3 py-2 text-xs text-ink shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center gap-2">
        <LoaderCircle
          aria-hidden="true"
          className="h-3.5 w-3.5 shrink-0 animate-spin text-brass"
        />
        <span role="status" className="min-w-0 flex-1 truncate font-medium">
          {label}
        </span>
        <span className="font-mono text-[10px] text-ink-muted tabular-nums">{percent}%</span>
      </div>
      <div
        role="progressbar"
        aria-label="Simulation progress"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
        className="mt-1.5 h-1 overflow-hidden rounded-full bg-sunken"
      >
        <div
          className="h-full rounded-full bg-brass transition-[width] duration-300"
          style={{ width: `${percent}%` }}
        />
      </div>
      {/* Non-breaking space keeps the card height steady before the first stage arrives. */}
      <div className="mt-1 text-[10px] text-ink-subtle">
        {progress ? `Step ${STAGE_STEP[progress.stage]} of ${STAGE_COUNT}` : "\u00a0"}
      </div>
    </div>
  );
});
