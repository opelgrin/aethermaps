import type { LayerId } from "../bridge";

export type Rgb = readonly [number, number, number];
type Stop = readonly [number, Rgb];

const OCEAN_ELEV_STOPS: readonly Stop[] = [
  [-6000, [10, 26, 58]],
  [-3500, [18, 52, 102]],
  [-1500, [32, 92, 148]],
  [-250, [68, 144, 188]],
  [0, [122, 192, 214]],
];

const LAND_ELEV_STOPS: readonly Stop[] = [
  [0, [64, 128, 72]],
  [350, [120, 166, 92]],
  [1000, [196, 188, 118]],
  [2000, [178, 134, 86]],
  [3400, [138, 96, 72]],
  [4800, [168, 164, 166]],
  [6500, [246, 248, 252]],
];

const TEMP_STOPS: readonly Stop[] = [
  [-45, [58, 28, 108]],
  [-25, [44, 62, 166]],
  [-10, [46, 128, 210]],
  [0, [142, 216, 236]],
  [8, [74, 186, 142]],
  [16, [172, 212, 92]],
  [24, [244, 178, 56]],
  [33, [222, 76, 42]],
  [42, [132, 18, 42]],
];

const PRECIP_ANNUAL_STOPS: readonly Stop[] = [
  [0, [192, 128, 74]],
  [150, [216, 178, 106]],
  [350, [212, 212, 126]],
  [650, [132, 198, 124]],
  [1100, [52, 172, 148]],
  [1800, [36, 122, 188]],
  [2600, [38, 68, 166]],
  [3600, [72, 34, 134]],
];

const SST_STOPS: readonly Stop[] = [
  [-1.75, [34, 44, 118]],
  [3, [28, 88, 168]],
  [9, [36, 152, 188]],
  [15, [74, 192, 146]],
  [20, [196, 216, 88]],
  [25, [242, 156, 52]],
  [29, [218, 66, 42]],
  [32, [138, 18, 42]],
];

const SOIL_STOPS: readonly Stop[] = [
  [0, [178, 122, 72]],
  [0.25, [206, 184, 104]],
  [0.55, [118, 182, 112]],
  [0.8, [44, 150, 142]],
  [1.0, [28, 88, 152]],
];

const DISCHARGE_STOPS: readonly Stop[] = [
  [0, [28, 40, 56]],
  [0.25, [48, 108, 162]],
  [0.55, [62, 174, 224]],
  [0.85, [154, 228, 250]],
  [1.0, [240, 252, 255]],
];

const OCEAN_FILL: Rgb = [22, 34, 52];

const BIOME_PALETTE: readonly Rgb[] = [
  OCEAN_FILL, // 0 OCEAN
  [236, 242, 248], // 1 ICE_SHEET
  [164, 174, 166], // 2 TUNDRA
  [52, 102, 86], // 3 BOREAL_FOREST
  [18, 128, 92], // 4 TEMPERATE_RAINFOREST
  [86, 166, 78], // 5 TEMPERATE_DECIDUOUS_FOREST
  [194, 204, 110], // 6 TEMPERATE_GRASSLAND
  [178, 168, 72], // 7 MEDITERRANEAN
  [212, 166, 86], // 8 SUBTROPICAL_SCRUB
  [156, 186, 76], // 9 SAVANNA
  [56, 152, 68], // 10 TROPICAL_SEASONAL_FOREST
  [14, 112, 48], // 11 TROPICAL_RAINFOREST
  [228, 176, 108], // 12 HOT_DESERT
  [196, 168, 138], // 13 COLD_DESERT
  [142, 136, 148], // 14 ALPINE
];

const KOPPEN_PALETTE: readonly Rgb[] = [
  OCEAN_FILL, // 0 OCEAN
  [0, 0, 255], // 1 Af
  [0, 120, 255], // 2 Am
  [70, 170, 250], // 3 Aw
  [255, 0, 0], // 4 BWh
  [255, 150, 150], // 5 BWk
  [245, 165, 0], // 6 BSh
  [255, 220, 100], // 7 BSk
  [255, 255, 0], // 8 Csa
  [200, 200, 0], // 9 Csb
  [150, 150, 0], // 10 Csc
  [150, 255, 150], // 11 Cwa
  [100, 200, 100], // 12 Cwb
  [50, 150, 50], // 13 Cwc
  [200, 255, 80], // 14 Cfa
  [100, 255, 80], // 15 Cfb
  [50, 200, 0], // 16 Cfc
  [255, 0, 255], // 17 Dsa
  [200, 0, 200], // 18 Dsb
  [150, 50, 150], // 19 Dsc
  [150, 100, 150], // 20 Dsd
  [170, 175, 255], // 21 Dwa
  [90, 120, 220], // 22 Dwb
  [75, 80, 180], // 23 Dwc
  [50, 0, 135], // 24 Dwd
  [0, 255, 255], // 25 Dfa
  [55, 200, 255], // 26 Dfb
  [0, 125, 125], // 27 Dfc
  [0, 70, 95], // 28 Dfd
  [178, 178, 178], // 29 ET
  [104, 104, 104], // 30 EF
];

export const MONTH_LABELS = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
] as const;

export function sampleRamp(stops: readonly Stop[], value: number): Rgb {
  const first = stops[0];
  const last = stops[stops.length - 1];
  if (!first || !last) {
    return OCEAN_FILL;
  }
  if (value <= first[0]) {
    return first[1];
  }
  if (value >= last[0]) {
    return last[1];
  }
  for (let i = 0; i < stops.length - 1; i++) {
    const a = stops[i];
    const b = stops[i + 1];
    if (a && b && value >= a[0] && value <= b[0]) {
      const span = b[0] - a[0];
      const t = span > 0 ? (value - a[0]) / span : 0;
      return [
        Math.round(a[1][0] + (b[1][0] - a[1][0]) * t),
        Math.round(a[1][1] + (b[1][1] - a[1][1]) * t),
        Math.round(a[1][2] + (b[1][2] - a[1][2]) * t),
      ];
    }
  }
  return last[1];
}

export function colorForValue(
  layer: LayerId,
  value: number,
  isMonthly: boolean,
): Rgb {
  switch (layer) {
    case "elevation":
      return value < 0
        ? sampleRamp(OCEAN_ELEV_STOPS, value)
        : sampleRamp(LAND_ELEV_STOPS, value);
    case "biome":
      return BIOME_PALETTE[value] ?? OCEAN_FILL;
    case "koppen":
      return KOPPEN_PALETTE[value] ?? OCEAN_FILL;
    case "temperature":
      return sampleRamp(TEMP_STOPS, value);
    case "precipitation":
      return sampleRamp(PRECIP_ANNUAL_STOPS, isMonthly ? value * 12 : value);
    case "soil_moisture":
      return sampleRamp(SOIL_STOPS, Math.max(0, Math.min(1, value)));
    case "runoff":
      return sampleRamp(PRECIP_ANNUAL_STOPS, value * 1.5);
    case "discharge": {
      const logNorm = value > 1 ? Math.min(1, Math.log10(value) / 5.2) : 0;
      return sampleRamp(DISCHARGE_STOPS, logNorm);
    }
    case "sst":
      return value <= -1.75 ? [216, 236, 250] : sampleRamp(SST_STOPS, value);
    default:
      return sampleRamp(TEMP_STOPS, value);
  }
}

/**
 * Universal AetherMaps grid orientation:
 * y = 0 is North (+90°), y = height - 1 is South (-90°),
 * x = 0 is West (-180°), x = width - 1 is East (+180°).
 */
export function cellToLatLon(
  x: number,
  y: number,
  width: number,
  height: number,
): { lat: number; lon: number } {
  const lat = 90.0 - ((y + 0.5) * 180.0) / height;
  const lon = -180.0 + ((x + 0.5) * 360.0) / width;
  return { lat, lon };
}

export function normalizedUvToLatLon(
  u: number,
  v: number,
): { lat: number; lon: number } {
  const clampedU = Math.max(0, Math.min(1, u));
  const clampedV = Math.max(0, Math.min(1, v));
  return {
    lat: 90.0 - clampedV * 180.0,
    lon: -180.0 + clampedU * 360.0,
  };
}

export function decodeRasterToRgba(
  buffer: ArrayBuffer,
  width: number,
  height: number,
  dtype: "f32" | "u8",
  layer: LayerId,
  isMonthly: boolean,
  elevationBuffer?: ArrayBuffer,
): Uint8ClampedArray {
  const total = width * height;
  const rgba = new Uint8ClampedArray(total * 4);
  const elev =
    elevationBuffer && elevationBuffer.byteLength === total * 4
      ? new Float32Array(elevationBuffer)
      : null;

  if (dtype === "u8") {
    const data = new Uint8Array(buffer);
    for (let i = 0; i < total; i++) {
      const rgb = colorForValue(layer, data[i] ?? 0, isMonthly);
      const o = i * 4;
      rgba[o] = rgb[0];
      rgba[o + 1] = rgb[1];
      rgba[o + 2] = rgb[2];
      rgba[o + 3] = 255;
    }
    return rgba;
  }

  const data = new Float32Array(buffer);
  for (let i = 0; i < total; i++) {
    const val = data[i] ?? 0;
    let rgb = colorForValue(layer, val, isMonthly);
    // Subtle land/ocean distinction for hydrology layers
    if (
      elev &&
      (layer === "soil_moisture" || layer === "runoff" || layer === "discharge") &&
      (elev[i] ?? 0) < 0
    ) {
      rgb = OCEAN_FILL;
    }
    const o = i * 4;
    rgba[o] = rgb[0];
    rgba[o + 1] = rgb[1];
    rgba[o + 2] = rgb[2];
    rgba[o + 3] = 255;
  }
  return rgba;
}
