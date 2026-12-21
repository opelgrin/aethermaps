import { memo } from "react";

import type { RiverNetwork, SimSummary } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { formatPrecip, formatTemp } from "../../lib/units";

interface SimSummaryCardProps {
  summary: SimSummary;
  rivers: RiverNetwork | null;
  title: string;
  testId: string;
  compact?: boolean;
}

export const SimSummaryCard = memo(function SimSummaryCard({
  summary,
  rivers,
  title,
  testId,
  compact = false,
}: SimSummaryCardProps) {
  const unitSystem = useUnitSystem();
  return (
    <div
      data-testid={testId}
      className="mt-auto rounded-sm border border-line bg-sunken/70 p-2.5 text-[11px]"
    >
      <div className="mb-1.5 border-b border-line/70 pb-1 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
        {title}
      </div>
      <div className={`grid grid-cols-2 ${compact ? "gap-y-0.5" : "gap-y-1"} text-ink`}>
        <span className="text-ink-muted">Runtime</span>
        <span className="text-right font-mono">{summary.elapsed_ms.toFixed(0)} ms</span>
        <span className="text-ink-muted">Mean Temp</span>
        <span className="text-right font-mono">{formatTemp(summary.temp_mean_c, unitSystem)}</span>
        <span className="text-ink-muted">Mean Precip</span>
        <span className="text-right font-mono">
          {formatPrecip(summary.global_mean_precip_mm_yr, unitSystem, { suffix: "/yr" })}
        </span>
        {compact ? (
          <>
            <span className="text-ink-muted">Lakes / Rivers</span>
            <span className="text-right font-mono">
              {summary.freshwater_lake_count + summary.endorheic_lake_count} /{" "}
              {rivers?.polylines.length ?? 0}
            </span>
          </>
        ) : (
          <>
            <span className="text-ink-muted">Lakes (F/E)</span>
            <span className="text-right font-mono">
              {summary.freshwater_lake_count} / {summary.endorheic_lake_count}
            </span>
            <span className="text-ink-muted">Rivers</span>
            <span className="text-right font-mono">
              {rivers ? `${rivers.polylines.length} segs` : "—"}
            </span>
          </>
        )}
      </div>
    </div>
  );
});
