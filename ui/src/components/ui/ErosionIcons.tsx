interface IconProps {
  className?: string;
}

/**
 * Local Erode Terrain brush icon ("Slumped Peak"):
 * A single asymmetric mountain peak settling into a softened talus slope beneath
 * its dashed former summit. Sized and stroked to match Lucide's 24x24 / 2px grid.
 */
export function ErodeBrushIcon({ className = "h-4 w-4" }: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
    >
      <path d="M5.5 13 11 4l6.5 8" strokeDasharray="2.2 3" opacity={0.68} />
      <path d="M2 20c3.5-6 6-8.5 9.5-7 3 1.3 5.5 4.5 10.5 7H2Z" />
    </svg>
  );
}

/**
 * Global Erosion icon ("Worn Range"):
 * A broad multi-peak mountain chain wearing down into gentler rolling relief
 * beneath its dashed original ridge line. Sibling to `ErodeBrushIcon`.
 */
export function GlobalErosionIcon({ className = "h-4 w-4" }: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
    >
      <path d="M4 13.5 10 4.5l4.2 5.5 3-3.2L20.5 12" strokeDasharray="2.2 3" opacity={0.65} />
      <path d="M2 20c3-4.8 6.2-6.2 9.8-3.8 3.6 2.4 6.8 1.6 10.2-1.7" />
      <path d="M2 20h20" />
    </svg>
  );
}
