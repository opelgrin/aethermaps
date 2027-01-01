import type { CellClimateReport } from "../bridge";
import { formatCodeLabel, koppenByCode } from "../lib/climateClasses";

/** Climate class and biome of a place, as entries of a two-column `<dl>`. */
export function ClimateClasses({ inspection }: { inspection: CellClimateReport }) {
  const koppen = inspection.koppen_code ? koppenByCode(inspection.koppen_code) : null;
  return (
    <>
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
    </>
  );
}
