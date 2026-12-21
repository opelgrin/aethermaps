interface AetherMarkProps {
  className?: string;
  /** Uses bolder optical strokes tuned for small sizes (<= 20px, e.g. TopBar & menus). */
  compact?: boolean;
}

/**
 * AetherMaps brand emblem: Compass-A monogram combining a drafting divider `A`,
 * latitude rule, meridian ring, and brass apex pivot. Reads colors strictly from
 * active CSS theme tokens so it adapts cleanly across Obsidian Slate and Atlas Plate.
 */
export function AetherMark({ className = "h-4 w-4", compact = false }: AetherMarkProps) {
  if (compact) {
    return (
      <svg
        viewBox="0 0 64 64"
        fill="none"
        aria-hidden="true"
        className={className}
      >
        <circle
          cx="32"
          cy="32"
          r="24"
          stroke="var(--aether-ink-subtle)"
          strokeWidth="3.2"
        />
        <line
          x1="12"
          y1="39"
          x2="52"
          y2="39"
          stroke="var(--aether-verdigris)"
          strokeWidth="2.4"
          strokeOpacity="0.8"
        />
        <path
          d="M32 14 L18.5 47 M32 14 L45.5 47"
          stroke="var(--aether-ink)"
          strokeWidth="4.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <circle cx="32" cy="14" r="3.6" fill="var(--aether-brass)" />
      </svg>
    );
  }

  return (
    <svg
      viewBox="0 0 64 64"
      fill="none"
      aria-hidden="true"
      className={className}
    >
      <circle
        cx="32"
        cy="32"
        r="24"
        stroke="var(--aether-ink-subtle)"
        strokeWidth="2.1"
        strokeOpacity="0.9"
      />
      <line
        x1="9.2"
        y1="38.5"
        x2="54.8"
        y2="38.5"
        stroke="var(--aether-verdigris)"
        strokeWidth="1.8"
        strokeOpacity="0.72"
      />
      <path
        d="M32 14.5 L19.5 47.5 M32 14.5 L44.5 47.5"
        stroke="var(--aether-ink)"
        strokeWidth="3.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M24 38.5 A11 11 0 0 0 40 38.5"
        stroke="var(--aether-ink)"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <circle
        cx="32"
        cy="14.5"
        r="3"
        fill="var(--aether-brass)"
        stroke="var(--aether-panel)"
        strokeWidth="1.2"
      />
      <line
        x1="32"
        y1="4.5"
        x2="32"
        y2="9.5"
        stroke="var(--aether-brass)"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
    </svg>
  );
}
