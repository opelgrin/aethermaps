import type { LayoutPreview } from "../../bridge";
import { sampleRamp } from "../../lib/colorscales";
import {
  BOUNDARY_COLORS,
  LAYOUT_COAST_BLEND,
  OCEAN_TINT_STOPS,
  PLATE_COLORS,
  PLATE_SEA_BLEND,
  PLATE_SEA_RGB,
  PROVINCE_COLORS,
  type Rgb,
} from "../../lib/palette.generated";

export type ClassView = "provinces" | "plates";

const NO_COLOR: Rgb = [0, 0, 0];
const COAST_KEEP = 1 - LAYOUT_COAST_BLEND;
const PLATE_SEA_R = PLATE_SEA_RGB[0];
const PLATE_SEA_G = PLATE_SEA_RGB[1];
const PLATE_SEA_B = PLATE_SEA_RGB[2];

/** Colours of a layout seen as provinces or plates, as RGBA bytes. */
export function classViewPixels(
  layout: LayoutPreview,
  view: ClassView,
  seaLevelOffsetM: number,
): Uint8ClampedArray<ArrayBuffer> {
  const { width, height, elevation, province, plate, boundary } = layout;
  const total = width * height;
  const out = new Uint8ClampedArray(total * 4);
  const plateCount = PLATE_COLORS.length;

  for (let i = 0; i < total; i++) {
    const elev = elevation[i] ?? 0;
    const land = elev >= seaLevelOffsetM;
    let r: number;
    let g: number;
    let b: number;

    if (view === "plates") {
      const hue = PLATE_COLORS[(plate[i] ?? 0) % plateCount] ?? NO_COLOR;
      if (land) {
        r = hue[0];
        g = hue[1];
        b = hue[2];
      } else {
        r = hue[0] + (PLATE_SEA_R - hue[0]) * PLATE_SEA_BLEND;
        g = hue[1] + (PLATE_SEA_G - hue[1]) * PLATE_SEA_BLEND;
        b = hue[2] + (PLATE_SEA_B - hue[2]) * PLATE_SEA_BLEND;
      }
    } else {
      const rgb = land
        ? (PROVINCE_COLORS[province[i] ?? 0] ?? NO_COLOR)
        : sampleRamp(OCEAN_TINT_STOPS, elev - seaLevelOffsetM);
      r = rgb[0];
      g = rgb[1];
      b = rgb[2];
    }

    const kind = boundary[i] ?? 0;
    if (view === "plates" && kind > 0) {
      const bc = BOUNDARY_COLORS[kind - 1];
      if (bc) {
        r = bc[0];
        g = bc[1];
        b = bc[2];
      }
    } else if (land) {
      const x = i % width;
      const rowStart = i - x;
      const west = rowStart + (x === 0 ? width - 1 : x - 1);
      const east = rowStart + (x + 1 === width ? 0 : x + 1);
      const south = i + width < total ? i + width : i;
      const north = i >= width ? i - width : i;
      if (
        (elevation[west] ?? 0) < seaLevelOffsetM ||
        (elevation[east] ?? 0) < seaLevelOffsetM ||
        (elevation[north] ?? 0) < seaLevelOffsetM ||
        (elevation[south] ?? 0) < seaLevelOffsetM
      ) {
        r *= COAST_KEEP;
        g *= COAST_KEEP;
        b *= COAST_KEEP;
      }
    }

    const px = i * 4;
    out[px] = r;
    out[px + 1] = g;
    out[px + 2] = b;
    out[px + 3] = 255;
  }
  return out;
}

const OCEAN_FLOOR_ID = 0;

/** Ids of the continental provinces that appear on land, most common first. */
export function provincesOnLand(layout: LayoutPreview, seaLevelOffsetM: number): number[] {
  const counts = new Map<number, number>();
  layout.province.forEach((id, i) => {
    if (id !== OCEAN_FLOOR_ID && (layout.elevation[i] ?? 0) >= seaLevelOffsetM) {
      counts.set(id, (counts.get(id) ?? 0) + 1);
    }
  });
  return [...counts].sort((a, b) => b[1] - a[1]).map(([id]) => id);
}
