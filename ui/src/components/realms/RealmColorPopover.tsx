import { useEffect, useRef, useState } from "react";

import type { Realm } from "../../bridge";
import { cssRgb } from "../../lib/colorscales";
import { REALM_CLASS_COLORS } from "../../lib/palette.generated";
import { realmRgb } from "../../lib/politicalMap";

const COLOR_COUNT = (REALM_CLASS_COLORS.length - 2) / 2;

interface RealmColorPopoverProps {
  realm: Realm;
  disabled: boolean;
  onPick: (color: number) => void;
}

/** Clickable realm colour swatch that opens a tidy 6×2 palette popover. */
export function RealmColorPopover({ realm, disabled, onPick }: RealmColorPopoverProps) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  return (
    <div ref={rootRef} className="relative shrink-0">
      <button
        type="button"
        data-testid="realms-color-trigger"
        title="Change colour"
        aria-label="Change realm colour"
        aria-expanded={open}
        disabled={disabled}
        onClick={() => setOpen((was) => !was)}
        style={{ backgroundColor: cssRgb(realmRgb(realm)) }}
        className="flex h-3.5 w-3.5 items-center justify-center rounded-[3px] border border-line-strong ring-offset-1 ring-offset-panel transition hover:ring-2 hover:ring-brass focus:outline-none focus:ring-2 focus:ring-brass disabled:cursor-not-allowed disabled:opacity-50"
      />
      {open && (
        <div
          role="group"
          aria-label="Colour"
          data-testid="realms-color-popover"
          className="absolute top-full left-0 z-30 mt-1.5 grid w-max grid-cols-[repeat(6,1.25rem)] gap-1.5 rounded-md border border-line-strong bg-panel-raised p-2 shadow-atlas"
        >
          {Array.from({ length: COLOR_COUNT }, (_, color) => (
            <button
              key={color}
              type="button"
              data-testid={`realms-color-${color}`}
              aria-label={`Colour ${color + 1}`}
              aria-pressed={realm.color === color}
              disabled={disabled}
              onClick={() => {
                onPick(color);
                setOpen(false);
              }}
              style={{ backgroundColor: cssRgb(realmRgb({ ...realm, color })) }}
              className={`h-5 w-5 rounded-xs border border-line-strong transition ${
                realm.color === color ? "ring-2 ring-brass" : "hover:ring-1 hover:ring-ink-muted"
              }`}
            />
          ))}
        </div>
      )}
    </div>
  );
}
