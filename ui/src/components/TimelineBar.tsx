import { memo } from "react";
import { Pause, Play } from "lucide-react";

import { MONTH_LABELS } from "../lib/colorscales";

interface TimelineBarProps {
  selectedMonth: number | null;
  playing: boolean;
  onSelectMonth: (month: number | null) => void;
  onTogglePlay: () => void;
}

export const TimelineBar = memo(function TimelineBar({
  selectedMonth,
  playing,
  onSelectMonth,
  onTogglePlay,
}: TimelineBarProps) {
  return (
    <div
      data-testid="timeline-bar"
      className="pointer-events-auto mx-auto flex w-max items-center gap-1 rounded-md border border-line-strong/80 bg-panel/92 px-2 py-1 shadow-atlas backdrop-blur-md"
    >
      <button
        type="button"
        title="Play / Pause seasonal cycle (P)"
        data-testid="timeline-play-btn"
        onClick={onTogglePlay}
        className={`flex h-6 w-6 shrink-0 items-center justify-center rounded-sm transition ${
          playing
            ? "bg-ink text-ink-on-solid"
            : "border border-line bg-sunken/80 text-ink-muted hover:bg-hover hover:text-ink"
        }`}
      >
        {playing ? (
          <Pause className="h-3 w-3 fill-current" />
        ) : (
          <Play className="h-3 w-3 fill-current" />
        )}
      </button>

      <button
        type="button"
        title="Annual values. Wind is the 12-month mean, so winds that reverse with the seasons partly cancel out. Pick a month for seasonal winds."
        data-testid="month-btn-annual"
        onClick={() => onSelectMonth(null)}
        className={`shrink-0 rounded-sm px-1.5 py-0.5 font-mono text-[10px] font-medium transition ${
          selectedMonth === null
            ? "bg-brass-soft text-brass ring-1 ring-brass-line"
            : "text-ink-muted hover:bg-hover hover:text-ink"
        }`}
      >
        Yr
      </button>

      <div className="mx-0.5 h-3.5 w-px bg-line" />

      <div className="flex items-center gap-0.5">
        {MONTH_LABELS.map((label, idx) => (
          <button
            key={label}
            type="button"
            title={label}
            aria-label={label}
            data-testid={`month-btn-${idx}`}
            onClick={() => onSelectMonth(idx)}
            className={`rounded-sm px-1.5 py-0.5 font-mono text-[10px] font-medium transition ${
              selectedMonth === idx
                ? "bg-brass-soft text-brass ring-1 ring-brass-line"
                : "text-ink-muted hover:bg-hover hover:text-ink"
            }`}
          >
            {/* Initials where the full names do not fit between the legend and the zoom buttons. */}
            <span className="@max-[468px]:hidden">{label}</span>
            <span className="hidden @max-[468px]:inline">{label.charAt(0)}</span>
          </button>
        ))}
      </div>
    </div>
  );
});
