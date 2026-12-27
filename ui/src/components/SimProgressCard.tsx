import { memo, useEffect, useState } from "react";

import type { SimProgress, SimStage } from "../bridge";
import { ProgressCard } from "./ui/ProgressCard";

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
    <ProgressCard
      testId="sim-progress"
      label={label}
      barLabel="Simulation progress"
      percent={percent}
      detail={progress ? `Step ${STAGE_STEP[progress.stage]} of ${STAGE_COUNT}` : ""}
    />
  );
});
