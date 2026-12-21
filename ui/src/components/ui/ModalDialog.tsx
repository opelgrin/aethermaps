import { useRef, type ReactNode } from "react";

interface ModalDialogProps {
  open: boolean;
  onClose: () => void;
  testId: string;
  ariaLabel: string;
  maxWidthClass?: string;
  backdropClassName?: string;
  panelClassName?: string;
  children: ReactNode;
}

/**
 * Accessible studio modal dialog shell shared across Welcome, New Project, Export, and Shortcuts.
 */
export function ModalDialog({
  open,
  onClose,
  testId,
  ariaLabel,
  maxWidthClass = "max-w-lg",
  backdropClassName = "bg-backdrop/60 backdrop-blur-[2px]",
  panelClassName = "rounded-md bg-panel-raised",
  children,
}: ModalDialogProps) {
  const backdropPointerDownRef = useRef(false);

  if (!open) return null;

  return (
    <div
      data-testid={testId}
      className={`fixed inset-0 z-50 flex items-center justify-center p-4 ${backdropClassName}`}
      onMouseDown={(e) => {
        // Guard against closing when a mousedown starts inside the dialog (e.g. tab switch that
        // resizes the modal or slider drag) and the mouseup lands on the backdrop.
        backdropPointerDownRef.current = e.target === e.currentTarget;
      }}
      onClick={(e) => {
        if (backdropPointerDownRef.current && e.target === e.currentTarget) {
          onClose();
        }
        backdropPointerDownRef.current = false;
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={ariaLabel}
        className={`flex max-h-[90vh] w-full flex-col overflow-hidden border border-line-strong shadow-atlas ${maxWidthClass} ${panelClassName}`}
        onClick={(e) => e.stopPropagation()}
      >
        {children}
      </div>
    </div>
  );
}
