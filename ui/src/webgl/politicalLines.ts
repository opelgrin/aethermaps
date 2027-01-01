import type {
  Border,
  LatLonLine,
  PoliticalMap,
  RegionRealmsView,
  Route,
  RouteLevel,
  RouteWay,
  WaterSpan,
  WaterSpanKind,
} from "../bridge";
import { KM_PER_DEG } from "../lib/globe";
import { borderRank, indexPoliticalMap } from "../lib/politicalMap";
import { wrapLonDeg } from "./camera";
import { LINE_KINDS, type LineKind } from "./politicalLineStyles";
import type { RibbonMesh } from "./ribbons";

const DEG_TO_RAD = Math.PI / 180;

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

export interface PoliticalLines {
  borders: RibbonMesh;
  routes: RibbonMesh;
}

/** Part of a line that looks the same all along. */
interface LineSegment {
  kind: LineKind;
  path: number[];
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
function buildLines(lines: readonly LineSegment[], ground: Ground): RibbonMesh {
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

/** Splits a route of `count` points where the kind of water below it changes. */
function splitRouteSpans(
  { way, level, water_spans }: Pick<Route, "way" | "level" | "water_spans">,
  count: number,
  pathOf: (start: number, end: number) => number[],
): LineSegment[] {
  const spans: readonly WaterSpan[] =
    way === "road" || !water_spans?.length ? [{ kind: "open_water", start: 0 }] : water_spans;
  return spans.map((span, i) => {
    const start = Math.max(0, Math.min(count - 1, span.start));
    const nextStart = spans[i + 1]?.start ?? count - 1;
    // Include the transition vertex so adjacent spans meet with no gap.
    const end = Math.min(count, Math.max(start + 2, nextStart + 1));
    return { kind: routeLineKind(way, level, span.kind), path: pathOf(start, end) };
  });
}

/** More points than a map has, so that the ids of two of them fit into one exact number. */
const MAX_POINTS = 2 ** 26;

/** Draws stretches that routes share only once, as the strongest `LineKind` on them. */
function deduplicateRouteSegments(segments: readonly LineSegment[]): LineSegment[] {
  const pointIds = new Map<string, number>();
  const pointId = (x: number, y: number) => {
    const key = `${Math.round(x * 1e4)},${Math.round(y * 1e4)}`;
    const id = pointIds.get(key) ?? pointIds.size;
    pointIds.set(key, id);
    return id;
  };
  const strongestFirst = [...segments].sort(
    (a, b) => LINE_KINDS.indexOf(b.kind) - LINE_KINDS.indexOf(a.kind),
  );
  const drawn = new Set<number>();
  const out: LineSegment[] = [];
  for (const { kind, path } of strongestFirst) {
    let current: number[] = [];
    const flush = () => {
      if (current.length > 0) out.push({ kind, path: current });
      current = [];
    };
    let [x0, y0] = [path[0] ?? 0, path[1] ?? 0];
    let from = pointId(x0, y0);
    for (let i = 2; i + 1 < path.length; i += 2) {
      const [x1, y1] = [path[i] ?? 0, path[i + 1] ?? 0];
      const to = pointId(x1, y1);
      if (from !== to) {
        const edge = Math.min(from, to) * MAX_POINTS + Math.max(from, to);
        if (drawn.has(edge)) {
          flush();
        } else {
          drawn.add(edge);
          if (current.length === 0) current.push(x0, y0);
          current.push(x1, y1);
        }
      }
      [x0, y0, from] = [x1, y1, to];
    }
    flush();
  }
  return out;
}

/** Ribbons along the borders and routes of a map; the shader gives them their width. */
export function buildPoliticalLines(map: PoliticalMap): PoliticalLines {
  const index = indexPoliticalMap(map);
  const segments = map.routes.flatMap((route) =>
    splitRouteSpans(route, route.line.length / 2, (start, end) =>
      continuousPath(route.line.subarray(2 * start, 2 * end)),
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
): PoliticalLines {
  const index = indexPoliticalMap(world);
  const segments = [...projected.routes, ...routes].flatMap((route) =>
    splitRouteSpans(route, route.line_m.length, (start, end) =>
      regionalPath(route.line_m.slice(start, end)),
    ),
  );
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

function buildOutline(paths: readonly number[][], ground: Ground): RibbonMesh {
  const kinds = ["selection_halo", "selection"] as const;
  return buildLines(
    paths.flatMap((path) => kinds.map((kind) => ({ kind, path }))),
    ground,
  );
}

/** Outline of all given provinces together, their waters included. */
export function buildSelectionOutline(map: PoliticalMap, provinces: readonly number[]): RibbonMesh {
  const around = bordersAround(map.borders, provinces);
  return buildOutline(around.map(({ line }) => continuousPath(line)), GLOBE);
}

/** The same on a regional map. It stays open where the edges of the map cut the land. */
export function buildRegionalOutline(
  { borders }: Pick<RegionRealmsView["projected"], "borders">,
  provinces: readonly number[],
): RibbonMesh {
  const around = bordersAround(borders, provinces);
  return buildOutline(around.map(({ line_m }) => regionalPath(line_m)), REGIONAL_MAP);
}
