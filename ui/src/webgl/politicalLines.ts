import type {
  Border,
  LatLonLine,
  PoliticalMap,
  RegionRealmsView,
  RouteLevel,
  RouteWay,
  WaterSpan,
  WaterSpanKind,
} from "../bridge";
import { KM_PER_DEG } from "../lib/globe";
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
import { borderRank, indexPoliticalMap, type BorderRank } from "../lib/politicalMap";
import { wrapLonDeg } from "./camera";

const DEG_TO_RAD = Math.PI / 180;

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
] as const satisfies readonly (
  | BorderRank
  | "sea_minor"
  | "sea"
  | "sea_main"
  | "river_minor"
  | "river"
  | "river_main"
  | "track"
  | "road"
  | "main_road"
  | "selection_halo"
  | "selection"
)[];
type LineKind = (typeof LINE_KINDS)[number];

/** Floats per vertex: position east and north, unit normal to one side (all `deg` on the globe and
 * `km` on a regional map), way from the start of the line (`km`), and the position in
 * `LINE_KINDS`. */
export const POLITICAL_LINE_STRIDE = 6;

/** Longest straight piece, so that lines on the globe do not cut through it (`deg`). */
const MAX_PIECE_DEG = 3;
/** Degrees of longitude shrink towards the poles; closer to them, lines stop widening. */
const MIN_COS_LAT = 0.25;

/** The ground that lines run on: how its coordinates relate to distances. */
interface Ground {
  kmPerUnit: number;
  /** Way east from one coordinate to another. */
  east: (from: number, to: number) => number;
  /** Length of a unit to the east, relative to one to the north. */
  eastScale: (north: number) => number;
}

const GLOBE: Ground = {
  kmPerUnit: KM_PER_DEG,
  east: (from, to) => wrapLonDeg(to - from),
  eastScale: (lat) => Math.max(Math.cos(lat * DEG_TO_RAD), MIN_COS_LAT),
};
const REGIONAL_MAP: Ground = { kmPerUnit: 1, east: (from, to) => to - from, eastScale: () => 1 };

export interface LineMesh {
  /** Two vertices per point, one for each side. */
  vertices: Float32Array;
  indices: Uint32Array;
}

/** Points of a line as longitude and latitude in turn. Longitudes go on past 180° instead of
 * jumping, and long pieces are split. */
function continuousPath(line: LatLonLine): number[] {
  const path: number[] = [];
  let [lat, lon] = [line[0] ?? 0, line[1] ?? 0];
  path.push(lon, lat);
  for (let i = 2; i + 1 < line.length; i += 2) {
    const [nextLat, nextLon] = [line[i] ?? 0, line[i + 1] ?? 0];
    const [dLat, dLon] = [nextLat - lat, wrapLonDeg(nextLon - lon)];
    if (dLat === 0 && dLon === 0) continue;
    const pieces = Math.ceil(Math.max(Math.abs(dLat), Math.abs(dLon)) / MAX_PIECE_DEG);
    for (let k = 1; k <= pieces; k++) {
      path.push(lon + (dLon * k) / pieces, lat + (dLat * k) / pieces);
    }
    lat += dLat;
    lon += dLon;
  }
  return path;
}

/** Points of a line on a regional map (`km`), in turn. */
function regionalPath(lineM: readonly (readonly [number, number])[]): number[] {
  const path: number[] = [];
  let last: readonly [number, number] | null = null;
  for (const point of lineM) {
    if (last && last[0] === point[0] && last[1] === point[1]) continue;
    path.push(point[0] / 1000, point[1] / 1000);
    last = point;
  }
  return path;
}

/** Ribbons along lines, each given as its coordinates to the east and north in turn. */
function buildLines(lines: readonly { kind: LineKind; path: number[] }[], ground: Ground): LineMesh {
  // Strong lines go on top of weak ones.
  const paths = lines
    .map(({ kind, path }) => ({ rank: LINE_KINDS.indexOf(kind), path }))
    .filter(({ path }) => path.length >= 4)
    .sort((a, b) => a.rank - b.rank);
  const points = paths.reduce((sum, { path }) => sum + path.length / 2, 0);
  const vertices = new Float32Array(points * 2 * POLITICAL_LINE_STRIDE);
  const indices = new Uint32Array((points - paths.length) * 6);
  let first = 0;
  let filled = 0;
  for (const { rank, path } of paths) {
    const count = path.length / 2;
    const at = (i: number) => {
      const k = 2 * Math.max(0, Math.min(count - 1, i));
      return [path[k] ?? 0, path[k + 1] ?? 0] as const;
    };
    // Closed lines, such as the coast of an island, meet without a gap.
    const [start, end] = [at(0), at(count - 1)];
    const closes = start[1] === end[1] && ground.east(end[0], start[0]) === 0;
    let lengthKm = 0;
    for (let i = 0; i < count; i++) {
      const [x, y] = at(i);
      const before = i > 0 ? at(i - 1) : closes ? at(count - 2) : at(0);
      const after = i < count - 1 ? at(i + 1) : closes ? at(1) : at(i);
      const scale = ground.eastScale(y);
      const east = ground.east(before[0], after[0]) * scale;
      const north = after[1] - before[1];
      const length = Math.hypot(east, north) || 1;
      if (i > 0) {
        lengthKm += Math.hypot((x - before[0]) * scale, y - before[1]) * ground.kmPerUnit;
      }
      const vertex = [x, y, -north / length / scale, east / length, lengthKm, rank];
      const offset = 2 * (first + i) * POLITICAL_LINE_STRIDE;
      vertices.set(vertex, offset);
      vertices.set(vertex, offset + POLITICAL_LINE_STRIDE);
      if (i + 1 < count) {
        const v = 2 * (first + i);
        indices.set([v, v + 1, v + 2, v + 2, v + 1, v + 3], filled);
        filled += 6;
      }
    }
    first += count;
  }
  return { vertices, indices };
}

function routeLineKind(way: RouteWay, level: RouteLevel, waterKind: WaterSpanKind): LineKind {
  if (way === "road") {
    return level === "main" ? "main_road" : level === "common" ? "road" : "track";
  }
  if (waterKind === "river") {
    return level === "main" ? "river_main" : level === "common" ? "river" : "river_minor";
  }
  return level === "main" ? "sea_main" : level === "common" ? "sea" : "sea_minor";
}

interface RouteSegment {
  kind: LineKind;
  path: number[];
}

/** Splits a route polyline at `water_spans` boundaries for multi-span `boat` legs. */
function splitRouteSpans(
  way: RouteWay,
  level: RouteLevel,
  waterSpans: readonly WaterSpan[] | undefined,
  pathOf: (startIdx: number, endIdx: number) => number[],
  vertexCount: number,
): RouteSegment[] {
  if (vertexCount < 2) return [];
  if (way === "road" || !waterSpans || waterSpans.length === 0) {
    const wk: WaterSpanKind = waterSpans?.[0]?.kind ?? "open_water";
    const path = pathOf(0, vertexCount);
    return path.length >= 4 ? [{ kind: routeLineKind(way, level, wk), path }] : [];
  }
  const out: RouteSegment[] = [];
  for (let i = 0; i < waterSpans.length; i++) {
    const span = waterSpans[i];
    if (!span) continue;
    const start = Math.max(0, Math.min(vertexCount - 1, span.start));
    const nextStart = waterSpans[i + 1]?.start ?? vertexCount - 1;
    // Include the transition vertex so adjacent spans meet with no gap.
    const end = Math.min(vertexCount, Math.max(start + 2, nextStart + 1));
    const path = pathOf(start, end);
    if (path.length >= 4) {
      out.push({ kind: routeLineKind(way, level, span.kind), path });
    }
  }
  return out;
}

/** Deduplicates identical undirected coordinate segments across overlapping routes, keeping the
 * highest-ranked `LineKind` so shared stretches render once without double-line overdraw. */
function deduplicateRouteSegments(segments: readonly RouteSegment[]): RouteSegment[] {
  const ptKey = (x: number, y: number) => `${Math.round(x * 1e4)},${Math.round(y * 1e4)}`;
  const edges = new Map<string, { rank: number; x0: number; y0: number; x1: number; y1: number }>();
  for (const { kind, path } of segments) {
    const rank = LINE_KINDS.indexOf(kind);
    for (let i = 2; i + 1 < path.length; i += 2) {
      const [x0, y0] = [path[i - 2] ?? 0, path[i - 1] ?? 0];
      const [x1, y1] = [path[i] ?? 0, path[i + 1] ?? 0];
      const [k0, k1] = [ptKey(x0, y0), ptKey(x1, y1)];
      if (k0 === k1) continue;
      const key = k0 < k1 ? `${k0}|${k1}` : `${k1}|${k0}`;
      const existing = edges.get(key);
      if (!existing || rank > existing.rank) {
        edges.set(key, { rank, x0, y0, x1, y1 });
      }
    }
  }
  // Keep original segment runs when unshared; only split where a lower-rank edge was shadowed.
  const out: RouteSegment[] = [];
  const emitted = new Set<string>();
  for (const { kind, path } of segments) {
    const rank = LINE_KINDS.indexOf(kind);
    let current: number[] = [];
    const flush = () => {
      if (current.length >= 4) out.push({ kind, path: current });
      current = [];
    };
    for (let i = 2; i + 1 < path.length; i += 2) {
      const [x0, y0] = [path[i - 2] ?? 0, path[i - 1] ?? 0];
      const [x1, y1] = [path[i] ?? 0, path[i + 1] ?? 0];
      const [k0, k1] = [ptKey(x0, y0), ptKey(x1, y1)];
      if (k0 === k1) continue;
      const key = k0 < k1 ? `${k0}|${k1}` : `${k1}|${k0}`;
      const winner = edges.get(key);
      if (winner && winner.rank === rank && !emitted.has(key)) {
        emitted.add(key);
        if (current.length === 0) {
          current.push(x0, y0, x1, y1);
        } else {
          current.push(x1, y1);
        }
      } else {
        flush();
      }
    }
    flush();
  }
  return out;
}

/** Ribbons along the borders and routes of a map; the shader gives them their width. */
export function buildPoliticalLines(map: PoliticalMap): { borders: LineMesh; routes: LineMesh } {
  const index = indexPoliticalMap(map);
  const segments = map.routes.flatMap(({ way, level, water_spans, line }) =>
    splitRouteSpans(
      way,
      level,
      water_spans,
      (start, end) => continuousPath(line.subarray(2 * start, 2 * end)),
      line.length / 2,
    ),
  );
  return {
    borders: buildLines(
      map.borders.map((border) => ({
        kind: borderRank(border, index),
        path: continuousPath(border.line),
      })),
      GLOBE,
    ),
    routes: buildLines(deduplicateRouteSegments(segments), GLOBE),
  };
}

/** The same for a regional map, with the lines of the world on it and its own. */
export function buildRegionalLines(
  { projected, routes }: Pick<RegionRealmsView, "projected" | "routes">,
  world: PoliticalMap,
): { borders: LineMesh; routes: LineMesh } {
  const index = indexPoliticalMap(world);
  const segments = [
    ...projected.routes.flatMap(({ way, level, water_spans, line_m }) =>
      splitRouteSpans(
        way,
        level,
        water_spans,
        (start, end) => regionalPath(line_m.slice(start, end)),
        line_m.length,
      ),
    ),
    ...routes.flatMap(({ way, level, water_spans, line_m }) =>
      splitRouteSpans(
        way,
        level,
        water_spans,
        (start, end) => regionalPath(line_m.slice(start, end)),
        line_m.length,
      ),
    ),
  ];
  return {
    borders: buildLines(
      projected.borders.map((border) => ({
        kind: borderRank(border, index),
        path: regionalPath(border.line_m),
      })),
      REGIONAL_MAP,
    ),
    routes: buildLines(deduplicateRouteSegments(segments), REGIONAL_MAP),
  };
}

/** Borders around all given provinces together. */
function bordersAround<B extends Pick<Border, "provinces">>(
  borders: readonly B[],
  provinces: readonly number[],
): B[] {
  const selected = new Set(provinces);
  const isInside = (id: number | null) => id !== null && selected.has(id);
  return borders.filter(({ provinces: [left, right] }) => isInside(left) !== isInside(right));
}

function buildOutline(paths: readonly number[][], ground: Ground): LineMesh {
  const kinds = ["selection_halo", "selection"] as const;
  return buildLines(
    paths.flatMap((path) => kinds.map((kind) => ({ kind, path }))),
    ground,
  );
}

/** Outline of all given provinces together, their waters included. */
export function buildSelectionOutline(map: PoliticalMap, provinces: readonly number[]): LineMesh {
  const around = bordersAround(map.borders, provinces);
  return buildOutline(around.map(({ line }) => continuousPath(line)), GLOBE);
}

/** The same on a regional map. It stays open where the edges of the map cut the land. */
export function buildRegionalOutline(
  { borders }: Pick<RegionRealmsView["projected"], "borders">,
  provinces: readonly number[],
): LineMesh {
  const around = bordersAround(borders, provinces);
  return buildOutline(around.map(({ line_m }) => regionalPath(line_m)), REGIONAL_MAP);
}

export interface LineStyle {
  rgb: Rgb;
  alpha: number;
  widthPx: number;
  /** Length of one dash and the gap behind it; `0` for solid lines. */
  dashPx: number;
  /** Edge on both sides, which sets a line apart from ground of a similar colour. */
  edge?: { rgb: Rgb; alpha: number; widthPx: number };
}

/** How far a scale is on the way between two scales: `0` at `far` and beyond, `1` at `near`. */
function share(kmPerPx: number, far: number, near: number): number {
  return Math.max(0, Math.min(1, Math.log(far / kmPerPx) / Math.log(far / near)));
}

/** How far a view is zoomed in: `0` when it shows the whole world, `1` when it shows a country. */
export function closeness(kmPerPx: number): number {
  return share(kmPerPx, 26, 5);
}

/** How far a view is zoomed in beyond that: `1` when it shows a town and the villages around it. */
export function detail(kmPerPx: number): number {
  return share(kmPerPx, 1.5, 0.15);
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
  const border = (alpha: number, widthPx: number) => ({
    rgb: REALM_BORDER_RGB,
    alpha,
    widthPx: scale * widthPx,
    dashPx: 0,
  });
  const route = (rgb: Rgb, alpha: number, widthPx: number, dashPx = 0) => ({
    rgb,
    alpha,
    widthPx: scale * widthPx,
    dashPx,
  });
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
  const pack = (looks: readonly { rgb: Rgb; alpha: number; widthPx: number }[]) => ({
    colors: new Float32Array(
      looks.flatMap(({ rgb, alpha }) => [...rgb.map((channel) => channel / 255), alpha]),
    ),
    shapes: new Float32Array(
      looks.flatMap(({ widthPx }, i) => {
        const kind = LINE_KINDS[i];
        const dashPx = kind ? styles[kind].dashPx : 0;
        return [0.5 * widthPx * pixelRatio, dashLengthKm(dashPx, kmPerCssPx)];
      }),
    ),
  });
  return {
    lines: pack(LINE_KINDS.map((kind) => styles[kind])),
    edges: pack(
      LINE_KINDS.map((kind) => {
        const { rgb, widthPx, edge } = styles[kind];
        return edge
          ? { ...edge, widthPx: widthPx + 2 * edge.widthPx }
          : { rgb, alpha: 0, widthPx: 0 };
      }),
    ),
  };
}
