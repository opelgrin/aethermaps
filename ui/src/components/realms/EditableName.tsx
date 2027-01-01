import { useState } from "react";
import { Pencil } from "lucide-react";

import { MAX_REALM_NAME_CHARS } from "../../lib/engine.generated";

interface EditableNameProps {
  name: string;
  disabled: boolean;
  onRename: (name: string) => void;
}

/** Heading that turns into a field when clicked. Enter or leaving it renames, Escape does not. */
export function EditableName({ name, disabled, onRename }: EditableNameProps) {
  const [draft, setDraft] = useState<string | null>(null);
  if (draft === null) {
    return (
      <h3 className="min-w-0 text-sm font-semibold text-ink">
        <button
          type="button"
          data-testid="realms-rename"
          title="Rename"
          disabled={disabled}
          onClick={() => setDraft(name)}
          className="group flex max-w-full items-center gap-1 rounded-xs text-left hover:text-brass"
        >
          <span data-testid="realms-selection-name" className="truncate">
            {name}
          </span>
          <Pencil
            aria-hidden="true"
            className="h-3 w-3 shrink-0 text-ink-subtle group-hover:text-brass"
          />
        </button>
      </h3>
    );
  }
  const finish = () => {
    const next = draft.trim();
    setDraft(null);
    if (next !== "" && next !== name) onRename(next);
  };
  return (
    <input
      autoFocus
      type="text"
      data-testid="realms-name-field"
      aria-label="Name"
      value={draft}
      maxLength={MAX_REALM_NAME_CHARS}
      onFocus={(e) => e.target.select()}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={finish}
      onKeyDown={(e) => {
        if (e.key === "Enter") finish();
        else if (e.key === "Escape") setDraft(null);
      }}
      className="w-full min-w-0 rounded-sm border border-brass bg-sunken px-1.5 py-0.5 text-sm font-semibold text-ink focus:outline-none"
    />
  );
}
