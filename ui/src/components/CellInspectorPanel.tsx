import { memo, useMemo } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { Calendar, ChevronLeft, ChevronRight, MapPin, SlidersHorizontal, X } from "lucide-react";

import { PLANET_PARAM_BOUNDS } from "../bridge";
import type { CellClimateReport, PlanetParams, RiverNetwork, SimSummary } from "../bridge";
import { MONTH_LABELS } from "../lib/colorscales";
import { Climograph } from "./Climograph";
import { SimSummaryCard } from "./ui/SimSummaryCard";
import { StudioSlider } from "./ui/StudioSlider";

interface CellInspectorPanelProps {
  widthPx: number;
  resizing: boolean;
  tab: "inspector" | "planet";
  inspection: CellClimateReport | null;
  selectedMonth: number | null;
  lastSelectedMonth: number;
  params: PlanetParams;
  simSummary: SimSummary | null;
  rivers: RiverNetwork | null;
  onTabChange: (tab: "inspector" | "planet") => void;
  onClose: () => void;
  onSelectMonth: (month: number | null) => void;
  onUpdateParam: <K extends keyof PlanetParams>(key: K, value: PlanetParams[K]) => void;
  onStartResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onMoveResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onEndResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  onResetWidth: () => void;
}

function formatCodeLabel(code: string): string {
  return code
    .toLowerCase()
    .split("_")
    .map((part) => (part.length > 0 ? part.charAt(0).toUpperCase() + part.slice(1) : part))
    .join(" ");
}

export const CellInspectorPanel = memo(function CellInspectorPanel({
  widthPx,
  resizing,
  tab,
  inspection,
  selectedMonth,
  lastSelectedMonth,
  params,
  simSummary,
  rivers,
  onTabChange,
  onClose,
  onSelectMonth,
  onUpdateParam,
  onStartResize,
  onMoveResize,
  onEndResize,
  onResetWidth,
}: CellInspectorPanelProps) {
  const seasonalMetrics = useMemo(() => {
    const temps = inspection?.monthly_temp_c;
    const precips = inspection?.monthly_precip_mm;
    if (!temps || !precips || temps.length !== 12 || precips.length !== 12) {
      return null;
    }
    const minT = Math.min(...temps);
    const maxT = Math.max(...temps);
    const rangeT = maxT - minT;
    const monthTemp = selectedMonth !== null ? (temps[selectedMonth] ?? null) : null;
    const monthPrecip = selectedMonth !== null ? (precips[selectedMonth] ?? null) : null;
    const meanT = inspection.mean_temp_c ?? 0;
    const totalP = inspection.annual_precip_mm ?? precips.reduce((a, b) => a + b, 0);
    return {
      minT,
      maxT,
      rangeT,
      monthTemp,
      monthTempDelta: monthTemp !== null ? monthTemp - meanT : null,
      monthPrecip,
      monthPrecipSharePct:
        monthPrecip !== null && totalP > 1 ? Math.round((monthPrecip / totalP) * 100) : null,
    };
  }, [inspection, selectedMonth]);

  return (
    <aside
      data-testid="right-panel"
      style={{ width: `${widthPx}px` }}
      className="pointer-events-auto absolute top-3 right-3 bottom-3 flex flex-col overflow-hidden rounded-xl border border-slate-700/70 bg-slate-950/82 shadow-2xl backdrop-blur-md"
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
            resizing ? "bg-sky-400" : "bg-transparent group-hover:bg-sky-400/60"
          }`}
        />
      </div>

      <Tabs.Root
        value={tab}
        onValueChange={(v) => onTabChange(v === "planet" ? "planet" : "inspector")}
        className="flex h-full flex-col"
      >
        <div className="flex items-center justify-between border-b border-slate-800/90 px-2.5 py-2">
          <Tabs.List className="flex items-center gap-1 rounded-md bg-slate-900/90 p-0.5 text-[11px]">
            <Tabs.Trigger
              value="inspector"
              data-testid="tab-inspector"
              className="inline-flex items-center gap-1 rounded px-2 py-1 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
            >
              <MapPin className="h-3 w-3" />
              <span>Inspector</span>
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
            title="Collapse panel (I)"
            onClick={onClose}
            className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>

        <Tabs.Content
          value="inspector"
          style={{ scrollbarGutter: "stable" }}
          className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3"
        >
        {inspection ? (
          <div data-testid="cell-inspector" className="flex flex-col gap-2.5 text-xs">
            {/* Coordinates & Elevation */}
            <div className="grid grid-cols-2 gap-2 rounded-lg border border-slate-800 bg-slate-950/70 p-2.5">
              <div>
                <div className="text-[10px] text-slate-400">Coordinates</div>
                <div className="font-mono text-slate-200">
                  {inspection.lat_deg.toFixed(1)}°, {inspection.lon_deg.toFixed(1)}°
                </div>
              </div>
              <div>
                <div className="text-[10px] text-slate-400">
                  {inspection.is_land ? "Elevation" : "Bathymetry"}
                </div>
                <div className="font-mono text-slate-200">
                  {Math.round(inspection.elevation_m)} m
                </div>
              </div>
            </div>

            {inspection.has_simulation ? (
              <>
                {/* Classification & Water Badges */}
                <div className="flex flex-wrap gap-1.5">
                  {inspection.koppen_code && (
                    <span className="rounded bg-sky-500/20 px-2 py-0.5 font-mono text-[11px] text-sky-300">
                      Köppen: {inspection.koppen_code}
                    </span>
                  )}
                  {inspection.biome_code && (
                    <span className="rounded bg-emerald-500/20 px-2 py-0.5 text-[11px] text-emerald-300">
                      {formatCodeLabel(inspection.biome_code)}
                    </span>
                  )}
                  {inspection.lake_kind && inspection.lake_kind !== "none" && (
                    <span className="rounded bg-cyan-500/20 px-2 py-0.5 text-[11px] text-cyan-300 capitalize">
                      {inspection.lake_kind} Lake
                    </span>
                  )}
                </div>

                {/* Persistent Annual / Month Period Switcher */}
                <div
                  data-testid="inspector-period-bar"
                  className="flex items-center justify-between gap-2 rounded-lg border border-slate-800 bg-slate-950/75 px-2 py-1.5"
                >
                  <div className="flex items-center rounded-md bg-slate-900 p-0.5 text-[10px]">
                    <button
                      type="button"
                      data-testid="inspector-period-annual"
                      onClick={() => onSelectMonth(null)}
                      className={`rounded px-2 py-0.5 font-medium transition ${
                        selectedMonth === null
                          ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                          : "text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      Annual
                    </button>
                    <button
                      type="button"
                      data-testid="inspector-period-month"
                      onClick={() => onSelectMonth(selectedMonth ?? lastSelectedMonth)}
                      className={`rounded px-2 py-0.5 font-medium transition ${
                        selectedMonth !== null
                          ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                          : "text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      Month
                    </button>
                  </div>

                  {selectedMonth !== null ? (
                    <div className="flex items-center gap-0.5">
                      <button
                        type="button"
                        title="Previous month (,)"
                        data-testid="inspector-month-prev"
                        onClick={() => onSelectMonth((selectedMonth + 11) % 12)}
                        className="rounded p-0.5 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                      >
                        <ChevronLeft className="h-3.5 w-3.5" />
                      </button>
                      <span
                        data-testid="inspector-month-label"
                        className="w-7 text-center font-mono text-[11px] font-semibold text-sky-300"
                      >
                        {MONTH_LABELS[selectedMonth]}
                      </span>
                      <button
                        type="button"
                        title="Next month (.)"
                        data-testid="inspector-month-next"
                        onClick={() => onSelectMonth((selectedMonth + 1) % 12)}
                        className="rounded p-0.5 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                      >
                        <ChevronRight className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  ) : (
                    <span className="text-[10px] text-slate-500">12-month mean</span>
                  )}
                </div>

                {/* Selected Month Highlight Card */}
                {selectedMonth !== null &&
                  seasonalMetrics?.monthTemp !== null &&
                  seasonalMetrics?.monthPrecip !== null &&
                  seasonalMetrics && (
                    <div
                      data-testid="inspector-selected-month"
                      className="rounded-lg border border-sky-500/35 bg-sky-950/35 p-2.5"
                    >
                      <div className="mb-1.5 flex items-center gap-1 text-[10px] font-semibold tracking-wider text-sky-300 uppercase">
                        <Calendar className="h-3 w-3" />
                        <span>{MONTH_LABELS[selectedMonth]} Detail</span>
                      </div>
                      <div className="grid grid-cols-2 gap-2">
                        <div>
                          <div className="text-[10px] text-slate-400">
                            {inspection.is_land ? "Surface Temp" : "SST"}
                          </div>
                          <div className="font-mono text-slate-100">
                            {seasonalMetrics.monthTemp.toFixed(1)} °C
                            {seasonalMetrics.monthTempDelta !== null && (
                              <span
                                title={`Difference from annual mean (${(inspection.mean_temp_c ?? 0).toFixed(1)} °C)`}
                                className="ml-1 cursor-help text-[10px] text-slate-400 underline decoration-slate-600 decoration-dotted underline-offset-2"
                              >
                                ({seasonalMetrics.monthTempDelta >= 0 ? "+" : ""}
                                {seasonalMetrics.monthTempDelta.toFixed(1)}°)
                              </span>
                            )}
                          </div>
                        </div>
                        <div>
                          <div className="text-[10px] text-slate-400">Precipitation</div>
                          <div className="font-mono text-slate-100">
                            {Math.round(seasonalMetrics.monthPrecip)} mm
                            {seasonalMetrics.monthPrecipSharePct !== null && (
                              <span
                                title={`Share of annual precipitation (${Math.round(inspection.annual_precip_mm ?? 0)} mm/yr)`}
                                className="ml-1 cursor-help text-[10px] text-slate-400 underline decoration-slate-600 decoration-dotted underline-offset-2"
                              >
                                ({seasonalMetrics.monthPrecipSharePct}%)
                              </span>
                            )}
                          </div>
                        </div>
                      </div>
                    </div>
                  )}

                {/* Annual Climate & Hydrology Readout */}
                <div className="grid grid-cols-2 gap-2 rounded-lg border border-slate-800 bg-slate-950/70 p-2.5">
                  <div>
                    <div className="text-[10px] text-slate-400">Mean Temp</div>
                    <div className="font-mono text-slate-200">
                      {inspection.mean_temp_c?.toFixed(1) ?? "—"} °C
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-slate-400">Seasonal Swing</div>
                    <div
                      title="Warmest month minus coldest month temperature"
                      className="cursor-help font-mono text-slate-200 underline decoration-slate-700 decoration-dotted underline-offset-2"
                    >
                      {seasonalMetrics ? `Δ${seasonalMetrics.rangeT.toFixed(1)} °C` : "—"}
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-slate-400">Annual Precip</div>
                    <div className="font-mono text-slate-200">
                      {Math.round(inspection.annual_precip_mm ?? 0)} mm/yr
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-slate-400">Annual Runoff</div>
                    <div className="font-mono text-slate-200">
                      {inspection.is_land
                        ? `${Math.round(inspection.annual_runoff_mm ?? 0)} mm/yr`
                        : "—"}
                    </div>
                  </div>
                  {inspection.is_land && (
                    <>
                      <div>
                        <div className="text-[10px] text-slate-400">River Discharge</div>
                        <div className="font-mono text-slate-200">
                          {Math.round(inspection.discharge_m3ps ?? 0)} m³/s
                        </div>
                      </div>
                      <div>
                        <div className="text-[10px] text-slate-400">Soil Moisture</div>
                        <div className="font-mono text-slate-200">
                          {((inspection.mean_soil_moisture ?? 0) * 100).toFixed(0)}%
                        </div>
                      </div>
                    </>
                  )}
                </div>

                {inspection.monthly_temp_c && inspection.monthly_precip_mm && (
                  <Climograph
                    monthlyTempC={inspection.monthly_temp_c}
                    monthlyPrecipMm={inspection.monthly_precip_mm}
                    selectedMonth={selectedMonth}
                    isLand={inspection.is_land}
                    onSelectMonth={onSelectMonth}
                  />
                )}
              </>
            ) : (
              <p className="text-slate-400">
                Press{" "}
                <kbd className="rounded bg-slate-800 px-1 py-0.5 font-mono text-[10px]">⌘↵</kbd> or
                click <span className="text-slate-200">Simulate</span> to compute biomes, rivers,
                lakes, and the 12-month climograph.
              </p>
            )}
          </div>
        ) : (
          <p className="text-xs text-slate-400">
            Click anywhere on the map with the Inspect tool (
            <kbd className="rounded bg-slate-800 px-1 font-mono text-[10px]">V</kbd>) to pin cell
            climate, hydrology, and the annual climograph.
          </p>
        )}

          {simSummary && (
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
    </aside>
  );
});
