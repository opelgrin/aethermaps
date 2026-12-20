import { memo, useImperativeHandle, useState } from "react";
import { Compass } from "lucide-react";

import { LAYER_SPECS } from "../bridge";
import type { LayerId, RuntimeMode, WorldMeta } from "../bridge";
import type { HoverSample } from "./WebGLMapCanvas";

export interface TelemetryFooterHandle {
  setHoverSample: (sample: HoverSample | null) => void;
}

interface TelemetryFooterProps {
  ref?: React.Ref<TelemetryFooterHandle>;
  renderedLayer: LayerId;
  showBrushBar: boolean;
  meta: WorldMeta | null;
  runtimeMode: RuntimeMode;
}

function formatSampleValue(layer: LayerId, value: number): string {
  const spec = LAYER_SPECS[layer];
  if (spec.dtype === "u8") {
    return `#${value}`;
  }
  return `${value.toFixed(1)} ${spec.unit}`;
}

/**
 * Decoupled 120 Hz coordinate telemetry bar: updates via imperative ref so pointer hover never
 * re-renders `App`, `Climograph`, `ToolRail`, or side panels.
 */
export const TelemetryFooter = memo(function TelemetryFooter({
  ref,
  renderedLayer,
  showBrushBar,
  meta,
  runtimeMode,
}: TelemetryFooterProps) {
  const [hoverSample, setHoverSample] = useState<HoverSample | null>(null);

  useImperativeHandle(ref, () => ({ setHoverSample }), []);

  const renderedSpec = LAYER_SPECS[renderedLayer];

  return (
    <footer className="flex h-7 shrink-0 items-center justify-between border-t border-slate-800 bg-slate-900/95 px-3.5 text-[11px] text-slate-400">
      <div className="flex items-center gap-2.5 font-mono">
        <Compass className="h-3.5 w-3.5 text-slate-500" />
        {hoverSample ? (
          <span>
            {hoverSample.lat.toFixed(1)}°, {hoverSample.lon.toFixed(1)}°
            {hoverSample.elevationM !== null && ` · elev ${Math.round(hoverSample.elevationM)} m`}
            {` · ${renderedSpec.label.toLowerCase()} ${formatSampleValue(renderedLayer, hoverSample.value)}`}
          </span>
        ) : (
          <span>Hover map to inspect coordinates</span>
        )}
      </div>
      <div className="hidden items-center gap-3 text-[11px] text-slate-500 md:flex">
        {showBrushBar ? (
          <span>Space+drag pan · [ ] radius · V inspect · Tab zen</span>
        ) : (
          <span>Drag pan/orbit · Click inspect · 1–6 brushes · Tab zen · ? hotkeys</span>
        )}
        {meta && (
          <span className="border-l border-slate-800 pl-3 font-mono">
            {meta.engine_id} v{meta.engine_version}
            {runtimeMode === "http-dev" ? " · dev" : ""}
          </span>
        )}
      </div>
    </footer>
  );
});
