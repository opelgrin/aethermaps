import type { CellClimateReport } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { shortcutLabel } from "../../lib/shortcuts";
import { formatPrecip, formatTemp, formatTempDelta } from "../../lib/units";
import { ClimateClasses } from "../ClimateClasses";
import { Climograph } from "../Climograph";

interface PlaceClimateProps {
  /** `null` while it loads. */
  climate: CellClimateReport | null;
  selectedMonth: number | null;
  onSelectMonth: (month: number | null) => void;
}

/** Compact annual temperature, seasonal swing, and precipitation readout. */
function AnnualClimateStats({ climate }: { climate: CellClimateReport }) {
  const units = useUnitSystem();
  const temps = climate.monthly_temp_c;
  const swingC =
    temps && temps.length === 12 ? Math.max(...temps) - Math.min(...temps) : null;
  return (
    <dl
      data-testid="realms-climate-stats"
      className="grid grid-cols-3 gap-1.5 rounded-sm border border-line bg-sunken/75 px-2 py-1.5"
    >
      <div className="min-w-0">
        <dt className="text-[10px] text-ink-subtle">Mean</dt>
        <dd className="truncate font-mono text-[11px] text-ink tabular-nums">
          {climate.mean_temp_c !== null ? formatTemp(climate.mean_temp_c, units) : "—"}
        </dd>
      </div>
      <div className="min-w-0" title="Warmest month minus coldest month temperature">
        <dt className="text-[10px] text-ink-subtle">Swing</dt>
        <dd className="truncate font-mono text-[11px] text-ink tabular-nums">
          {swingC !== null ? `Δ${formatTempDelta(swingC, units)}` : "—"}
        </dd>
      </div>
      <div className="min-w-0">
        <dt className="text-[10px] text-ink-subtle">Precip</dt>
        <dd className="truncate font-mono text-[11px] text-ink tabular-nums">
          {formatPrecip(climate.annual_precip_mm ?? 0, units, { suffix: "/yr" })}
        </dd>
      </div>
    </dl>
  );
}

/** Climate of a city or settlement. Land has none: an average would hide the differences within it. */
export function PlaceClimate({ climate, selectedMonth, onSelectMonth }: PlaceClimateProps) {
  return (
    <section data-testid="realms-climate" className="flex flex-col gap-1.5">
      <h3 className="text-[11px] font-medium text-ink-muted">Climate</h3>
      {climate === null && (
        <div className="rounded-sm border border-line bg-sunken/75 px-2.5 py-4 text-center text-[11px] text-ink-subtle">
          Loading climate…
        </div>
      )}
      {climate?.has_simulation && (
        <>
          <dl className="grid grid-cols-[auto_1fr] items-center gap-x-2.5 gap-y-1.5">
            <ClimateClasses inspection={climate} />
          </dl>
          <AnnualClimateStats climate={climate} />
          {climate.monthly_temp_c && climate.monthly_precip_mm && (
            <Climograph
              monthlyTempC={climate.monthly_temp_c}
              monthlyPrecipMm={climate.monthly_precip_mm}
              selectedMonth={selectedMonth}
              isLand={climate.is_land}
              onSelectMonth={onSelectMonth}
            />
          )}
        </>
      )}
      {climate && !climate.has_simulation && (
        <p className="leading-relaxed text-ink-muted">
          Run Simulate ({shortcutLabel("world.simulate")}) to see the climate.
        </p>
      )}
    </section>
  );
}
