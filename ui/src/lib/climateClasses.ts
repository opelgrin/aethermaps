// Human-readable names for the engine's Köppen-Geiger and biome class ids. The order mirrors the
// enums in `crates/engine/src/classification.rs`; `climateClasses.test.ts` fails if they drift.

export interface KoppenInfo {
  id: number;
  /** Conventional mixed-case code, e.g. `BWh` (the engine reports it uppercased). */
  code: string;
  name: string;
}

export interface KoppenGroup {
  letter: "A" | "B" | "C" | "D" | "E";
  label: string;
  classes: readonly KoppenInfo[];
}

/** `[code, name]` in engine id order, starting at id 1 (`0 = ocean`). */
const KOPPEN_TABLE: readonly (readonly [string, string])[] = [
  ["Af", "Tropical rainforest"],
  ["Am", "Tropical monsoon"],
  ["Aw", "Tropical savanna"],
  ["BWh", "Hot desert"],
  ["BWk", "Cold desert"],
  ["BSh", "Hot semi-arid"],
  ["BSk", "Cold semi-arid"],
  ["Csa", "Hot-summer Mediterranean"],
  ["Csb", "Warm-summer Mediterranean"],
  ["Csc", "Cold-summer Mediterranean"],
  ["Cwa", "Monsoon humid subtropical"],
  ["Cwb", "Subtropical highland"],
  ["Cwc", "Cold subtropical highland"],
  ["Cfa", "Humid subtropical"],
  ["Cfb", "Temperate oceanic"],
  ["Cfc", "Subpolar oceanic"],
  ["Dsa", "Dry-summer hot continental"],
  ["Dsb", "Dry-summer warm continental"],
  ["Dsc", "Dry-summer subarctic"],
  ["Dsd", "Dry-summer severe subarctic"],
  ["Dwa", "Monsoon hot continental"],
  ["Dwb", "Monsoon warm continental"],
  ["Dwc", "Monsoon subarctic"],
  ["Dwd", "Monsoon severe subarctic"],
  ["Dfa", "Hot-summer continental"],
  ["Dfb", "Warm-summer continental"],
  ["Dfc", "Subarctic"],
  ["Dfd", "Severe subarctic"],
  ["ET", "Tundra"],
  ["EF", "Ice cap"],
];

export const KOPPEN_CLASSES: readonly KoppenInfo[] = KOPPEN_TABLE.map(([code, name], i) => ({
  id: i + 1,
  code,
  name,
}));

const GROUP_LABELS: readonly (readonly [KoppenGroup["letter"], string])[] = [
  ["A", "Tropical"],
  ["B", "Arid"],
  ["C", "Temperate"],
  ["D", "Continental"],
  ["E", "Polar"],
];

export const KOPPEN_GROUPS: readonly KoppenGroup[] = GROUP_LABELS.map(([letter, label]) => ({
  letter,
  label,
  classes: KOPPEN_CLASSES.filter((c) => c.code.startsWith(letter)),
}));

/** Biome names in engine id order, starting at id 1 (`0 = ocean`). */
export const BIOME_NAMES: readonly string[] = [
  "Ice Sheet",
  "Tundra",
  "Boreal Forest",
  "Temperate Rainforest",
  "Temperate Deciduous Forest",
  "Temperate Grassland",
  "Mediterranean",
  "Subtropical Scrub",
  "Savanna",
  "Tropical Seasonal Forest",
  "Tropical Rainforest",
  "Hot Desert",
  "Cold Desert",
  "Alpine",
];

export function koppenById(id: number): KoppenInfo | null {
  return KOPPEN_CLASSES[id - 1] ?? null;
}

/** Looks up an engine code such as `BWH`; returns `null` for `OCEAN` or unknown codes. */
export function koppenByCode(code: string): KoppenInfo | null {
  const upper = code.toUpperCase();
  return KOPPEN_CLASSES.find((c) => c.code.toUpperCase() === upper) ?? null;
}

export function biomeNameById(id: number): string | null {
  return id === 0 ? "Ocean" : (BIOME_NAMES[id - 1] ?? null);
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
