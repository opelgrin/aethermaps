import { memo, useImperativeHandle, useMemo, useState } from "react";
import { Compass } from "lucide-react";

import { LAYER_SPECS } from "../bridge";
import type { LayerId, PoliticalMap, RuntimeMode, WorldMeta } from "../bridge";
import type { LatLon } from "../lib/globe";
import { biomeNameById, koppenById } from "../lib/climateClasses";
import { plateName } from "../lib/plates";
import { createPlaceNamer } from "../lib/politicalMap";
import type { RealmTool } from "../lib/hotkeys";
import { shortToolHint } from "../lib/realmTools";
import { useUnitSystem } from "../hooks/useUnitSystem";
import {
  formatDischarge,
  formatElevation,
  formatLatLon,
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
  /** Whether the map shows plates being edited instead of `renderedLayer`. */
  editingPlates: boolean;
  /** Whether the map shows the read-only Plates base layer. */
  viewingPlates?: boolean;
  /** Whether the user is picking the place of a regional map, or looking at one. */
  region: "pick" | "view" | null;
  /** Whether the user is making realms or looking at their parts. */
  showsRealms: boolean;
  /** Active realm tool while editing realms; `null` while browsing or outside Realms. */
  realmTool: RealmTool | null;
  meta: WorldMeta | null;
  politicalMap: PoliticalMap | null;
  /** Finds provinces on a regional map, where borders bend with the terrain. */
  provinceOf?: ((point: LatLon) => number | null) | null;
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
  switch (spec.unit) {
    case "m":
      return formatElevation(value, unitSystem, { decimals: 1 });
    case "°C":
      return formatTemp(value, unitSystem, { decimals: 1 });
    case "mm":
      return formatPrecip(value, unitSystem);
    case "mm/yr":
      return formatPrecip(value, unitSystem, { suffix: "/yr" });
    case "m³/s":
      return formatDischarge(value, unitSystem, { decimals: 1 });
    case "m/s":
      return formatWindSpeed(value, unitSystem);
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
  editingPlates,
  viewingPlates = false,
  region,
  showsRealms,
  realmTool,
  meta,
  politicalMap,
  provinceOf = null,
  runtimeMode,
}: TelemetryFooterProps) {
  const [hoverSample, setHoverSample] = useState<HoverSample | null>(null);
  const unitSystem = useUnitSystem();

  useImperativeHandle(ref, () => ({ setHoverSample }), []);

  const renderedSpec = LAYER_SPECS[renderedLayer];
  const namePlace = useMemo(
    () =>
      politicalMap && renderedLayer === "realms"
        ? createPlaceNamer(politicalMap, provinceOf ?? undefined)
        : null,
    [politicalMap, provinceOf, renderedLayer],
  );
  const describeLayer = (sample: HoverSample): string => {
    if (editingPlates || viewingPlates) return plateName(sample.value - 1).toLowerCase();
    if (renderedLayer === "realms") {
      // The sea is no one's, even where a coastline cuts through a province.
      const isLand = sample.elevationM === null || sample.elevationM >= 0;
      return (isLand && namePlace?.(sample)) || "no realm";
    }
    return `${renderedSpec.label.toLowerCase()} ${formatSampleValue(renderedLayer, sample.value, unitSystem)}`;
  };

  return (
    <footer className="flex h-7 shrink-0 items-center justify-between border-t border-line bg-panel px-3.5 text-[11px] text-ink-muted">
      {/* The readout keeps its width; the hotkey hints truncate first when space runs out. */}
      <div className="flex shrink-0 items-center gap-2 font-mono whitespace-nowrap">
        <Compass className="h-3.5 w-3.5 text-brass" />
        {hoverSample ? (
          <span className="text-ink">
            {formatLatLon(hoverSample.lat, hoverSample.lon, region === "view")}
            {hoverSample.elevationM !== null && (
              <span className="text-ink-muted">
                {" "}
                · elev {formatElevation(hoverSample.elevationM, unitSystem)}
              </span>
            )}
            <span className="text-ink-muted">
              {` · ${describeLayer(hoverSample)}`}
            </span>
          </span>
        ) : (
          <span className="text-ink-subtle">Hover map to inspect coordinates</span>
        )}
      </div>
      <div className="hidden min-w-0 items-center gap-3 pl-3 text-[11px] text-ink-subtle md:flex">
        {editingPlates ? (
          <span className="truncate">
            Drag pan/orbit · Click plate or boundary · A add plate · C paint continent · S split · J join · G map/globe · Esc back
          </span>
        ) : region === "pick" ? (
          <span className="truncate">
            Drag a frame · Click place one · Space+drag or right-drag pan/orbit · G map/globe · Esc back
          </span>
        ) : region === "view" ? (
          <span className="truncate">
            {renderedLayer === "realms" || renderedLayer === "population"
              ? "Drag pan · Click realm, province, or settlement · K edit settlements · L layers · 0 whole map"
              : "Drag pan · Click inspect · K edit settlements · L layers · I inspector · 0 whole map"}
          </span>
        ) : showsRealms ? (
          <span className="truncate">
            {realmTool
              ? shortToolHint(realmTool)
              : "Generate realms, then edit them here · L layers · Esc back"}
          </span>
        ) : showBrushBar ? (
          <span className="truncate">Space+drag or right-drag pan/orbit · [ ] width · V inspect · Tab zen</span>
        ) : renderedLayer === "realms" || renderedLayer === "population" ? (
          <span className="truncate">
            Drag pan/orbit · Click realm, province, or city · K edit realms · L layers · ? hotkeys
          </span>
        ) : (
          <span className="truncate">
            Drag pan/orbit · Click inspect · 1–7 brushes · E erosion · Tab zen · ? hotkeys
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
