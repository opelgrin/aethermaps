import { TECTONIC_ARCHETYPES } from "../../bridge";
import type { TectonicArchetype, TectonicParams } from "../../bridge";

export const ARCHETYPE_INFO: readonly { id: TectonicArchetype; label: string; desc: string }[] = [
  { id: "earth_like", label: "Earth-like", desc: "Separate continents, a few of them colliding" },
  { id: "assembled", label: "Assembled", desc: "One supercontinent with worn inner ranges" },
  { id: "breaking_up", label: "Breaking Up", desc: "Young, narrow seas between matching coasts" },
  { id: "dispersed", label: "Dispersed", desc: "Continents far apart, without collisions" },
  { id: "colliding", label: "Colliding", desc: "Continents meeting in high ranges and plateaus" },
  { id: "oceanic", label: "Oceanic", desc: "Small lands, island arcs and volcanic chains" },
];

/** Applies an archetype but keeps the user's seeds and globe orientation. */
export function applyArchetype(id: TectonicArchetype, current: TectonicParams): TectonicParams {
  return {
    ...current,
    ...TECTONIC_ARCHETYPES[id],
    globe_tilt_deg: current.globe_tilt_deg,
    globe_tilt_lon_deg: current.globe_tilt_lon_deg,
  };
}

export const INITIAL_TECTONIC_PARAMS: TectonicParams = {
  ...TECTONIC_ARCHETYPES.earth_like,
  layout_seed: 1,
  detail_seed: 1,
};

/** Seeds are `u64` in the engine but travel as JSON numbers. */
export function parseSeed(text: string): number | null {
  const seed = /^\d+$/.test(text.trim()) ? Number(text.trim()) : Number.NaN;
  return Number.isSafeInteger(seed) ? seed : null;
}

export function randomSeed(): number {
  return Math.floor(Math.random() * 999_999) + 1;
}

export function labelActivity(v: number): string {
  if (v < 0.2) return "Sluggish";
  if (v < 0.4) return "Calm";
  if (v < 0.65) return "Earth-like";
  if (v < 0.85) return "Lively";
  return "Vigorous";
}

export interface TectonicForm {
  archetype: TectonicArchetype;
  /** Seeds here are ignored in favour of the text fields below. */
  params: TectonicParams;
  layoutSeedText: string;
  detailSeedText: string;
}

/** Generator parameters for the form, or `null` while a seed is not a valid number. */
export function tectonicParamsOf(form: TectonicForm): TectonicParams | null {
  const layout_seed = parseSeed(form.layoutSeedText);
  const detail_seed = parseSeed(form.detailSeedText);
  if (layout_seed === null || detail_seed === null) return null;
  return { ...form.params, layout_seed, detail_seed };
}
