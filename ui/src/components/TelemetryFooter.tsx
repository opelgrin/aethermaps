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
    <footer className="flex h-7 shrink-0 items-center justify-between border-t border-line bg-panel px-3.5 text-[11px] text-ink-muted">
      <div className="flex items-center gap-2 font-mono">
        <Compass className="h-3.5 w-3.5 text-brass" />
        {hoverSample ? (
          <span className="text-ink">
            {hoverSample.lat.toFixed(1)}°, {hoverSample.lon.toFixed(1)}°
            {hoverSample.elevationM !== null && (
              <span className="text-ink-muted"> · elev {Math.round(hoverSample.elevationM)} m</span>
            )}
            <span className="text-ink-muted">
              {` · ${renderedSpec.label.toLowerCase()} ${formatSampleValue(renderedLayer, hoverSample.value)}`}
            </span>
          </span>
        ) : (
          <span className="text-ink-subtle">Hover map to inspect coordinates</span>
        )}
      </div>
      <div className="hidden items-center gap-3 text-[11px] text-ink-subtle md:flex">
        {showBrushBar ? (
          <span>Space+drag pan · [ ] radius · V inspect · Tab zen</span>
        ) : (
          <span>Drag pan/orbit · Click inspect · 1–6 brushes · Tab zen · ? hotkeys</span>
        )}
        {meta && (
          <span className="border-l border-line pl-3 font-mono text-[10px]">
            {meta.engine_id} v{meta.engine_version}
            {runtimeMode === "http-dev" ? " · dev" : ""}
          </span>
        )}
      </div>
    </footer>
  );
});
