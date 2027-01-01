import {
  CITY_RGB,
  MAIN_ROAD_RGB,
  REALM_BORDER_RGB,
  RIVER_ROUTE_RGB,
  ROAD_RGB,
  SEA_ROUTE_RGB,
  SELECTION_HALO_RGB,
  SELECTION_RGB,
  type Rgb,
} from "../lib/palette.generated";
import { closeness, detail, share } from "./zoomScale";

/** Kinds of lines on a political map, in drawing order; the position is the id in the mesh. */
export const LINE_KINDS = [
  "province",
  "realm",
  "sovereign",
  "sea_minor",
  "sea",
  "sea_main",
  "river_minor",
  "river",
  "river_main",
  "track",
  "road",
  "main_road",
  "selection_halo",
  "selection",
] as const;
export type LineKind = (typeof LINE_KINDS)[number];

export interface LineStyle {
  rgb: Rgb;
  alpha: number;
  widthPx: number;
  /** Length of one dash and the gap behind it; `0` for solid lines. */
  dashPx: number;
  /** Edge on both sides, which sets a line apart from ground of a similar colour. */
  edge?: { rgb: Rgb; alpha: number; widthPx: number };
}

/** Scales between which village tracks fade in (`km` for each CSS pixel). */
const TRACKS_KM_PER_PX = { far: 1.2, near: 0.3 };
/** How much wider lines are in the closest views than in those of a country. */
const DETAIL_WIDTH = 2;

/**
 * Looks of all lines on ground of `kmPerPx` kilometres for each CSS pixel. Far away, only the
 * borders between realms stand out; provinces and roads show up while zooming in, and village
 * tracks only on regional maps.
 */
export function lineStyles(kmPerPx: number): Record<LineKind, LineStyle> {
  const near = closeness(kmPerPx);
  const mix = (far: number, close: number) => far + (close - far) * near;
  const scale = 1 + (DETAIL_WIDTH - 1) * detail(kmPerPx);
  const tracks = share(kmPerPx, TRACKS_KM_PER_PX.far, TRACKS_KM_PER_PX.near);
  const route = (rgb: Rgb, alpha: number, widthPx: number, dashPx = 0) => ({
    rgb,
    alpha,
    widthPx: scale * widthPx,
    dashPx,
  });
  const border = (alpha: number, widthPx: number) => route(REALM_BORDER_RGB, alpha, widthPx);
  // Land has every shade between forest and ice: roads are dark, and light along their edges, so
  // that one of both always stands out.
  const roadEdge = { rgb: CITY_RGB, alpha: mix(0.15, 0.7), widthPx: mix(0.5, 0.9) };
  // Shallow water is as light as the lines on it.
  const seaEdge = { rgb: RIVER_ROUTE_RGB, alpha: mix(0.1, 0.7), widthPx: 0.8 };
  const road = (rgb: Rgb, alpha: number, widthPx: number) => ({
    ...route(rgb, alpha, widthPx),
    edge: roadEdge,
  });
  return {
    province: border(mix(0.18, 0.5), mix(0.7, 1)),
    realm: border(mix(0.5, 0.75), mix(0.9, 1.5)),
    sovereign: border(mix(0.8, 0.9), mix(1.3, 2.4)),
    sea_minor: {
      ...route(SEA_ROUTE_RGB, 0.85 * tracks, 0.7, 7),
      edge: { ...seaEdge, alpha: 0.6 * seaEdge.alpha * tracks },
    },
    sea: { ...route(SEA_ROUTE_RGB, mix(0.28, 0.85), mix(0.75, 1.1), 9), edge: seaEdge },
    sea_main: { ...route(SEA_ROUTE_RGB, mix(0.45, 0.95), mix(0.95, 1.5), 11), edge: seaEdge },
    river_minor: route(RIVER_ROUTE_RGB, 0.8 * tracks, 0.75),
    river: route(RIVER_ROUTE_RGB, mix(0.28, 0.85), mix(0.75, 1.35)),
    river_main: route(RIVER_ROUTE_RGB, mix(0.42, 0.92), mix(0.95, 1.85)),
    track: {
      ...route(ROAD_RGB, 0.9 * tracks, 0.8, 5),
      edge: { ...roadEdge, alpha: 0.6 * roadEdge.alpha * tracks },
    },
    road: road(ROAD_RGB, mix(0.25, 0.82), mix(0.6, 1.1)),
    main_road: road(MAIN_ROAD_RGB, mix(0.45, 0.88), mix(0.8, 1.7)),
    selection_halo: route(SELECTION_HALO_RGB, 0.95, mix(5.8, 7.2)),
    selection: route(SELECTION_RGB, 1, mix(2.4, 3.2)),
  };
}

/**
 * Length on the ground of a dash of about `dashPx`. It only takes steps of two, so that dashes
 * stay in place while zooming.
 */
export function dashLengthKm(dashPx: number, kmPerPx: number): number {
  return dashPx > 0 ? 2 ** Math.round(Math.log2(dashPx * kmPerPx)) : 0;
}

/** Style uniforms of the line shader: colour with opacity, and half-width (px) with dash (km). */
export interface LineUniforms {
  colors: Float32Array;
  shapes: Float32Array;
}

/** Style uniforms of all lines, and of their edges, which are drawn below all of them. */
export function lineUniforms(
  kmPerCssPx: number,
  pixelRatio: number,
): { lines: LineUniforms; edges: LineUniforms } {
  const styles = lineStyles(kmPerCssPx);
  const pack = (looks: readonly LineStyle[]) => ({
    colors: new Float32Array(
      looks.flatMap(({ rgb, alpha }) => [...rgb.map((channel) => channel / 255), alpha]),
    ),
    shapes: new Float32Array(
      looks.flatMap(({ widthPx, dashPx }) => [
        0.5 * widthPx * pixelRatio,
        dashLengthKm(dashPx, kmPerCssPx),
      ]),
    ),
  });
  return {
    lines: pack(LINE_KINDS.map((kind) => styles[kind])),
    edges: pack(
      LINE_KINDS.map((kind) => {
        const { rgb, widthPx, dashPx, edge } = styles[kind];
        return edge
          ? { ...edge, dashPx, widthPx: widthPx + 2 * edge.widthPx }
          : { rgb, dashPx, alpha: 0, widthPx: 0 };
      }),
    ),
  };
}
