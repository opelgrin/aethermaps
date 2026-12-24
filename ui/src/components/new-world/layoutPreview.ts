import type { LayoutPreview } from "../../bridge";
import { sampleRamp } from "../../lib/colorscales";
import {
  BOUNDARY_COLORS,
  OCEAN_TINT_STOPS,
  PLATE_COLORS,
  PROVINCE_COLORS,
  type Rgb,
} from "../../lib/palette.generated";

export type ClassView = "provinces" | "plates";

/** Darkens plates under water, so that continents stay readable. */
const SEA_RGB: Rgb = [14, 24, 44];
const SEA_BLEND = 0.55;
const COAST_BLEND = 0.6;
const NO_COLOR: Rgb = [0, 0, 0];

function mix(a: Rgb, b: Rgb, t: number): Rgb {
  return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
}

/** Colours of a layout seen as provinces or plates, as RGBA bytes. */
export function classViewPixels(
  layout: LayoutPreview,
  view: ClassView,
  seaLevelOffsetM: number,
): Uint8ClampedArray<ArrayBuffer> {
  const { width, height, elevation, province, plate, boundary } = layout;
  const out = new Uint8ClampedArray(width * height * 4);
  const isLand = (i: number) => (elevation[i] ?? 0) >= seaLevelOffsetM;

  for (let i = 0; i < width * height; i++) {
    const land = isLand(i);
    let rgb: Rgb;
    if (view === "plates") {
      const hue = PLATE_COLORS[(plate[i] ?? 0) % PLATE_COLORS.length] ?? NO_COLOR;
      rgb = land ? hue : mix(hue, SEA_RGB, SEA_BLEND);
    } else {
      rgb = land
        ? (PROVINCE_COLORS[province[i] ?? 0] ?? NO_COLOR)
        : sampleRamp(OCEAN_TINT_STOPS, (elevation[i] ?? 0) - seaLevelOffsetM);
    }

    const kind = boundary[i] ?? 0;
    if (view === "plates" && kind > 0) {
      rgb = BOUNDARY_COLORS[kind - 1] ?? rgb;
    } else if (land) {
      const x = i % width;
      const west = i - x + ((x + width - 1) % width);
      const east = i - x + ((x + 1) % width);
      const south = i + width < width * height ? i + width : i;
      const north = i >= width ? i - width : i;
      if (![west, east, north, south].every(isLand)) {
        rgb = mix(rgb, NO_COLOR, COAST_BLEND);
      }
    }
    out.set([rgb[0], rgb[1], rgb[2], 255], i * 4);
  }
  return out;
}

/** Ids of the provinces that appear on land, most common first. */
export function provincesOnLand(layout: LayoutPreview, seaLevelOffsetM: number): number[] {
  const counts = new Map<number, number>();
  layout.province.forEach((id, i) => {
    if ((layout.elevation[i] ?? 0) >= seaLevelOffsetM) {
      counts.set(id, (counts.get(id) ?? 0) + 1);
    }
  });
  return [...counts].sort((a, b) => b[1] - a[1]).map(([id]) => id);
}
