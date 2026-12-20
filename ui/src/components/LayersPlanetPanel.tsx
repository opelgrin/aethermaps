import { memo } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { Eye, Layers, SlidersHorizontal, X } from "lucide-react";

import { DISPLAY_LAYERS, PLANET_PARAM_BOUNDS } from "../bridge";
import type { LayerId, PlanetParams, RiverNetwork, SimSummary } from "../bridge";
import type { OverlayOptions } from "../webgl/types";
import { SimSummaryCard } from "./ui/SimSummaryCard";
import { StudioSlider } from "./ui/StudioSlider";

const OVERLAY_TOGGLES: readonly {
  key: keyof OverlayOptions;
  label: string;
  requiresSimulation: boolean;
}[] = [
  { key: "hillshade", label: "Hillshade", requiresSimulation: false },
  { key: "coastlines", label: "Coastlines", requiresSimulation: false },
  { key: "isolines", label: "Isolines", requiresSimulation: false },
  { key: "graticule", label: "Graticule", requiresSimulation: false },
  { key: "lakes", label: "Lakes", requiresSimulation: true },
  { key: "rivers", label: "Rivers", requiresSimulation: true },
  { key: "winds", label: "Wind Flow", requiresSimulation: true },
  { key: "oceanCurrents", label: "Ocean Gyres", requiresSimulation: true },
];

interface LayersPlanetPanelProps {
  widthPx: number;
  resizing: boolean;
  tab: "layers" | "planet";
  hasSimulation: boolean;
  activeLayer: LayerId;
  overlays: OverlayOptions;
  params: PlanetParams;
  simSummary: SimSummary | null;
  rivers: RiverNetwork | null;
  onTabChange: (tab: "layers" | "planet") => void;
  onClose: () => void;
  onSelectLayer: (layer: LayerId) => void;
  onToggleOverlay: (key: keyof OverlayOptions) => void;
  onUpdateParam: <K extends keyof PlanetParams>(key: K, value: PlanetParams[K]) => void;
  onStartResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onMoveResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onEndResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onResetWidth: () => void;
}

export const LayersPlanetPanel = memo(function LayersPlanetPanel({
  widthPx,
  resizing,
  tab,
  hasSimulation,
  activeLayer,
  overlays,
  params,
  simSummary,
  rivers,
  onTabChange,
  onClose,
  onSelectLayer,
  onToggleOverlay,
  onUpdateParam,
  onStartResize,
  onMoveResize,
  onEndResize,
  onResetWidth,
}: LayersPlanetPanelProps) {
  return (
    <aside
      data-testid="left-panel"
      style={{ width: `${widthPx}px` }}
      className="pointer-events-auto absolute top-3 bottom-3 left-16 flex flex-col overflow-hidden rounded-xl border border-slate-700/70 bg-slate-950/82 shadow-2xl backdrop-blur-md"
    >
      <Tabs.Root
        value={tab}
        onValueChange={(v) => onTabChange(v === "planet" ? "planet" : "layers")}
        className="flex h-full flex-col"
      >
        <div className="flex items-center justify-between border-b border-slate-800/90 px-2.5 py-2">
          <Tabs.List className="flex items-center gap-1 rounded-md bg-slate-900/90 p-0.5 text-[11px]">
            <Tabs.Trigger
              value="layers"
              data-testid="tab-layers"
              className="inline-flex items-center gap-1 rounded px-2 py-1 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
            >
              <Layers className="h-3 w-3" />
              <span>Layers</span>
            </Tabs.Trigger>
            <Tabs.Trigger
              value="planet"
              data-testid="tab-planet"
              className="inline-flex items-center gap-1 rounded px-2 py-1 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
            >
              <SlidersHorizontal className="h-3 w-3" />
              <span>Planet</span>
            </Tabs.Trigger>
          </Tabs.List>
          <button
            type="button"
            title="Collapse panel (L)"
            onClick={onClose}
            className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>

        <Tabs.Content
          value="layers"
          className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3"
        >
          <section>
            <div className="mb-1.5 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
              Data Layer
            </div>
            <div className="flex flex-col gap-1">
              {DISPLAY_LAYERS.map((layer) => {
                const disabled = layer.requiresSimulation && !hasSimulation;
                const active = activeLayer === layer.id;
                return (
                  <button
                    key={layer.id}
                    type="button"
                    data-testid={`layer-btn-${layer.id}`}
                    disabled={disabled}
                    onClick={() => onSelectLayer(layer.id)}
                    className={`flex items-center justify-between rounded-md px-2.5 py-1.5 text-left text-xs font-medium transition ${
                      active
                        ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/50"
                        : "text-slate-300 hover:bg-slate-800/80"
                    } disabled:cursor-not-allowed disabled:opacity-40`}
                  >
                    <span>{layer.label}</span>
                    <span className="text-[10px] text-slate-400 uppercase">{layer.grid}</span>
                  </button>
                );
              })}
            </div>
          </section>

          <section>
            <div className="mb-1.5 flex items-center gap-1 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
              <Eye className="h-3 w-3" />
              <span>Overlays</span>
            </div>
            <div className="grid grid-cols-2 gap-1.5">
              {OVERLAY_TOGGLES.map((item) => {
                const disabled = item.requiresSimulation && !hasSimulation;
                const enabled = overlays[item.key] && !disabled;
                return (
                  <button
                    key={item.key}
                    type="button"
                    data-testid={`overlay-btn-${item.key}`}
                    disabled={disabled}
                    onClick={() => onToggleOverlay(item.key)}
                    className={`rounded-md px-2 py-1 text-left text-[11px] font-medium transition ${
                      enabled
                        ? "bg-emerald-500/20 text-emerald-300 ring-1 ring-emerald-500/40"
                        : "bg-slate-800/60 text-slate-400 hover:bg-slate-800 hover:text-slate-200"
                    } disabled:cursor-not-allowed disabled:opacity-40`}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>
          </section>
        </Tabs.Content>

        <Tabs.Content
          value="planet"
          className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3"
        >
          <section className="flex flex-col gap-3.5">
            <div className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
              Planetary Knobs
            </div>
            <StudioSlider
              label="Temp Offset"
              value={params.global_temp_offset_c}
              min={PLANET_PARAM_BOUNDS.global_temp_offset_c.min}
              max={PLANET_PARAM_BOUNDS.global_temp_offset_c.max}
              step={PLANET_PARAM_BOUNDS.global_temp_offset_c.step}
              unit="°C"
              onChange={(v) => onUpdateParam("global_temp_offset_c", v)}
            />
            <StudioSlider
              label="Axial Tilt"
              value={params.axial_tilt_deg}
              min={PLANET_PARAM_BOUNDS.axial_tilt_deg.min}
              max={PLANET_PARAM_BOUNDS.axial_tilt_deg.max}
              step={PLANET_PARAM_BOUNDS.axial_tilt_deg.step}
              unit="°"
              onChange={(v) => onUpdateParam("axial_tilt_deg", v)}
            />
            <StudioSlider
              label="Sea Level"
              value={params.sea_level_offset_m}
              min={PLANET_PARAM_BOUNDS.sea_level_offset_m.min}
              max={PLANET_PARAM_BOUNDS.sea_level_offset_m.max}
              step={25}
              unit="m"
              onChange={(v) => onUpdateParam("sea_level_offset_m", v)}
            />
            <StudioSlider
              label="Moisture"
              value={params.moisture_factor}
              min={PLANET_PARAM_BOUNDS.moisture_factor.min}
              max={PLANET_PARAM_BOUNDS.moisture_factor.max}
              step={PLANET_PARAM_BOUNDS.moisture_factor.step}
              unit="×"
              onChange={(v) => onUpdateParam("moisture_factor", v)}
            />
          </section>

          {simSummary && (
            <SimSummaryCard
              summary={simSummary}
              rivers={rivers}
              title="Last Simulation"
              testId="sim-summary"
            />
          )}
        </Tabs.Content>
      </Tabs.Root>

      {/* Inner-edge drag handle to resize Left Panel (double-click to reset) */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize left panel"
        title="Drag to resize · Double-click to reset"
        data-testid="resize-left-panel"
        onPointerDown={onStartResize}
        onPointerMove={onMoveResize}
        onPointerUp={onEndResize}
        onPointerCancel={onEndResize}
        onDoubleClick={onResetWidth}
        className="group absolute top-0 right-0 bottom-0 z-10 w-2 cursor-col-resize touch-none"
      >
        <div
          className={`ml-auto h-full w-0.5 transition-colors ${
            resizing ? "bg-sky-400" : "bg-transparent group-hover:bg-sky-400/60"
          }`}
        />
      </div>
    </aside>
  );
});
