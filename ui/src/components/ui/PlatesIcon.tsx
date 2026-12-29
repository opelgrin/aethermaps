/**
 * Edit Plates icon: a globe split by plate boundaries that meet in one point. Sized and stroked to
 * match Lucide's 24x24 / 2px grid.
 */
export function PlatesIcon({ className = "h-4 w-4" }: { className?: string }) {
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
      <circle cx="12" cy="12" r="10" />
      <path d="m11 13-2.5-3L10 6.5 8.5 2.8M11 13l4.5-.5 2 2.5 3.8.2M11 13l-1.5 4 1.5 4.8" />
    </svg>
  );
}
