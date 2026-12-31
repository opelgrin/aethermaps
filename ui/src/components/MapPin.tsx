interface MapPinProps {
  testId: string;
  /** Place on the map, as CSS lengths. */
  left: string | number;
  top: string | number;
}

/** Marks the place under inspection. */
export function MapPin({ testId, left, top }: MapPinProps) {
  return (
    <div
      data-testid={testId}
      style={{ left, top }}
      className="pointer-events-none absolute h-3.5 w-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-pin-ring bg-brass shadow-[0_0_8px_rgba(0,0,0,0.75)]"
    />
  );
}
