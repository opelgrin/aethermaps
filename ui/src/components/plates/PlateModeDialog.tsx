import type { PlateMode } from "../../hooks/usePlateMode";
import { PlateConfirmDialog } from "./PlateConfirmDialog";

/** Asks before terrain edits are replaced or plate changes are dropped. */
export function PlateModeDialog({ mode }: { mode: PlateMode }) {
  const { question, build, discard, closeQuestion } = mode;
  if (question === "replace") {
    return (
      <PlateConfirmDialog
        title="Replace your terrain edits?"
        text="Building from plates makes new terrain for the whole world, so what you sculpted or eroded will be gone. You can undo it afterwards."
        confirmLabel="Build terrain"
        onConfirm={() => void build()}
        onClose={closeQuestion}
      />
    );
  }
  if (question === "discard") {
    return (
      <PlateConfirmDialog
        title="Discard your plate changes?"
        text="The world stays as it was before you started editing plates."
        confirmLabel="Discard changes"
        onConfirm={discard}
        onClose={closeQuestion}
      />
    );
  }
  return null;
}
