interface ProgressBarProps {
  label: string;
  /** Whole percent done, or `null` when the length of the work is unknown. */
  percent: number | null;
}

export function ProgressBar({ label, percent }: ProgressBarProps) {
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent ?? undefined}
      className="h-1 overflow-hidden rounded-full bg-sunken"
    >
      <div
        className={`h-full rounded-full bg-brass transition-[width] duration-300 ${
          percent === null ? "animate-pulse" : ""
        }`}
        style={{ width: `${percent ?? 100}%` }}
      />
    </div>
  );
}
