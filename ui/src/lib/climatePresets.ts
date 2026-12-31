import { DEFAULT_PLANET_PARAMS, PLANET_PARAM_BOUNDS } from "../bridge";
import type { PlanetParams } from "../bridge";
import { formatElevation, formatTempDelta, type UnitSystem } from "./units";

export interface ClimatePreset {
  id: string;
  label: string;
  params: PlanetParams;
  /** Text shown after the temperature offset. */
  detail: (params: PlanetParams, unitSystem: UnitSystem) => string;
}

function formatMoisture(factor: number): string {
  const fixed = factor.toFixed(2);
  return `${fixed.endsWith("0") ? fixed.slice(0, -1) : fixed}× moisture`;
}

function seaAndMoistureDetail(params: PlanetParams, unitSystem: UnitSystem): string {
  const sea = formatElevation(params.sea_level_offset_m, unitSystem, { signed: true });
  return `${sea} sea · ${formatMoisture(params.moisture_factor)}`;
}

function tiltAndMoistureDetail(params: PlanetParams): string {
  const tilt = Number.isInteger(params.axial_tilt_deg)
    ? String(params.axial_tilt_deg)
    : params.axial_tilt_deg.toFixed(1);
  return `${tilt}° tilt · ${formatMoisture(params.moisture_factor)}`;
}

export const CLIMATE_PRESETS: readonly ClimatePreset[] = [
  {
    id: "earth",
    label: "Earth-like",
    params: DEFAULT_PLANET_PARAMS,
    detail: tiltAndMoistureDetail,
  },
  {
    id: "ice_age",
    label: "Ice Age",
    params: {
      global_temp_offset_c: -5.0,
      axial_tilt_deg: 22.5,
      sea_level_offset_m: -100.0,
      moisture_factor: 0.85,
    },
    detail: seaAndMoistureDetail,
  },
  {
    id: "greenhouse",
    label: "Greenhouse",
    params: {
      ...DEFAULT_PLANET_PARAMS,
      global_temp_offset_c: 4.5,
      sea_level_offset_m: 65.0,
      moisture_factor: 1.25,
    },
    detail: seaAndMoistureDetail,
  },
  {
    id: "high_tilt",
    label: "High Seasonality",
    params: {
      ...DEFAULT_PLANET_PARAMS,
      axial_tilt_deg: PLANET_PARAM_BOUNDS.axial_tilt_deg.max,
    },
    detail: tiltAndMoistureDetail,
  },
];

export function formatClimatePresetDesc(preset: ClimatePreset, unitSystem: UnitSystem): string {
  const offsetC = preset.params.global_temp_offset_c;
  const temp = formatTempDelta(offsetC, unitSystem, {
    decimals: Number.isInteger(offsetC) ? 0 : 1,
    signed: offsetC !== 0,
  });
  return `${temp} · ${preset.detail(preset.params, unitSystem)}`;
}

const MATCH_EPS = 1e-4;

export function matchingClimatePreset(params: PlanetParams): string | null {
  for (const preset of CLIMATE_PRESETS) {
    const p = preset.params;
    if (
      Math.abs(params.global_temp_offset_c - p.global_temp_offset_c) < MATCH_EPS &&
      Math.abs(params.axial_tilt_deg - p.axial_tilt_deg) < MATCH_EPS &&
      Math.abs(params.sea_level_offset_m - p.sea_level_offset_m) < MATCH_EPS &&
      Math.abs(params.moisture_factor - p.moisture_factor) < MATCH_EPS
    ) {
      return preset.id;
    }
  }
  return null;
}
