import type { ReactNode } from "react";
import { ChevronDown } from "lucide-react";

interface KeyPanelProps {
  title: string;
  /** Test id of the panel; that of its button ends in `-toggle`. */
  testId: string;
  widthClass: string;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}

/** Panel for the key of a map, which folds up to its title. */
export function KeyPanel({ title, testId, widthClass, open, onToggle, children }: KeyPanelProps) {
  return (
    <div
      data-testid={testId}
      className={`flex ${widthClass} flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 text-[11px] text-ink shadow-atlas backdrop-blur-md`}
    >
      <button
        type="button"
        data-testid={`${testId}-toggle`}
        aria-expanded={open}
        onClick={onToggle}
        className="flex items-center justify-between gap-3 px-2.5 py-1.5 text-[10px] font-semibold tracking-[0.14em] text-ink-muted uppercase transition hover:bg-hover hover:text-ink"
      >
        <span>{title}</span>
        <ChevronDown
          className={`h-3 w-3 transition-transform duration-150 ${open ? "" : "rotate-180"}`}
        />
      </button>
      {open && children}
    </div>
  );
}
