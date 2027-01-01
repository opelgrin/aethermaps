import { memo } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { MapPin, SlidersHorizontal, X } from "lucide-react";

import { PLANET_PARAM_BOUNDS } from "../bridge";
import type { CellClimateReport, PlanetParams, RegionFocus, RiverNetwork, SimSummary } from "../bridge";
import { useUnitSystem } from "../hooks/useUnitSystem";
import {
  CLIMATE_PRESETS,
  formatClimatePresetDesc,
  matchingClimatePreset,
} from "../lib/climatePresets";
import type { PoliticalGuide, RealmsPick, RealmsSelection } from "../lib/realmSelection";
import { formatElevation, formatTempDelta } from "../lib/units";
import { CellReport } from "./CellReport";
import { PoliticalInspector } from "./realms/PoliticalInspector";
import { SimSummaryCard } from "./ui/SimSummaryCard";
import { StudioSlider } from "./ui/StudioSlider";

interface CellInspectorPanelProps {
  widthPx: number;
  resizing: boolean;
  tab: "inspector" | "planet";
  inspection: CellClimateReport | null;
  political?: {
    guide: PoliticalGuide;
    selection: RealmsSelection;
    climate: CellClimateReport | null;
    onSelect: (pick: RealmsPick | null) => void;
    onLocate?: (pick: RealmsPick) => void;
    onEditRealms: () => void;
    onCreateRegion?: (focus: RegionFocus, label: string) => void;
  } | null;
  selectedMonth: number | null;
  lastSelectedMonth: number;
  params: PlanetParams;
  simSummary: SimSummary | null;
  rivers: RiverNetwork | null;
  onTabChange: (tab: "inspector" | "planet") => void;
  onClose: () => void;
  onSelectMonth: (month: number | null) => void;
  onUpdateParam: <K extends keyof PlanetParams>(key: K, value: PlanetParams[K]) => void;
  onUpdateParams: (next: PlanetParams) => void;
  onStartResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onMoveResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onEndResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onResetWidth: () => void;
}

export const CellInspectorPanel = memo(function CellInspectorPanel({
  widthPx,
  resizing,
  tab,
  inspection,
  political = null,
  selectedMonth,
  lastSelectedMonth,
  params,
  simSummary,
  rivers,
  onTabChange,
  onClose,
  onSelectMonth,
  onUpdateParam,
  onUpdateParams,
  onStartResize,
  onMoveResize,
  onEndResize,
  onResetWidth,
}: CellInspectorPanelProps) {
  const unitSystem = useUnitSystem();
  const activePreset = matchingClimatePreset(params);

  return (
    <aside
      data-testid="right-panel"
      style={{ width: `${widthPx}px` }}
      className="pointer-events-auto absolute top-3 right-3 flex max-h-[calc(100%-24px)] flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 shadow-atlas backdrop-blur-md"
    >
      {/* Inner-edge drag handle to resize Right Inspector (double-click to reset) */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize right inspector"
        title="Drag to resize · Double-click to reset"
        data-testid="resize-right-panel"
        onPointerDown={onStartResize}
        onPointerMove={onMoveResize}
        onPointerUp={onEndResize}
        onPointerCancel={onEndResize}
        onDoubleClick={onResetWidth}
        className="group absolute top-0 bottom-0 left-0 z-10 w-2 cursor-col-resize touch-none"
      >
        <div
          className={`mr-auto h-full w-0.5 transition-colors ${
            resizing ? "bg-brass" : "bg-transparent group-hover:bg-brass/60"
          }`}
        />
      </div>

      <Tabs.Root
        value={tab}
        onValueChange={(v) => onTabChange(v === "planet" ? "planet" : "inspector")}
        className="flex min-h-0 flex-1 flex-col"
      >
        <div className="flex items-center justify-between border-b border-line px-2.5 py-2">
          <Tabs.List className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5 text-[11px]">
            <Tabs.Trigger
              value="inspector"
              data-testid="tab-inspector"
              className="inline-flex items-center gap-1 rounded-xs px-2 py-1 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
            >
              <MapPin className="h-3 w-3" />
              <span>Inspector</span>
            </Tabs.Trigger>
            <Tabs.Trigger
              value="planet"
              data-testid="tab-planet"
              className="inline-flex items-center gap-1 rounded-xs px-2 py-1 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
            >
              <SlidersHorizontal className="h-3 w-3" />
              <span>Planet</span>
            </Tabs.Trigger>
          </Tabs.List>
          <button
            type="button"
            title="Collapse panel (I)"
            onClick={onClose}
            className="rounded-xs p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>

        <Tabs.Content
          value="inspector"
          style={{ scrollbarGutter: "stable" }}
          className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3"
        >
          {political ? (
            <PoliticalInspector
              guide={political.guide}
              selection={political.selection}
              climate={political.climate}
              selectedMonth={selectedMonth}
              onSelectMonth={onSelectMonth}
              onSelect={political.onSelect}
              onLocate={political.onLocate}
              onEditRealms={political.onEditRealms}
              onCreateRegion={political.onCreateRegion}
            />
          ) : inspection ? (
            <CellReport
              inspection={inspection}
              selectedMonth={selectedMonth}
              lastSelectedMonth={lastSelectedMonth}
              onSelectMonth={onSelectMonth}
            />
          ) : (
            <p className="text-xs leading-relaxed text-ink-muted">
              Click anywhere on the map with the Inspect tool (
              <kbd className="rounded-xs border border-line bg-sunken px-1 font-mono text-[10px] text-ink">
                V
              </kbd>
              ) to pin cell climate, hydrology, and the annual climograph.
            </p>
          )}

          {!political && simSummary && (
            <SimSummaryCard
              summary={simSummary}
              rivers={rivers}
              title="World Summary"
              testId="sim-summary-inspector"
              compact
            />
          )}
        </Tabs.Content>

        <Tabs.Content
          value="planet"
          style={{ scrollbarGutter: "stable" }}
          className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3"
        >
          <section className="flex flex-col gap-3.5">
            <div className="border-b border-line pb-1 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
              Planetary Knobs
            </div>
            <div className="flex flex-col gap-1.5">
              <div className="text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
                Preset
              </div>
              <div className="grid grid-cols-2 gap-1">
                {CLIMATE_PRESETS.map((preset) => {
                  const selected = activePreset === preset.id;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      data-testid={`planet-preset-${preset.id}`}
                      aria-pressed={selected}
                      title={formatClimatePresetDesc(preset, unitSystem)}
                      onClick={() => {
                        if (!selected) onUpdateParams(preset.params);
                      }}
                      className={`rounded-sm border px-2 py-1 text-left text-[11px] font-medium transition ${
                        selected
                          ? "border-brass-line bg-brass-soft text-brass"
                          : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
                      }`}
                    >
                      {preset.label}
                    </button>
                  );
                })}
              </div>
            </div>
            <StudioSlider
              label="Temp Offset"
              value={params.global_temp_offset_c}
              min={PLANET_PARAM_BOUNDS.global_temp_offset_c.min}
              max={PLANET_PARAM_BOUNDS.global_temp_offset_c.max}
              step={PLANET_PARAM_BOUNDS.global_temp_offset_c.step}
              valueText={formatTempDelta(params.global_temp_offset_c, unitSystem, {
                decimals: 1,
                space: false,
              })}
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
              step={PLANET_PARAM_BOUNDS.sea_level_offset_m.step}
              valueText={formatElevation(params.sea_level_offset_m, unitSystem)}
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
    </aside>
  );
});
