import { memo, useMemo } from "react";
import { Calendar, ChevronLeft, ChevronRight } from "lucide-react";

import type { CellClimateReport } from "../bridge";
import { useUnitSystem } from "../hooks/useUnitSystem";
import { koppenByCode } from "../lib/climateClasses";
import { MONTH_LABELS } from "../lib/colorscales";
import { shortcutLabel } from "../lib/shortcuts";
import {
  formatDischarge,
  formatElevation,
  formatPrecip,
  formatTemp,
  formatTempDelta,
} from "../lib/units";
import { Climograph } from "./Climograph";

function formatCodeLabel(code: string): string {
  return code
    .toLowerCase()
    .split("_")
    .map((part) => (part.length > 0 ? part.charAt(0).toUpperCase() + part.slice(1) : part))
    .join(" ");
}

interface CellReportProps {
  inspection: CellClimateReport;
  /** Whether the cell belongs to a regional map, which has smaller cells and fewer values. */
  regional?: boolean;
  selectedMonth: number | null;
  lastSelectedMonth: number;
  onSelectMonth: (month: number | null) => void;
}

/** Ground, climate, and water of one map cell. */
export const CellReport = memo(function CellReport({
  inspection,
  regional = false,
  selectedMonth,
  lastSelectedMonth,
  onSelectMonth,
}: CellReportProps) {
  const unitSystem = useUnitSystem();
  const decimals = regional ? 3 : 1;
  const seasonalMetrics = useMemo(() => {
    const temps = inspection.monthly_temp_c;
    const precips = inspection.monthly_precip_mm;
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

  const koppen = inspection.koppen_code ? koppenByCode(inspection.koppen_code) : null;

  return (
    <div data-testid="cell-inspector" className="flex flex-col gap-2.5 text-xs">
      {/* Coordinates & Elevation */}
      <div
        className={`grid gap-x-4 gap-y-2 rounded-sm border border-line bg-sunken/75 p-2.5 ${
          regional ? "grid-cols-[auto_1fr] whitespace-nowrap" : "grid-cols-2"
        }`}
      >
        <div>
          <div className="text-[9px] font-semibold tracking-[0.12em] text-ink-subtle uppercase">
            Coordinates
          </div>
          <div className="mt-0.5 font-mono text-ink">
            {inspection.lat_deg.toFixed(decimals)}°, {inspection.lon_deg.toFixed(decimals)}°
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
            {inspection.ground_kind && (
              <>
                <dt className="text-[10px] text-ink-subtle">Ground</dt>
                <dd data-testid="inspector-ground">
                  <span className="inline-block rounded-xs border border-line-strong bg-panel-raised px-2 py-0.5 text-[10px] font-medium text-ink">
                    {formatCodeLabel(inspection.ground_kind)}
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
            {!regional && (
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
            )}
            {inspection.is_land && (
              <>
                <div>
                  <div className="text-[10px] text-ink-subtle">River Discharge</div>
                  <div className="font-mono text-ink">
                    {formatDischarge(inspection.discharge_m3ps ?? 0, unitSystem)}
                  </div>
                </div>
                {!regional && (
                  <div>
                    <div className="text-[10px] text-ink-subtle">Soil Moisture</div>
                    <div className="font-mono text-ink">
                      {((inspection.mean_soil_moisture ?? 0) * 100).toFixed(0)}%
                    </div>
                  </div>
                )}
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
  );
});
