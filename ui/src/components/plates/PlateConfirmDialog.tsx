import { ModalDialog } from "../ui/ModalDialog";

interface PlateConfirmDialogProps {
  title: string;
  text: string;
  confirmLabel: string;
  onConfirm: () => void;
  onClose: () => void;
}

/** Asks before something the user made is given up. */
export function PlateConfirmDialog({
  title,
  text,
  confirmLabel,
  onConfirm,
  onClose,
}: PlateConfirmDialogProps) {
  return (
    <ModalDialog
      open
      onClose={onClose}
      testId="plate-confirm-dialog"
      ariaLabel={title}
      maxWidthClass="max-w-sm"
      panelClassName="rounded-md bg-panel-raised p-5"
    >
      <h2 className="text-sm font-semibold text-ink">{title}</h2>
      <p className="mt-2 text-xs leading-relaxed text-ink-muted">{text}</p>
      <div className="mt-4 flex justify-end gap-2 text-xs">
        <button
          type="button"
          autoFocus
          onClick={onClose}
          className="rounded-sm border border-line-strong bg-panel px-3 py-1.5 font-medium text-ink transition hover:bg-hover"
        >
          Keep editing
        </button>
        <button
          type="button"
          data-testid="plate-confirm-btn"
          onClick={onConfirm}
          className="rounded-sm bg-ink px-3 py-1.5 font-semibold text-ink-on-solid transition hover:bg-ink/90"
        >
          {confirmLabel}
        </button>
      </div>
    </ModalDialog>
  );
}
