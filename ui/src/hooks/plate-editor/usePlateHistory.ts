import { useCallback, useState } from "react";

import type { PlateEdit } from "../../bridge";
import { withStep, type PlateStep } from "../../lib/plates";

interface History {
  steps: readonly PlateStep[];
  undone: readonly PlateStep[];
}

const NO_HISTORY: History = { steps: [], undone: [] };

/** The changes made to the plates so far, and those undone since the last one. */
export function usePlateHistory() {
  const [{ steps, undone }, setHistory] = useState<History>(NO_HISTORY);

  const reset = useCallback(() => setHistory(NO_HISTORY), []);

  const apply = useCallback((edit: PlateEdit, gesture: string) => {
    setHistory(({ steps: all }) => ({ steps: withStep(all, { edit, gesture }), undone: [] }));
  }, []);

  /** Takes a change back for good, wherever it is in the list. */
  const drop = useCallback((edit: PlateEdit) => {
    setHistory(({ steps: all }) => ({
      steps: all.filter((step) => step.edit !== edit),
      undone: [],
    }));
  }, []);

  const undo = useCallback(() => {
    setHistory(({ steps: all, undone: later }) => {
      const last = all[all.length - 1];
      return last ? { steps: all.slice(0, -1), undone: [...later, last] } : { steps: all, undone: later };
    });
  }, []);

  const redo = useCallback(() => {
    setHistory(({ steps: all, undone: later }) => {
      const next = later[later.length - 1];
      return next ? { steps: [...all, next], undone: later.slice(0, -1) } : { steps: all, undone: later };
    });
  }, []);

  return { steps, undone, reset, apply, drop, undo, redo };
}
