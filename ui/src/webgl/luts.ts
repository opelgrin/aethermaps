import type { LayerId } from "../bridge";
import { colorForValue } from "../lib/colorscales";
import { DISCHARGE_LOG10_MAX, SEA_ICE_THRESHOLD_C } from "../lib/palette.generated";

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
    return {
      mode: 0,
      minVal: -6000,
      maxVal: 6500,
      logScale: false,
      maskOcean: false,
      maskLand: false,
      seaIceHighlight: false,
      lutRgba,
      legendMinLabel: "-6000 m",
      legendMaxLabel: "+6500 m",
    };
  }

  if (layer === "biome" || layer === "koppen" || layer === "zone") {
    for (let id = 0; id < LUT_WIDTH; id++) {
      const rgb = colorForValue(layer, id, false);
      writeLutTexel(lutRgba, id, rgb);
    }
    return {
      mode: 2,
      minVal: 0,
      maxVal: 255,
      logScale: false,
      maskOcean: true,
      maskLand: false,
      seaIceHighlight: false,
      lutRgba,
      legendMinLabel:
        layer === "biome"
          ? "14 Biomes"
          : layer === "zone"
            ? "14 Climate Zones"
            : "30 Köppen Classes",
      legendMaxLabel: "Categorical",
    };
  }

  let minVal = -45;
  let maxVal = 42;
  let logScale = false;
  let maskOcean = false;
  let maskLand = false;
  let seaIceHighlight = false;
  let legendMinLabel = "-45 °C";
  let legendMaxLabel = "+42 °C";

  switch (layer) {
    case "temperature":
      minVal = -45;
      maxVal = 42;
      legendMinLabel = "-45 °C";
      legendMaxLabel = "+42 °C";
      break;
    case "precipitation":
      minVal = 0;
      maxVal = isMonthly ? 300 : 3600;
      legendMinLabel = "0 mm";
      legendMaxLabel = isMonthly ? "300+ mm/mo" : "3600+ mm/yr";
      break;
    case "soil_moisture":
      minVal = 0;
      maxVal = 1;
      maskOcean = true;
      legendMinLabel = "0% (Arid)";
      legendMaxLabel = "100% (Wet)";
      break;
    case "runoff":
      minVal = 0;
      maxVal = 2400;
      maskOcean = true;
      legendMinLabel = "0 mm/yr";
      legendMaxLabel = "2400+ mm/yr";
      break;
    case "discharge":
      minVal = 0;
      maxVal = DISCHARGE_LOG10_MAX; // log10(m^3/s)
      logScale = true;
      maskOcean = true;
      legendMinLabel = "1 m³/s";
      legendMaxLabel = "10⁵ m³/s";
      break;
    case "sst":
      minVal = SEA_ICE_THRESHOLD_C;
      maxVal = 32;
      maskLand = true;
      seaIceHighlight = true;
      legendMinLabel = `${SEA_ICE_THRESHOLD_C} °C (Ice)`;
      legendMaxLabel = "+32 °C";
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
    legendMinLabel,
    legendMaxLabel,
  };
}

function writeLutTexel(out: Uint8Array, index: number, rgb: readonly [number, number, number]): void {
  const o = index * 4;
  out[o] = rgb[0];
  out[o + 1] = rgb[1];
  out[o + 2] = rgb[2];
  out[o + 3] = 255;
}
