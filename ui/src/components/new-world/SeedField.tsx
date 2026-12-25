import { Dices } from "lucide-react";

import { parseSeed, randomSeed } from "./seed";

interface SeedFieldProps {
  /** Element id, also used as test id. */
  id: string;
  text: string;
  onChange: (text: string) => void;
}

export function SeedField({ id, text, onChange }: SeedFieldProps) {
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-[11px] text-ink-muted">
        Seed
      </label>
      <div className="flex gap-1.5">
        <input
          id={id}
          type="text"
          inputMode="numeric"
          data-testid={id}
          value={text}
          aria-invalid={parseSeed(text) === null}
          onChange={(e) => onChange(e.target.value)}
          className="w-full min-w-0 rounded-sm border border-line-strong bg-sunken px-2.5 py-1.5 font-mono text-ink focus:border-brass focus:outline-none aria-invalid:border-danger"
        />
        <button
          type="button"
          title="Randomize seed"
          aria-label="Randomize seed"
          onClick={() => onChange(String(randomSeed()))}
          className="rounded-sm border border-line-strong bg-panel px-2.5 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <Dices className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
