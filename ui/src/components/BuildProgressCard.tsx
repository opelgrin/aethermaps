import type { WorldBuildProgress } from "../bridge";
import { ProgressCard } from "./ui/ProgressCard";

interface BuildProgressCardProps {
  progress: WorldBuildProgress;
  onCancel: () => void;
}

/** Floating map card for a world being created without the New Project dialog. */
export function BuildProgressCard({ progress, onCancel }: BuildProgressCardProps) {
  return (
    <ProgressCard
      testId="world-build-card"
      label={progress.stage_label}
      barLabel="World creation progress"
      percent={Math.round(progress.fraction * 100)}
      detail={`Step ${progress.step} of ${progress.steps}`}
      onCancel={onCancel}
    />
  );
}
