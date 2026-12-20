import { memo } from "react";

import type { RiverNetwork, SimSummary } from "../../bridge";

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
  return (
    <div
      data-testid={testId}
      className="mt-auto rounded-lg border border-slate-800 bg-slate-950/70 p-2.5 text-[11px]"
    >
      <div className="mb-1 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
        {title}
      </div>
      <div className={`grid grid-cols-2 ${compact ? "gap-y-0.5" : "gap-y-1"} text-slate-300`}>
        <span className="text-slate-400">Runtime</span>
        <span className="text-right font-mono">{summary.elapsed_ms.toFixed(0)} ms</span>
        <span className="text-slate-400">Mean Temp</span>
        <span className="text-right font-mono">{summary.temp_mean_c.toFixed(1)} °C</span>
        <span className="text-slate-400">Mean Precip</span>
        <span className="text-right font-mono">
          {Math.round(summary.global_mean_precip_mm_yr)} mm/yr
        </span>
        {compact ? (
          <>
            <span className="text-slate-400">Lakes / Rivers</span>
            <span className="text-right font-mono">
              {summary.freshwater_lake_count + summary.endorheic_lake_count} /{" "}
              {rivers?.polylines.length ?? 0}
            </span>
          </>
        ) : (
          <>
            <span className="text-slate-400">Lakes (F/E)</span>
            <span className="text-right font-mono">
              {summary.freshwater_lake_count} / {summary.endorheic_lake_count}
            </span>
            <span className="text-slate-400">Rivers</span>
            <span className="text-right font-mono">
              {rivers ? `${rivers.polylines.length} segs` : "—"}
            </span>
          </>
        )}
      </div>
    </div>
  );
});
