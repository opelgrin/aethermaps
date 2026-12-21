import { memo, useImperativeHandle, useState } from "react";
import { Compass } from "lucide-react";

import { LAYER_SPECS } from "../bridge";
import type { LayerId, RuntimeMode, WorldMeta } from "../bridge";
import { biomeNameById, koppenById } from "../lib/climateClasses";
import { useUnitSystem } from "../hooks/useUnitSystem";
import {
  formatDischarge,
  formatElevation,
  formatPrecip,
  formatTemp,
  formatWindSpeed,
  type UnitSystem,
} from "../lib/units";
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

function formatSampleValue(layer: LayerId, value: number, unitSystem: UnitSystem): string {
  const spec = LAYER_SPECS[layer];
  if (layer === "koppen") {
    const info = koppenById(value);
    return info ? `${info.code} · ${info.name}` : "Ocean";
  }
  if (layer === "biome") {
    return biomeNameById(value) ?? `#${value}`;
  }
  if (spec.dtype === "u8") {
    return `#${value}`;
  }
  switch (layer) {
    case "elevation":
      return formatElevation(value, unitSystem, { decimals: 1 });
    case "temperature":
    case "sst":
      return formatTemp(value, unitSystem, { decimals: 1 });
    case "precipitation":
      return formatPrecip(value, unitSystem);
    case "runoff":
      return formatPrecip(value, unitSystem, { suffix: "/yr" });
    case "discharge":
      return formatDischarge(value, unitSystem, { decimals: 1 });
    case "wind_u":
    case "wind_v":
    case "ocean_current_u":
    case "ocean_current_v":
      return formatWindSpeed(value, unitSystem, { decimals: 1 });
    default:
      return `${value.toFixed(1)} ${spec.unit}`;
  }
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
  const unitSystem = useUnitSystem();

  useImperativeHandle(ref, () => ({ setHoverSample }), []);

  const renderedSpec = LAYER_SPECS[renderedLayer];

  return (
    <footer className="flex h-7 shrink-0 items-center justify-between border-t border-line bg-panel px-3.5 text-[11px] text-ink-muted">
      {/* The readout keeps its width; the hotkey hints truncate first when space runs out. */}
      <div className="flex shrink-0 items-center gap-2 font-mono whitespace-nowrap">
        <Compass className="h-3.5 w-3.5 text-brass" />
        {hoverSample ? (
          <span className="text-ink">
            {hoverSample.lat.toFixed(1)}°, {hoverSample.lon.toFixed(1)}°
            {hoverSample.elevationM !== null && (
              <span className="text-ink-muted">
                {" "}
                · elev {formatElevation(hoverSample.elevationM, unitSystem)}
              </span>
            )}
            <span className="text-ink-muted">
              {` · ${renderedSpec.label.toLowerCase()} ${formatSampleValue(renderedLayer, hoverSample.value, unitSystem)}`}
            </span>
          </span>
        ) : (
          <span className="text-ink-subtle">Hover map to inspect coordinates</span>
        )}
      </div>
      <div className="hidden min-w-0 items-center gap-3 pl-3 text-[11px] text-ink-subtle md:flex">
        {showBrushBar ? (
          <span className="truncate">Space+drag pan · [ ] radius · V inspect · Tab zen</span>
        ) : (
          <span className="truncate">
            Drag pan/orbit · Click inspect · 1–6 brushes · Tab zen · ? hotkeys
          </span>
        )}
        {meta && (
          <span className="shrink-0 border-l border-line pl-3 font-mono text-[10px]">
            {meta.engine_id} v{meta.engine_version}
            {runtimeMode === "http-dev" ? " · dev" : ""}
          </span>
        )}
      </div>
    </footer>
  );
});
