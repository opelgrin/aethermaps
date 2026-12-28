import { memo, useMemo } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { Calendar, ChevronLeft, ChevronRight, MapPin, SlidersHorizontal, X } from "lucide-react";

import { PLANET_PARAM_BOUNDS } from "../bridge";
import type { CellClimateReport, PlanetParams, RiverNetwork, SimSummary } from "../bridge";
import { koppenByCode } from "../lib/climateClasses";
import { MONTH_LABELS } from "../lib/colorscales";
import { shortcutLabel } from "../lib/shortcuts";
import { useUnitSystem } from "../hooks/useUnitSystem";
import {
  formatDischarge,
  formatElevation,
  formatPrecip,
  formatTemp,
  formatTempDelta,
} from "../lib/units";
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
  const unitSystem = useUnitSystem();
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

  const koppen = inspection?.koppen_code ? koppenByCode(inspection.koppen_code) : null;

  return (
    <aside
      data-testid="right-panel"
      style={{ width: `${widthPx}px` }}
      className="pointer-events-auto absolute top-3 right-3 bottom-3 flex flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 shadow-atlas backdrop-blur-md"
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
        className="flex h-full flex-col"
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
          {inspection ? (
            <div data-testid="cell-inspector" className="flex flex-col gap-2.5 text-xs">
              {/* Coordinates & Elevation */}
              <div className="grid grid-cols-2 gap-2 rounded-sm border border-line bg-sunken/75 p-2.5">
                <div>
                  <div className="text-[9px] font-semibold tracking-[0.12em] text-ink-subtle uppercase">
                    Coordinates
                  </div>
                  <div className="mt-0.5 font-mono text-ink">
                    {inspection.lat_deg.toFixed(1)}°, {inspection.lon_deg.toFixed(1)}°
                  </div>
                </div>
                <div>
                  <div className="text-[9px] font-semibold tracking-[0.12em] text-ink-subtle uppercase">
                    {inspection.is_land ? "Elevation" : "Bathymetry"}
                  </div>
                  <div className="mt-0.5 font-mono text-ink">
                    {formatElevation(inspection.elevation_m, unitSystem)}
                  </div>
                </div>
              </div>

              {inspection.has_simulation ? (
                <>
                  {/* Classification & Water Badges */}
                  <dl className="grid grid-cols-[auto_1fr] items-center gap-x-2.5 gap-y-1.5">
                    {koppen && (
                      <>
                        <dt className="text-[10px] text-ink-subtle">Climate</dt>
                        <dd data-testid="inspector-climate" title="Köppen-Geiger class">
                          <span className="inline-block rounded-xs border border-brass-line bg-brass-soft px-2 py-0.5 text-[10px] font-medium text-brass">
                            <span className="font-mono">{koppen.code}</span> · {koppen.name}
                          </span>
                        </dd>
                      </>
                    )}
                    {inspection.biome_code && (
                      <>
                        <dt className="text-[10px] text-ink-subtle">Biome</dt>
                        <dd data-testid="inspector-biome">
                          <span className="inline-block rounded-xs border border-verdigris-line bg-verdigris-soft px-2 py-0.5 text-[10px] font-medium text-verdigris">
                            {formatCodeLabel(inspection.biome_code)}
                          </span>
                        </dd>
                      </>
                    )}
                    {inspection.lake_kind && inspection.lake_kind !== "none" && (
                      <>
                        <dt className="text-[10px] text-ink-subtle">Water</dt>
                        <dd>
                          <span className="inline-block rounded-xs border border-line-strong bg-panel-raised px-2 py-0.5 text-[10px] font-medium text-ink capitalize">
                            {inspection.lake_kind} Lake
                          </span>
                        </dd>
                      </>
                    )}
                  </dl>

                  {/* Persistent Annual / Month Period Switcher */}
                  <div
                    data-testid="inspector-period-bar"
                    className="flex items-center justify-between gap-2 rounded-sm border border-line bg-sunken/75 px-2 py-1.5"
                  >
                    <div className="flex items-center gap-0.5 rounded-xs border border-line bg-panel p-0.5 text-[10px]">
                      <button
                        type="button"
                        data-testid="inspector-period-annual"
                        onClick={() => onSelectMonth(null)}
                        className={`rounded-xs px-2 py-0.5 font-medium transition ${
                          selectedMonth === null
                            ? "bg-brass-soft text-brass"
                            : "text-ink-muted hover:text-ink"
                        }`}
                      >
                        Annual
                      </button>
                      <button
                        type="button"
                        data-testid="inspector-period-month"
                        onClick={() => onSelectMonth(selectedMonth ?? lastSelectedMonth)}
                        className={`rounded-xs px-2 py-0.5 font-medium transition ${
                          selectedMonth !== null
                            ? "bg-brass-soft text-brass"
                            : "text-ink-muted hover:text-ink"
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
                          className="rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
                        >
                          <ChevronLeft className="h-3.5 w-3.5" />
                        </button>
                        <span
                          data-testid="inspector-month-label"
                          className="w-7 text-center font-mono text-[11px] font-semibold text-brass"
                        >
                          {MONTH_LABELS[selectedMonth]}
                        </span>
                        <button
                          type="button"
                          title="Next month (.)"
                          data-testid="inspector-month-next"
                          onClick={() => onSelectMonth((selectedMonth + 1) % 12)}
                          className="rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
                        >
                          <ChevronRight className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ) : (
                      <span className="text-[10px] text-ink-subtle">12-month mean</span>
                    )}
                  </div>

                  {/* Selected Month Highlight Card */}
                  {selectedMonth !== null &&
                    seasonalMetrics?.monthTemp !== null &&
                    seasonalMetrics?.monthPrecip !== null &&
                    seasonalMetrics && (
                      <div
                        data-testid="inspector-selected-month"
                        className="rounded-sm border border-brass-line bg-brass-soft/65 p-2.5"
                      >
                        <div className="mb-1.5 flex items-center gap-1.5 text-[9px] font-semibold tracking-[0.14em] text-brass uppercase">
                          <Calendar className="h-3 w-3" />
                          <span>{MONTH_LABELS[selectedMonth]} Detail</span>
                        </div>
                        <div className="grid grid-cols-2 gap-2">
                          <div>
                            <div className="text-[10px] text-ink-muted">
                              {inspection.is_land ? "Surface Temp" : "SST"}
                            </div>
                            <div className="font-mono text-ink">
                              {formatTemp(seasonalMetrics.monthTemp, unitSystem)}
                              {seasonalMetrics.monthTempDelta !== null && (
                                <span
                                  title={`Difference from annual mean (${formatTemp(inspection.mean_temp_c ?? 0, unitSystem)})`}
                                  className="ml-1 cursor-help text-[10px] text-ink-muted underline decoration-line-strong decoration-dotted underline-offset-2"
                                >
                                  (
                                  {formatTempDelta(seasonalMetrics.monthTempDelta, unitSystem, {
                                    signed: true,
                                    unit: false,
                                  })}
                                  °)
                                </span>
                              )}
                            </div>
                          </div>
                          <div>
                            <div className="text-[10px] text-ink-muted">Precipitation</div>
                            <div className="font-mono text-ink">
                              {formatPrecip(seasonalMetrics.monthPrecip, unitSystem)}
                              {seasonalMetrics.monthPrecipSharePct !== null && (
                                <span
                                  title={`Share of annual precipitation (${formatPrecip(inspection.annual_precip_mm ?? 0, unitSystem, { suffix: "/yr" })})`}
                                  className="ml-1 cursor-help text-[10px] text-ink-muted underline decoration-line-strong decoration-dotted underline-offset-2"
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
                  <div className="grid grid-cols-2 gap-2 rounded-sm border border-line bg-sunken/75 p-2.5">
                    <div>
                      <div className="text-[10px] text-ink-subtle">Mean Temp</div>
                      <div className="font-mono text-ink">
                        {inspection.mean_temp_c !== null
                          ? formatTemp(inspection.mean_temp_c, unitSystem)
                          : "—"}
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-ink-subtle">Seasonal Swing</div>
                      <div
                        title="Warmest month minus coldest month temperature"
                        className="cursor-help font-mono text-ink underline decoration-line-strong decoration-dotted underline-offset-2"
                      >
                        {seasonalMetrics
                          ? `Δ${formatTempDelta(seasonalMetrics.rangeT, unitSystem)}`
                          : "—"}
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-ink-subtle">Annual Precip</div>
                      <div className="font-mono text-ink">
                        {formatPrecip(inspection.annual_precip_mm ?? 0, unitSystem, {
                          suffix: "/yr",
                        })}
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-ink-subtle">Annual Runoff</div>
                      <div className="font-mono text-ink">
                        {inspection.is_land
                          ? formatPrecip(inspection.annual_runoff_mm ?? 0, unitSystem, {
                              suffix: "/yr",
                            })
                          : "—"}
                      </div>
                    </div>
                    {inspection.is_land && (
                      <>
                        <div>
                          <div className="text-[10px] text-ink-subtle">River Discharge</div>
                          <div className="font-mono text-ink">
                            {formatDischarge(inspection.discharge_m3ps ?? 0, unitSystem)}
                          </div>
                        </div>
                        <div>
                          <div className="text-[10px] text-ink-subtle">Soil Moisture</div>
                          <div className="font-mono text-ink">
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
                <p className="text-ink-muted">
                  Press{" "}
                  <kbd className="rounded-xs border border-line bg-sunken px-1 py-0.5 font-mono text-[10px] text-ink">
                    {shortcutLabel("world.simulate")}
                  </kbd>{" "}
                  or click <span className="font-medium text-ink">Simulate</span> to compute biomes,
                  rivers, lakes, and the 12-month climograph.
                </p>
              )}
            </div>
          ) : (
            <p className="text-xs leading-relaxed text-ink-muted">
              Click anywhere on the map with the Inspect tool (
              <kbd className="rounded-xs border border-line bg-sunken px-1 font-mono text-[10px] text-ink">
                V
              </kbd>
              ) to pin cell climate, hydrology, and the annual climograph.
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
            <div className="border-b border-line pb-1 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
              Planetary Knobs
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
