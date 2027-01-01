// Lookups over the engine's Köppen-Geiger and biome names, which are generated from
// `crates/engine/src/classification.rs` into `engine.generated.ts`.

import { BIOME_NAMES, KOPPEN_TABLE, OCEAN_CLASS_NAME } from "./engine.generated";

export { BIOME_NAMES };

export interface KoppenInfo {
  id: number;
  /** Conventional mixed-case code, e.g. `BWh` (the engine reports it uppercased). */
  code: string;
  name: string;
}

export interface KoppenGroup {
  label: string;
  classes: readonly KoppenInfo[];
}

export const KOPPEN_CLASSES: readonly KoppenInfo[] = KOPPEN_TABLE.map(([code, name], i) => ({
  id: i + 1,
  code,
  name,
}));

const GROUP_LABELS: readonly (readonly [letter: string, label: string])[] = [
  ["A", "Tropical"],
  ["B", "Arid"],
  ["C", "Temperate"],
  ["D", "Continental"],
  ["E", "Polar"],
];

export const KOPPEN_GROUPS: readonly KoppenGroup[] = GROUP_LABELS.map(([letter, label]) => ({
  label,
  classes: KOPPEN_CLASSES.filter((c) => c.code.startsWith(letter)),
}));

export function koppenById(id: number): KoppenInfo | null {
  return KOPPEN_CLASSES[id - 1] ?? null;
}

/** Looks up an engine code such as `BWH`; returns `null` for `OCEAN` or unknown codes. */
export function koppenByCode(code: string): KoppenInfo | null {
  const upper = code.toUpperCase();
  return KOPPEN_CLASSES.find((c) => c.code.toUpperCase() === upper) ?? null;
}

export function biomeNameById(id: number): string | null {
  return id === 0 ? OCEAN_CLASS_NAME : (BIOME_NAMES[id - 1] ?? null);
}

/** Class ids (excluding ocean) that occur at least once in a categorical raster. */
export function presentClassIds(raster: Uint8Array): ReadonlySet<number> {
  const seen = new Uint8Array(256);
  for (let i = 0; i < raster.length; i++) {
    seen[raster[i] ?? 0] = 1;
  }
  const ids = new Set<number>();
  for (let id = 1; id < seen.length; id++) {
    if (seen[id]) ids.add(id);
  }
  return ids;
}

/** Reads an engine code such as `TROPICAL_FOREST` as words. */
export function formatCodeLabel(code: string): string {
  return code
    .toLowerCase()
    .split("_")
    .map((part) => (part.length > 0 ? part.charAt(0).toUpperCase() + part.slice(1) : part))
    .join(" ");
}
