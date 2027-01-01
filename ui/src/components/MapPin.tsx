interface MapPinProps {
  testId: string;
  /** Place on the map, as CSS lengths. */
  left: string | number;
  top: string | number;
  /** `crosshair` distinguishes a sampled point from city dots on the political map. */
  variant?: "dot" | "crosshair";
}

/** Marks the place under inspection. */
export function MapPin({ testId, left, top, variant = "dot" }: MapPinProps) {
  if (variant === "crosshair") {
    return (
      <div
        data-testid={testId}
        style={{ left, top }}
        className="pointer-events-none absolute flex h-5 w-5 -translate-x-1/2 -translate-y-1/2 items-center justify-center"
      >
        <span className="absolute h-5 w-px bg-pin-ring shadow-[0_0_4px_rgba(0,0,0,0.85)]" />
        <span className="absolute h-px w-5 bg-pin-ring shadow-[0_0_4px_rgba(0,0,0,0.85)]" />
        <span className="h-2 w-2 rounded-full border border-pin-ring bg-brass shadow-[0_0_6px_rgba(0,0,0,0.85)]" />
      </div>
    );
  }
  return (
    <div
      data-testid={testId}
      style={{ left, top }}
      className="pointer-events-none absolute h-3.5 w-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-pin-ring bg-brass shadow-[0_0_8px_rgba(0,0,0,0.75)]"
    />
  );
}
