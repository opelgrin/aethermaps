import type { PlatePreview } from "../bridge";
import { PLATE_SEGMENT_CLASSES, PLATE_SEGMENT_FLOATS } from "../bridge";
import { boundarySetting, plateColor, type PlatePair } from "../lib/plates";
import {
  BOUNDARY_COLORS,
  PLATE_SEA_RGB,
  PLATE_SELECTED_BLEND,
  type Rgb,
} from "../lib/palette.generated";
import { LUT_WIDTH, type LayerShaderParams } from "./luts";
import { computePerpDeg, OVERLAY_VERTEX_STRIDE, writeQuad } from "./streamlines";

type Rgba = readonly [number, number, number, number];

/** Half widths of boundary lines at zoom 1 (`deg`): the line, and the dark edge around it. */
const LINE_DEG = 0.26;
const EDGE_DEG = 0.46;
/** How much wider the selected boundary is drawn. */
const SELECTED_SCALE = 2;
const WHITE = 255;

/** Class ids of a plate raster for the shader, which reserves 0 for "no class". */
export function plateClassIds(plate: Uint8Array): Uint8Array {
  return plate.map((id) => id + 1);
}

/** Shader parameters that colour the raster of `plateClassIds`. */
export function buildPlateLut(selectedPlate: number | null): LayerShaderParams {
  const lutRgba = new Uint8Array(LUT_WIDTH * 4);
  for (let index = 1; index < LUT_WIDTH; index++) {
    const plate = index - 1;
    const white = plate === selectedPlate ? PLATE_SELECTED_BLEND : 0;
    const rgb = plateColor(plate).map((c) => Math.round(c + (WHITE - c) * white));
    lutRgba.set([...rgb, WHITE], index * 4);
  }
  return {
    mode: 2,
    minVal: 0,
    maxVal: LUT_WIDTH - 1,
    logScale: false,
    maskOcean: false,
    maskLand: false,
    seaIceHighlight: false,
    lutRgba,
  };
}

function opaque(rgb: Rgb): Rgba {
  return [rgb[0] / WHITE, rgb[1] / WHITE, rgb[2] / WHITE, 1];
}

/** Lines along all plate boundaries, coloured by motion, as vertices for the overlay shader. */
export function buildBoundaryGeometry(
  preview: PlatePreview,
  selected: PlatePair | null,
): Float32Array {
  const { segments, segmentClasses } = preview;
  const count = segments.length / PLATE_SEGMENT_FLOATS;
  const out = new Float32Array(2 * count * 6 * OVERLAY_VERTEX_STRIDE);
  const edge = opaque(PLATE_SEA_RGB);
  const colors = BOUNDARY_COLORS.map(opaque);
  let cursor = 0;

  // All edges lie below all lines, so that pieces join without dark gaps.
  for (const halfWidthDeg of [EDGE_DEG, LINE_DEG]) {
    for (let i = 0; i < count; i++) {
      const at = i * PLATE_SEGMENT_FLOATS;
      const [latA = 0, lonA = 0, latB = 0, rawLonB = 0] = segments.subarray(at, at + 4);
      const lonB = rawLonB - 360 * Math.round((rawLonB - lonA) / 360);
      const cosLat = Math.max(Math.cos((((latA + latB) / 2) * Math.PI) / 180), 0.05);
      const [east, north] = [(lonB - lonA) * cosLat, latB - latA];
      const length = Math.hypot(east, north);
      if (length === 0) continue;

      const [setting = 0, lower = 0, upper = 0] = segmentClasses.subarray(
        i * PLATE_SEGMENT_CLASSES,
        (i + 1) * PLATE_SEGMENT_CLASSES,
      );
      const isSelected =
        selected !== null &&
        Math.min(lower, upper) === Math.min(...selected) &&
        Math.max(lower, upper) === Math.max(...selected);
      const color =
        halfWidthDeg === EDGE_DEG ? edge : (colors[boundarySetting(setting).kind - 1] ?? edge);
      const width = halfWidthDeg * (isSelected ? SELECTED_SCALE : 1);
      const perp = (lat: number) =>
        computePerpDeg(east / length, north / length, lat).map((v) => v * width);
      const [ax = 0, ay = 0] = perp(latA);
      const [bx = 0, by = 0] = perp(latB);
      cursor = writeQuad(out, cursor, lonA, latA, ax, ay, color, lonB, latB, bx, by, color);
    }
  }
  return out.subarray(0, cursor);
}
