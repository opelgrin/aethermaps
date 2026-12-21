import type { LayerId } from "../bridge";
import { colorForValue } from "../lib/colorscales";
import { DISCHARGE_LOG10_MAX, SEA_ICE_THRESHOLD_C } from "../lib/palette.generated";
import {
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
  legendMinLabel: string;
  legendMaxLabel: string;
}

/** Formats the legend endpoint labels for `layer` without rebuilding the WebGL LUT texture. */
export function getLayerLegendLabels(
  layer: LayerId,
  isMonthly: boolean,
  unitSystem: UnitSystem = "metric",
): { minLabel: string; maxLabel: string } {
  switch (layer) {
    case "elevation":
      return {
        minLabel: formatElevation(-6000, unitSystem),
        maxLabel: formatElevation(6500, unitSystem, { signed: true }),
      };
    case "biome":
      return { minLabel: "14 Biomes", maxLabel: "Categorical" };
    case "zone":
      return { minLabel: "14 Climate Zones", maxLabel: "Categorical" };
    case "koppen":
      return { minLabel: "30 Köppen Classes", maxLabel: "Categorical" };
    case "temperature":
      return {
        minLabel: formatTemp(-45, unitSystem, { decimals: 0 }),
        maxLabel: formatTemp(42, unitSystem, { decimals: 0, signed: true }),
      };
    case "precipitation":
      return {
        minLabel: formatPrecip(0, unitSystem, { decimals: 0 }),
        maxLabel: isMonthly
          ? formatPrecip(300, unitSystem, { suffix: "/mo", decimals: 0, plus: true })
          : formatPrecip(3600, unitSystem, { suffix: "/yr", decimals: 0, plus: true }),
      };
    case "soil_moisture":
      return { minLabel: "0% (Arid)", maxLabel: "100% (Wet)" };
    case "runoff":
      return {
        minLabel: formatPrecip(0, unitSystem, { suffix: "/yr", decimals: 0 }),
        maxLabel: formatPrecip(2400, unitSystem, { suffix: "/yr", decimals: 0, plus: true }),
      };
    case "discharge":
      if (unitSystem === "imperial") {
        return {
          minLabel: `${Math.round(m3psToCfs(1))} ft³/s`,
          maxLabel: `${(m3psToCfs(1e5) / 1e6).toFixed(1)}M ft³/s`,
        };
      }
      return { minLabel: "1 m³/s", maxLabel: "10⁵ m³/s" };
    case "sst":
      return {
        minLabel: `${formatTemp(SEA_ICE_THRESHOLD_C, unitSystem, { decimals: 0 })} (Ice)`,
        maxLabel: formatTemp(32, unitSystem, { decimals: 0, signed: true }),
      };
    default:
      return {
        minLabel: formatTemp(-45, unitSystem, { decimals: 0 }),
        maxLabel: formatTemp(42, unitSystem, { decimals: 0, signed: true }),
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

  if (layer === "elevation") {
    for (let i = 0; i < 128; i++) {
      const t = i / 127;
      const elev = -6000 + t * 5999.9;
      const rgb = colorForValue("elevation", elev, false);
      writeLutTexel(lutRgba, i, rgb);
    }
    for (let i = 0; i < 128; i++) {
      const t = i / 127;
      const elev = t * 6500;
      const rgb = colorForValue("elevation", elev, false);
      writeLutTexel(lutRgba, 128 + i, rgb);
    }
    const labels = getLayerLegendLabels("elevation", false, "metric");
    return {
      mode: 0,
      minVal: -6000,
      maxVal: 6500,
      logScale: false,
      maskOcean: false,
      maskLand: false,
      seaIceHighlight: false,
      lutRgba,
      legendMinLabel: labels.minLabel,
      legendMaxLabel: labels.maxLabel,
    };
  }

  if (layer === "biome" || layer === "koppen" || layer === "zone") {
    for (let id = 0; id < LUT_WIDTH; id++) {
      const rgb = colorForValue(layer, id, false);
      writeLutTexel(lutRgba, id, rgb);
    }
    const labels = getLayerLegendLabels(layer, false, "metric");
    return {
      mode: 2,
      minVal: 0,
      maxVal: 255,
      logScale: false,
      maskOcean: true,
      maskLand: false,
      seaIceHighlight: false,
      lutRgba,
      legendMinLabel: labels.minLabel,
      legendMaxLabel: labels.maxLabel,
    };
  }

  const labels = getLayerLegendLabels(layer, isMonthly, "metric");
  let minVal = -45;
  let maxVal = 42;
  let logScale = false;
  let maskOcean = false;
  let maskLand = false;
  let seaIceHighlight = false;

  switch (layer) {
    case "temperature":
      minVal = -45;
      maxVal = 42;
      break;
    case "precipitation":
      minVal = 0;
      maxVal = isMonthly ? 300 : 3600;
      break;
    case "soil_moisture":
      minVal = 0;
      maxVal = 1;
      maskOcean = true;
      break;
    case "runoff":
      minVal = 0;
      maxVal = 2400;
      maskOcean = true;
      break;
    case "discharge":
      minVal = 0;
      maxVal = DISCHARGE_LOG10_MAX; // log10(m^3/s)
      logScale = true;
      maskOcean = true;
      break;
    case "sst":
      minVal = SEA_ICE_THRESHOLD_C;
      maxVal = 32;
      maskLand = true;
      seaIceHighlight = true;
      break;
    default:
      minVal = -45;
      maxVal = 42;
      break;
  }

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
    legendMinLabel: labels.minLabel,
    legendMaxLabel: labels.maxLabel,
  };
}

function writeLutTexel(out: Uint8Array, index: number, rgb: readonly [number, number, number]): void {
  const o = index * 4;
  out[o] = rgb[0];
  out[o + 1] = rgb[1];
  out[o + 2] = rgb[2];
  out[o + 3] = 255;
}
