import { useCallback } from "react";

import type { WorldBuildProgress } from "../../bridge";
import type { PlateMode } from "../../hooks/usePlateMode";
import { BuildProgressFooter } from "../new-world/BuildProgressFooter";
import { PlateOptionsBar } from "./PlateOptionsBar";

/** Shown until the engine reports the first stage of building terrain. */
const STARTING_BUILD: WorldBuildProgress = {
  stage: "layout",
  stage_label: "Starting",
  step: 1,
  steps: 1,
  fraction: 0,
  message: "",
};

interface PlateModeBarProps {
  mode: PlateMode;
  buildProgress: WorldBuildProgress | null;
  onCancelBuild: () => Promise<boolean>;
}

/** Options of the plate editor, or the progress of the terrain being built from it. */
export function PlateModeBar({ mode, buildProgress, onCancelBuild }: PlateModeBarProps) {
  const { editor, rebuilding, cancel, requestBuild } = mode;
  const { preview, toggleTool } = editor;
  const putDownTool = useCallback(() => toggleTool("select"), [toggleTool]);
  if (rebuilding) {
    return (
      <div className="pointer-events-auto w-120 max-w-full overflow-hidden rounded-md border border-line-strong/80 shadow-atlas">
        <BuildProgressFooter progress={buildProgress ?? STARTING_BUILD} onCancel={onCancelBuild} />
      </div>
    );
  }
  return (
    <PlateOptionsBar
      selected={editor.selected}
      tool={editor.tool}
      geology={editor.geology}
      widthKm={editor.widthKm}
      hasBoundary={editor.boundary !== null}
      isBlank={editor.isBlank}
      oceanFraction={preview?.ocean_fraction ?? null}
      originalOceanFraction={preview?.original_ocean_fraction ?? null}
      keepOceanShare={editor.keepOceanShare}
      changeCount={editor.changeCount}
      onKeepOceanShare={editor.setKeepOceanShare}
      onGeology={editor.setGeology}
      onWidth={editor.setWidthKm}
      onPutDownTool={putDownTool}
      onCancel={cancel}
      onBuild={requestBuild}
    />
  );
}
