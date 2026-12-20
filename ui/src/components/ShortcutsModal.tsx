import { Keyboard, X } from "lucide-react";

import { SHORTCUT_GUIDE } from "../lib/hotkeys";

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
    <div
      data-testid="shortcuts-modal"
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="w-full max-w-lg rounded-xl border border-slate-700/80 bg-slate-900 p-5 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-4 flex items-center justify-between">
          <div className="flex items-center gap-2 text-sm font-semibold text-slate-100">
            <Keyboard className="h-4 w-4 text-sky-400" />
            <span>Keyboard Shortcuts</span>
          </div>
          <button
            type="button"
            aria-label="Close shortcuts"
            onClick={onClose}
            className="rounded-md p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex flex-col gap-4">
          {CATEGORIES.map((category) => (
            <section key={category}>
              <h3 className="mb-2 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                {category}
              </h3>
              <div className="flex flex-col divide-y divide-slate-800/80 rounded-lg border border-slate-800 bg-slate-950/60">
                {SHORTCUT_GUIDE.filter((item) => item.category === category).map((item) => (
                  <div
                    key={item.keys}
                    className="flex items-center justify-between px-3 py-1.5 text-xs"
                  >
                    <span className="text-slate-300">{item.label}</span>
                    <kbd className="rounded border border-slate-700 bg-slate-800 px-2 py-0.5 font-mono text-[11px] text-sky-300">
                      {item.keys}
                    </kbd>
                  </div>
                ))}
              </div>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}
