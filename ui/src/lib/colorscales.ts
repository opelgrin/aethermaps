import type { LayerId } from "../bridge";
import {
  BIOME_COLORS,
  DISCHARGE_LOG10_MAX,
  DISCHARGE_STOPS,
  KOPPEN_COLORS,
  LAND_ELEVATION_STOPS,
  OCEAN_ELEVATION_STOPS,
  OCEAN_FILL_RGB,
  PEOPLE_STOPS,
  PRECIP_ANNUAL_STOPS,
  PRECIP_MONTHLY_SCALE,
  REALM_CLASS_COLORS,
  RUNOFF_PRECIP_SCALE,
  SEA_ICE_THRESHOLD_C,
  SOIL_MOISTURE_STOPS,
  SST_ICE_RGB,
  SST_STOPS,
  TEMPERATURE_STOPS,
  ZONE_COLORS,
  type Rgb,
  type Stop,
} from "./palette.generated";

// All colour data comes from `palette.generated.ts`, emitted from the engine's
// `crates/engine/src/palette.rs`. Only the sampling logic lives here.
export type { Rgb };

/** CSS notation of a colour. */
export function cssRgb(rgb: Rgb): string {
  return `rgb(${rgb.join(" ")})`;
}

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
    return OCEAN_FILL_RGB;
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
        ? sampleRamp(OCEAN_ELEVATION_STOPS, value)
        : sampleRamp(LAND_ELEVATION_STOPS, value);
    case "biome":
      return BIOME_COLORS[value] ?? OCEAN_FILL_RGB;
    case "koppen":
      return KOPPEN_COLORS[value] ?? OCEAN_FILL_RGB;
    case "zone":
      return ZONE_COLORS[value] ?? OCEAN_FILL_RGB;
    case "realms":
      return REALM_CLASS_COLORS[value] ?? OCEAN_FILL_RGB;
    case "population":
      return sampleRamp(PEOPLE_STOPS, value);
    case "temperature":
      return sampleRamp(TEMPERATURE_STOPS, value);
    case "precipitation":
      return sampleRamp(PRECIP_ANNUAL_STOPS, isMonthly ? value * PRECIP_MONTHLY_SCALE : value);
    case "soil_moisture":
      return sampleRamp(SOIL_MOISTURE_STOPS, Math.max(0, Math.min(1, value)));
    case "runoff":
      return sampleRamp(PRECIP_ANNUAL_STOPS, value * RUNOFF_PRECIP_SCALE);
    case "discharge": {
      const logNorm = value > 1 ? Math.min(1, Math.log10(value) / DISCHARGE_LOG10_MAX) : 0;
      return sampleRamp(DISCHARGE_STOPS, logNorm);
    }
    case "sst":
      return value <= SEA_ICE_THRESHOLD_C
        ? SST_ICE_RGB
        : sampleRamp(SST_STOPS, value);
    default:
      return sampleRamp(TEMPERATURE_STOPS, value);
  }
}
