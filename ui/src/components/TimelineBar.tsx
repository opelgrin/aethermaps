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
      className="pointer-events-auto mx-auto flex w-max items-center gap-1 rounded-xl border border-slate-700/70 bg-slate-950/84 px-2 py-1 shadow-2xl backdrop-blur-md"
    >
      <button
        type="button"
        title="Play / Pause seasonal cycle (P)"
        data-testid="timeline-play-btn"
        onClick={onTogglePlay}
        className={`flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition ${
          playing
            ? "bg-sky-500 text-slate-950"
            : "bg-slate-800 text-slate-300 hover:bg-slate-700 hover:text-white"
        }`}
      >
        {playing ? <Pause className="h-3 w-3 fill-current" /> : <Play className="h-3 w-3 fill-current" />}
      </button>

      <button
        type="button"
        data-testid="month-btn-annual"
        onClick={() => onSelectMonth(null)}
        className={`shrink-0 rounded-md px-1.5 py-0.5 text-[11px] font-medium transition ${
          selectedMonth === null
            ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
            : "text-slate-400 hover:bg-slate-800 hover:text-slate-200"
        }`}
      >
        Yr
      </button>

      <div className="h-3.5 w-px bg-slate-800" />

      <div className="flex items-center gap-0.5">
        {MONTH_LABELS.map((label, idx) => (
          <button
            key={label}
            type="button"
            title={label}
            data-testid={`month-btn-${idx}`}
            onClick={() => onSelectMonth(idx)}
            className={`rounded px-1 py-0.5 text-[10px] font-medium transition ${
              selectedMonth === idx
                ? "bg-sky-500/25 text-sky-300 ring-1 ring-sky-500/50"
                : "text-slate-400 hover:bg-slate-800/80 hover:text-slate-200"
            }`}
          >
            {label}
          </button>
        ))}
      </div>
    </div>
  );
});
