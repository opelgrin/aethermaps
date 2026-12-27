import { TECTONIC_ARCHETYPES } from "../../bridge";
import type { TectonicArchetype, TectonicControls, TectonicParams } from "../../bridge";
import { parseSeed } from "./seed";

export const ARCHETYPE_INFO: readonly { id: TectonicArchetype; label: string; desc: string }[] = [
  { id: "earth_like", label: "Earth-like", desc: "Separate continents, a few of them colliding" },
  { id: "assembled", label: "Assembled", desc: "One supercontinent with worn inner ranges" },
  { id: "breaking_up", label: "Breaking Up", desc: "Young, narrow seas between matching coasts" },
  { id: "dispersed", label: "Dispersed", desc: "Continents far apart, without collisions" },
  { id: "colliding", label: "Colliding", desc: "Continents meeting in high ranges and plateaus" },
  { id: "oceanic", label: "Oceanic", desc: "Small lands, island arcs and volcanic chains" },
];

/** Controls of an archetype with the user's globe orientation. */
export function applyArchetype(
  id: TectonicArchetype,
  current: TectonicControls,
): TectonicControls {
  return {
    ...TECTONIC_ARCHETYPES[id],
    globe_tilt_deg: current.globe_tilt_deg,
    globe_tilt_lon_deg: current.globe_tilt_lon_deg,
  };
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
  params: TectonicControls;
  seedText: string;
}

export const INITIAL_TECTONIC_FORM: TectonicForm = {
  archetype: "earth_like",
  params: TECTONIC_ARCHETYPES.earth_like,
  seedText: "1",
};

/**
 * Generator parameters for the form, or `null` while the seed is not a valid number. The engine can
 * vary terrain detail apart from the layout; one seed for both keeps the form simple.
 */
export function tectonicParamsOf(form: TectonicForm): TectonicParams | null {
  const seed = parseSeed(form.seedText);
  return seed === null ? null : withSeed(form.params, seed);
}

export function withSeed(controls: TectonicControls, seed: number): TectonicParams {
  return { ...controls, layout_seed: seed, detail_seed: seed };
}
