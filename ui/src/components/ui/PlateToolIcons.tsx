import type { ReactNode } from "react";

interface IconProps {
  className?: string;
}

/**
 * Plate tool icons, sized and stroked to match Lucide's 24x24 / 2px grid. They share one language:
 * an angular outline is a plate, a solid blob is land, and a plus adds one.
 */
function PlateToolIcon({ className = "h-4 w-4", children }: IconProps & { children: ReactNode }) {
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
      {children}
    </svg>
  );
}

/** A plate with a plus at its open corner. */
export function AddPlateIcon({ className }: IconProps) {
  return (
    <PlateToolIcon className={className}>
      <path d="M12 20H7l-4-8 4-8h10l3.5 7" />
      <path d="M18 15v6M15 18h6" />
    </PlateToolIcon>
  );
}

/** The plate of `AddPlateIcon`, carrying land. */
export function AddContinentIcon({ className }: IconProps) {
  return (
    <PlateToolIcon className={className}>
      <path d="M12 20H7l-4-8 4-8h10l3.5 7" />
      <path
        d="M7.3 9.2c.9-1.9 2.9-2.2 4.7-1.7 1.5.4 3.6.2 4.2 1.7.5 1.6-1.2 2.3-2.3 3.1-1.2.9-1 3.3-2.7 3.9-1.7.4-2-1.5-2.6-2.9C8 11.9 6.5 11 7.3 9.2Z"
        fill="currentColor"
        stroke="none"
      />
      <path d="M18 15v6M15 18h6" />
    </PlateToolIcon>
  );
}

/** A plate broken in two along a rift. */
export function SplitPlateIcon({ className }: IconProps) {
  return (
    <PlateToolIcon className={className}>
      <path d="M9.5 4H7l-4 8 4 8h3l-1.5-5 2.5-5Z" />
      <path d="M14.5 4H17l4 8-4 8h-2l-1.5-5 2.5-5Z" />
    </PlateToolIcon>
  );
}

/** Two plates fused into one, notched where their boundary used to be. */
export function JoinPlatesIcon({ className }: IconProps) {
  return (
    <PlateToolIcon className={className}>
      <path d="M5.5 5H9l3 3.5L15 5h3.5l3.5 7-3.5 7H15l-3-3.5L9 19H5.5L2 12Z" />
    </PlateToolIcon>
  );
}
