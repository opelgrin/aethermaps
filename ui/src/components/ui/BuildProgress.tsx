import { useState } from "react";
import { LoaderCircle } from "lucide-react";

import { SECONDARY_BUTTON } from "./controlStyles";
import { ProgressBar } from "./ProgressBar";

interface BuildProgressProps {
  /** Start of the test ids: `<testId>-progress` and `<testId>-cancel-build`. */
  testId: string;
  fraction: number;
  /** What is being made. */
  label: string;
  onCancel: () => void;
}

/** Progress of something being made from the world, with a way to stop it. */
export function BuildProgress({ testId, fraction, label, onCancel }: BuildProgressProps) {
  const [cancelling, setCancelling] = useState(false);
  const percent = Math.round(100 * fraction);
  return (
    <div data-testid={`${testId}-progress`} className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin text-brass" />
        <span role="status" className="flex-1 font-medium text-ink">
          {cancelling ? "Cancelling…" : label}
        </span>
        <span className="font-mono text-[10px] text-ink-muted tabular-nums">{percent}%</span>
      </div>
      <ProgressBar label={`${label}: progress`} percent={percent} />
      <button
        type="button"
        data-testid={`${testId}-cancel-build`}
        disabled={cancelling}
        onClick={() => {
          setCancelling(true);
          onCancel();
        }}
        className={SECONDARY_BUTTON}
      >
        Cancel
      </button>
    </div>
  );
}
