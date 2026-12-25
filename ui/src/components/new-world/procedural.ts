import { DEFAULT_CUSTOM_TERRAIN_PARAMS } from "../../bridge";
import type { CustomTerrainParams, NewWorldTerrain } from "../../bridge";

export type ProceduralArchetype =
  | "procedural"
  | "cordillera"
  | "supercontinent"
  | "archipelago"
  | "custom";

export interface ProceduralForm {
  archetype: ProceduralArchetype;
  seedText: string;
  custom: CustomTerrainParams;
}

export const INITIAL_PROCEDURAL_FORM: ProceduralForm = {
  archetype: "procedural",
  seedText: "42001",
  custom: DEFAULT_CUSTOM_TERRAIN_PARAMS,
};

/** Terrain source for a procedural-tab selection; shared so the preview matches the created world. */
export function terrainForArchetype(
  archetype: ProceduralArchetype,
  seed: number,
  custom: CustomTerrainParams,
  name: string,
): NewWorldTerrain {
  if (archetype === "custom") return { mode: "procedural", name, seed, custom };
  if (archetype === "procedural") return { mode: "procedural", name, seed };
  return { mode: "synthetic", preset: archetype, name, seed };
}
