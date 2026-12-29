import { X } from "lucide-react";

/** Ends every options bar of a tool in hand, and leads back to the hand tool. */
export function PutDownToolButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      type="button"
      data-testid="put-down-tool-btn"
      title="Put this tool down (V)"
      aria-label="Put this tool down"
      onClick={onClick}
      className="shrink-0 rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
    >
      <X className="h-3.5 w-3.5" />
    </button>
  );
}
