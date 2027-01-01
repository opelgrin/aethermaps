import type { LayerId } from "../bridge";
import { colorForValue } from "../lib/colorscales";
import { DISCHARGE_LOG10_MAX, PEOPLE_STOPS, SEA_ICE_THRESHOLD_C } from "../lib/palette.generated";
import {
  dischargeUnit,
  formatDischarge,
  formatDensity,
  formatElevation,
  formatPrecip,
  formatTemp,
  m3psToCfs,
  type UnitSystem,
} from "../lib/units";

export const LUT_WIDTH = 256;

export interface LayerShaderParams {
  /** 0 = elevation split LUT, 1 = continuous f32 LUT, 2 = categorical u8 LUT */
  mode: 0 | 1 | 2;
  minVal: number;
  maxVal: number;
  logScale: boolean;
  /** Mask ocean cells with bathymetry tint instead of data value. */
  maskOcean: boolean;
  /** Mask land cells with neutral landmass shading (used for Ocean SST). */
  maskLand: boolean;
  /** Subtle sea-ice highlight at or below `SEA_ICE_THRESHOLD_C` (SST layer). */
  seaIceHighlight: boolean;
  lutRgba: Uint8Array;
}

/**
 * Value range covered by `layer`'s LUT, shared by the texture builder and the legend labels.
 * Discharge is in `log10(m³/s)`; categorical layers span the `u8` IDs.
 */
function layerRange(layer: LayerId, isMonthly: boolean): { minVal: number; maxVal: number } {
  switch (layer) {
    case "elevation":
      return { minVal: -6000, maxVal: 6500 };
    case "biome":
    case "koppen":
    case "zone":
    case "realms":
      return { minVal: 0, maxVal: 255 };
    case "population":
      return { minVal: 0, maxVal: PEOPLE_STOPS.at(-1)?.[0] ?? 0 };
    case "precipitation":
      return { minVal: 0, maxVal: isMonthly ? 300 : 3600 };
    case "soil_moisture":
      return { minVal: 0, maxVal: 1 };
    case "runoff":
      return { minVal: 0, maxVal: 2400 };
    case "discharge":
      return { minVal: 0, maxVal: DISCHARGE_LOG10_MAX };
    case "sst":
      return { minVal: SEA_ICE_THRESHOLD_C, maxVal: 32 };
    case "temperature":
    default:
      return { minVal: -45, maxVal: 42 };
  }
}

/** Formats the legend endpoint labels for `layer` without rebuilding the WebGL LUT texture. */
export function getLayerLegendLabels(
  layer: LayerId,
  isMonthly: boolean,
  unitSystem: UnitSystem,
): { minLabel: string; maxLabel: string } {
  const { minVal, maxVal } = layerRange(layer, isMonthly);
  switch (layer) {
    case "elevation":
      return {
        minLabel: formatElevation(minVal, unitSystem),
        maxLabel: formatElevation(maxVal, unitSystem, { signed: true }),
      };
    case "biome":
      return { minLabel: "14 Biomes", maxLabel: "Categorical" };
    case "zone":
      return { minLabel: "14 Climate Zones", maxLabel: "Categorical" };
    case "koppen":
      return { minLabel: "30 Köppen Classes", maxLabel: "Categorical" };
    case "realms":
      return { minLabel: "Realms & Vassals", maxLabel: "Categorical" };
    case "population":
      return { minLabel: `${minVal}`, maxLabel: formatDensity(maxVal, 1, unitSystem, { plus: true }) };
    case "precipitation":
    case "runoff": {
      const suffix = layer === "precipitation" && isMonthly ? "/mo" : "/yr";
      return {
        minLabel: formatPrecip(minVal, unitSystem, {
          suffix: layer === "runoff" ? "/yr" : "",
          decimals: 0,
        }),
        maxLabel: formatPrecip(maxVal, unitSystem, { suffix, decimals: 0, plus: true }),
      };
    }
    case "soil_moisture":
      return { minLabel: "0% (Arid)", maxLabel: "100% (Wet)" };
    case "discharge":
      // The top endpoint is the rounded decade, slightly below the LUT's `maxVal`.
      return {
        minLabel: formatDischarge(1, unitSystem),
        maxLabel:
          unitSystem === "imperial"
            ? `${(m3psToCfs(1e5) / 1e6).toFixed(1)}M ${dischargeUnit(unitSystem)}`
            : "10⁵ m³/s",
      };
    case "sst":
      return {
        minLabel: `${formatTemp(minVal, unitSystem, { decimals: 0 })} (Ice)`,
        maxLabel: formatTemp(maxVal, unitSystem, { decimals: 0, signed: true }),
      };
    case "temperature":
    default:
      return {
        minLabel: formatTemp(minVal, unitSystem, { decimals: 0 }),
        maxLabel: formatTemp(maxVal, unitSystem, { decimals: 0, signed: true }),
      };
  }
}

/**
 * Builds a 256×1 RGBA8 LUT texture + shader range metadata for any displayable `LayerId`.
 *
 * Elevation uses a split LUT (`0..127` = bathymetry `[-6000, 0) m`, `128..255` = land
 * `[0, +6500] m`) so sea level `0 m` stays razor-sharp with zero color bleeding across the coast.
 */
export function buildLayerLut(layer: LayerId, isMonthly: boolean): LayerShaderParams {
  const lutRgba = new Uint8Array(LUT_WIDTH * 4);
  const { minVal, maxVal } = layerRange(layer, isMonthly);

  if (layer === "elevation") {
    for (let i = 0; i < 128; i++) {
      const t = i / 127;
      const elev = minVal + t * (-minVal - 0.1);
      const rgb = colorForValue("elevation", elev, false);
      writeLutTexel(lutRgba, i, rgb);
    }
    for (let i = 0; i < 128; i++) {
      const t = i / 127;
      const elev = t * maxVal;
      const rgb = colorForValue("elevation", elev, false);
      writeLutTexel(lutRgba, 128 + i, rgb);
    }
    return {
      mode: 0,
      minVal,
      maxVal,
      logScale: false,
      maskOcean: false,
      maskLand: false,
      seaIceHighlight: false,
      lutRgba,
    };
  }

  if (layer === "biome" || layer === "koppen" || layer === "zone" || layer === "realms") {
    for (let id = 0; id < LUT_WIDTH; id++) {
      const rgb = colorForValue(layer, id, false);
      writeLutTexel(lutRgba, id, rgb);
    }
    return {
      mode: 2,
      minVal,
      maxVal,
      logScale: false,
      maskOcean: true,
      maskLand: false,
      seaIceHighlight: false,
      lutRgba,
    };
  }

  const logScale = layer === "discharge";
  const maskOcean =
    layer === "soil_moisture" ||
    layer === "runoff" ||
    layer === "discharge" ||
    layer === "population";
  const maskLand = layer === "sst";
  const seaIceHighlight = layer === "sst";

  for (let i = 0; i < LUT_WIDTH; i++) {
    const t = i / (LUT_WIDTH - 1);
    const val = logScale
      ? Math.pow(10, minVal + t * (maxVal - minVal))
      : minVal + t * (maxVal - minVal);
    const rgb = colorForValue(layer, val, isMonthly);
    writeLutTexel(lutRgba, i, rgb);
  }

  return {
    mode: 1,
    minVal,
    maxVal,
    logScale,
    maskOcean,
    maskLand,
    seaIceHighlight,
    lutRgba,
  };
}

function writeLutTexel(out: Uint8Array, index: number, rgb: readonly [number, number, number]): void {
  const o = index * 4;
  out[o] = rgb[0];
  out[o + 1] = rgb[1];
  out[o + 2] = rgb[2];
  out[o + 3] = 255;
}
