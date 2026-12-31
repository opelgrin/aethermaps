import { Dices } from "lucide-react";

import { parseSeed, randomSeed } from "../../lib/seed";

interface SeedFieldProps {
  /** Element id, also used as test id. */
  id: string;
  text: string;
  label?: string;
  disabled?: boolean;
  onChange: (text: string) => void;
}

export function SeedField({ id, text, label = "Seed", disabled = false, onChange }: SeedFieldProps) {
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-[11px] text-ink-muted">
        {label}
      </label>
      <div className="flex gap-1.5">
        <input
          id={id}
          type="text"
          inputMode="numeric"
          data-testid={id}
          value={text}
          disabled={disabled}
          aria-invalid={parseSeed(text) === null}
          onChange={(e) => onChange(e.target.value)}
          className="w-full min-w-0 rounded-sm border border-line-strong bg-sunken px-2.5 py-1.5 font-mono text-ink focus:border-brass focus:outline-none disabled:opacity-60 aria-invalid:border-danger"
        />
        <button
          type="button"
          title={`Randomize ${label.toLowerCase()}`}
          aria-label={`Randomize ${label.toLowerCase()}`}
          disabled={disabled}
          onClick={() => onChange(String(randomSeed()))}
          className="rounded-sm border border-line-strong bg-panel px-2.5 text-ink-muted transition hover:bg-hover hover:text-ink disabled:cursor-not-allowed disabled:opacity-50"
        >
          <Dices className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
