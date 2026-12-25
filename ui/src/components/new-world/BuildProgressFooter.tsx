import { useState } from "react";
import { LoaderCircle } from "lucide-react";

import type { WorldBuildProgress } from "../../bridge";
import { ProgressBar } from "../ui/ProgressBar";

interface BuildProgressFooterProps {
  progress: WorldBuildProgress;
  onCancel: () => Promise<boolean>;
}

/** Replaces the dialog buttons while a world is being created. */
export function BuildProgressFooter({ progress, onCancel }: BuildProgressFooterProps) {
  const [cancelling, setCancelling] = useState(false);
  // Generators that run in one step cannot tell how far along they are.
  const staged = progress.steps > 1;
  const percent = staged ? Math.round(progress.fraction * 100) : null;
  const details = [
    staged ? `Step ${progress.step} of ${progress.steps}` : "",
    progress.message,
  ].filter((text) => text.length > 0);

  return (
    <div
      data-testid="world-build-progress"
      className="flex items-center gap-4 border-t border-line bg-panel px-5 py-2.5 text-xs"
    >
      <div className="min-w-0 flex-1">
        <div className="mb-1.5 flex items-center gap-2">
          <LoaderCircle
            aria-hidden="true"
            className="h-3.5 w-3.5 shrink-0 animate-spin text-brass"
          />
          <span role="status" className="font-medium text-ink">
            {cancelling ? "Cancelling…" : progress.stage_label}
          </span>
          <span className="min-w-0 flex-1 truncate text-[11px] text-ink-muted">
            {details.join(" · ")}
          </span>
          {percent !== null && (
            <span className="font-mono text-[10px] text-ink-muted tabular-nums">{percent}%</span>
          )}
        </div>
        <ProgressBar label="World creation progress" percent={percent} />
      </div>
      <button
        type="button"
        data-testid="cancel-world-build-btn"
        disabled={cancelling}
        onClick={() => {
          setCancelling(true);
          void onCancel().then((ok) => {
            if (!ok) setCancelling(false);
          });
        }}
        className="rounded-sm border border-line-strong bg-panel-raised px-3 py-1.5 font-medium text-ink transition hover:bg-hover disabled:cursor-not-allowed disabled:opacity-50"
      >
        Cancel
      </button>
    </div>
  );
}
