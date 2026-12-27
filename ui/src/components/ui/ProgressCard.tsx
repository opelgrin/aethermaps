import { LoaderCircle } from "lucide-react";

import { ProgressBar } from "./ProgressBar";

interface ProgressCardProps {
  testId: string;
  label: string;
  /** Accessible name of the bar. */
  barLabel: string;
  percent: number;
  detail: string;
  onCancel?: () => void;
}

/** Floating map card for a long-running task. */
export function ProgressCard({
  testId,
  label,
  barLabel,
  percent,
  detail,
  onCancel,
}: ProgressCardProps) {
  return (
    <div
      data-testid={testId}
      className="w-72 max-w-full rounded-md border border-line-strong/80 bg-panel/92 px-3 py-2 text-xs text-ink shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center gap-2">
        <LoaderCircle
          aria-hidden="true"
          className="h-3.5 w-3.5 shrink-0 animate-spin text-brass"
        />
        <span role="status" className="min-w-0 flex-1 truncate font-medium">
          {label}
        </span>
        <span className="font-mono text-[10px] text-ink-muted tabular-nums">{percent}%</span>
      </div>
      <div className="mt-1.5">
        <ProgressBar label={barLabel} percent={percent} />
      </div>
      <div className="mt-1 flex items-center justify-between text-[10px] text-ink-subtle">
        {/* Non-breaking space keeps the card height steady before the first stage arrives. */}
        <span>{detail || "\u00a0"}</span>
        {onCancel && (
          <button
            type="button"
            onClick={onCancel}
            className="pointer-events-auto rounded-xs px-1.5 py-0.5 font-medium text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            Cancel
          </button>
        )}
      </div>
    </div>
  );
}
