import { memo } from "react";
import { ChevronDown } from "lucide-react";

import { BIOME_NAMES, KOPPEN_GROUPS } from "../lib/climateClasses";
import { BIOME_COLORS, KOPPEN_COLORS, type Rgb } from "../lib/palette.generated";

export interface ClassKeyData {
  layer: "biome" | "koppen";
  /** Class ids that occur in the current world. */
  presentIds: ReadonlySet<number>;
}

interface KeyEntry {
  id: number;
  code?: string;
  name: string;
}

interface KeyContent {
  title: string;
  colors: readonly Rgb[];
  groups: readonly { label?: string; entries: readonly KeyEntry[] }[];
}

const KEY_CONTENT: Record<ClassKeyData["layer"], KeyContent> = {
  biome: {
    title: "Biome Key",
    colors: BIOME_COLORS,
    groups: [{ entries: BIOME_NAMES.map((name, i) => ({ id: i + 1, name })) }],
  },
  koppen: {
    title: "Climate Key",
    colors: KOPPEN_COLORS,
    groups: KOPPEN_GROUPS.map((group) => ({ label: group.label, entries: group.classes })),
  },
};

interface ClassKeyProps extends ClassKeyData {
  open: boolean;
  onToggle: () => void;
}

/** Colour key for a categorical climate layer, limited to the classes visible in this world. */
export const ClassKey = memo(function ClassKey({ layer, presentIds, open, onToggle }: ClassKeyProps) {
  const { title, colors, groups } = KEY_CONTENT[layer];
  const visibleGroups = groups
    .map((group) => ({ ...group, entries: group.entries.filter((e) => presentIds.has(e.id)) }))
    .filter((group) => group.entries.length > 0);

  return (
    <div
      data-testid="class-key"
      className="flex w-60 flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 text-[11px] text-ink shadow-atlas backdrop-blur-md"
    >
      <button
        type="button"
        data-testid="class-key-toggle"
        aria-expanded={open}
        onClick={onToggle}
        className="flex items-center justify-between gap-3 px-2.5 py-1.5 text-[10px] font-semibold tracking-[0.14em] text-ink-muted uppercase transition hover:bg-hover hover:text-ink"
      >
        <span>{title}</span>
        <ChevronDown
          className={`h-3 w-3 transition-transform duration-150 ${open ? "" : "rotate-180"}`}
        />
      </button>

      {open && (
        <div className="flex max-h-[calc(100vh-220px)] flex-col gap-1.5 overflow-y-auto border-t border-line px-2.5 py-1.5">
          {visibleGroups.map((group) => (
            <section
              key={group.label ?? title}
              aria-label={group.label ?? title}
              className="flex flex-col gap-0.5"
            >
              {group.label && (
                <div className="text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
                  {group.label}
                </div>
              )}
              <ul className="flex flex-col gap-0.5">
                {group.entries.map((entry) => (
                  <li key={entry.id} className="flex items-center gap-1.5">
                    <span
                      aria-hidden="true"
                      className="h-2.5 w-2.5 shrink-0 rounded-xs border border-line-strong/80"
                      style={{ backgroundColor: `rgb(${colors[entry.id]?.join(",")})` }}
                    />
                    {entry.code && (
                      <span className="w-7 shrink-0 font-mono text-[10px] text-ink-muted">
                        {entry.code}
                      </span>
                    )}
                    <span className="min-w-0 leading-tight">{entry.name}</span>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>
      )}
    </div>
  );
});
