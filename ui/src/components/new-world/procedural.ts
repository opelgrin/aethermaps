import { DEFAULT_CUSTOM_TERRAIN_PARAMS } from "../../bridge";
import type { CustomTerrainParams } from "../../bridge";

/** Controls of the simple noise generator. */
export interface ProceduralForm {
  seedText: string;
  custom: CustomTerrainParams;
}

export const INITIAL_PROCEDURAL_FORM: ProceduralForm = {
  seedText: "42001",
  custom: DEFAULT_CUSTOM_TERRAIN_PARAMS,
};
