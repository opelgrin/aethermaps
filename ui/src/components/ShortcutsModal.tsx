import { Keyboard, X } from "lucide-react";

import { SHORTCUT_GUIDE } from "../lib/hotkeys";
import { shortcutLabel } from "../lib/shortcuts";
import { ModalDialog } from "./ui/ModalDialog";

interface ShortcutsModalProps {
  open: boolean;
  onClose: () => void;
}

const CATEGORIES = [
  "Tools",
  "Navigation & Panels",
  "Simulation & Timeline",
] as const;

export function ShortcutsModal({ open, onClose }: ShortcutsModalProps) {
  if (!open) {
    return null;
  }

  return (
    <ModalDialog
      open={open}
      onClose={onClose}
      testId="shortcuts-modal"
      ariaLabel="Keyboard Shortcuts"
      maxWidthClass="max-w-lg"
      panelClassName="rounded-md bg-panel-raised p-5"
    >
      <div className="mb-4 flex items-center justify-between border-b border-line pb-3">
        <div className="flex items-center gap-2 text-sm font-semibold text-ink">
          <Keyboard className="h-4 w-4 text-brass" />
          <span>Keyboard Shortcuts</span>
        </div>
        <button
          type="button"
          aria-label="Close shortcuts"
          onClick={onClose}
          className="rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="flex flex-col gap-4">
        {CATEGORIES.map((category) => (
          <section key={category}>
            <h3 className="mb-1.5 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
              {category}
            </h3>
            <div className="flex flex-col divide-y divide-line rounded-sm border border-line bg-sunken/60">
              {SHORTCUT_GUIDE.filter((item) => item.category === category).map((item) => (
                <div
                  key={item.label}
                  className="flex items-center justify-between px-3 py-1.5 text-xs"
                >
                  <span className="text-ink-muted">{item.label}</span>
                  <kbd className="rounded-xs border border-line-strong bg-panel-raised px-2 py-0.5 font-mono text-[10px] text-brass">
                    {typeof item.keys === "string"
                      ? item.keys
                      : item.keys.map((id) => shortcutLabel(id)).join(" / ")}
                  </kbd>
                </div>
              ))}
            </div>
          </section>
        ))}
      </div>
    </ModalDialog>
  );
}
