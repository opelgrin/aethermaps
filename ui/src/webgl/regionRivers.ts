import type { RegionRivers, RiverNetwork } from "../bridge";

/** Floats per vertex: position (`km` or `lon/lat deg`), unit bank normal, discharge (`m³/s`). */
export const REGION_RIVER_STRIDE = 5;

const DEG_TO_RAD = Math.PI / 180;

export interface RiverMesh {
  /** Two vertices per river point, one for each bank. */
  vertices: Float32Array;
  indices: Uint32Array;
}

/** Shared stride-5 indexed ribbon writer for both regional (`km`) and world (`deg`) rivers. */
function writeRiverPoint(
  vertices: Float32Array,
  indices: Uint32Array,
  pointIndex: number,
  x: number,
  y: number,
  nx: number,
  ny: number,
  discharge: number,
  connectNext: boolean,
  indexCursor: number,
): number {
  const at = 2 * pointIndex;
  const off = at * REGION_RIVER_STRIDE;
  vertices[off] = x;
  vertices[off + 1] = y;
  vertices[off + 2] = nx;
  vertices[off + 3] = ny;
  vertices[off + 4] = discharge;
  vertices[off + 5] = x;
  vertices[off + 6] = y;
  vertices[off + 7] = nx;
  vertices[off + 8] = ny;
  vertices[off + 9] = discharge;
  if (connectNext) {
    indices.set([at, at + 1, at + 2, at + 2, at + 1, at + 3], indexCursor);
    return indexCursor + 6;
  }
  return indexCursor;
}

/** Ribbons along regional rivers. Their width depends on the zoom, so the shader spreads them out. */
export function buildRegionRivers({ counts, points }: RegionRivers): RiverMesh {
  const total = points.length / 3;
  const vertices = new Float32Array(total * 2 * REGION_RIVER_STRIDE);
  const segments = counts.reduce((sum, count) => sum + Math.max(0, count - 1), 0);
  const indices = new Uint32Array(segments * 6);
  let filled = 0;
  let first = 0;
  for (const count of counts) {
    const coordinate = (i: number, k: 0 | 1) =>
      (points[3 * (first + Math.max(0, Math.min(count - 1, i))) + k] ?? 0) / 1000;
    for (let i = 0; i < count; i++) {
      const [dx, dy] = [
        coordinate(i + 1, 0) - coordinate(i - 1, 0),
        coordinate(i + 1, 1) - coordinate(i - 1, 1),
      ];
      const length = Math.hypot(dx, dy) || 1;
      filled = writeRiverPoint(
        vertices,
        indices,
        first + i,
        coordinate(i, 0),
        coordinate(i, 1),
        -dy / length,
        dx / length,
        points[3 * (first + i) + 2] ?? 0,
        i + 1 < count,
        filled,
      );
    }
    first += count;
  }
  return { vertices, indices };
}

/**
 * Indexed ribbons for global [`RiverNetwork`] polylines using the same stride-5 layout and
 * zoom-dependent shader sizing as regional rivers.
 */
export function buildWorldRiverMesh(network: RiverNetwork): RiverMesh {
  let total = 0;
  let segments = 0;
  for (const poly of network.polylines) {
    const pts = poly.vertices;
    if (pts.length < 2) continue;
    total += pts.length;
    for (let i = 0; i < pts.length - 1; i++) {
      const a = pts[i];
      const b = pts[i + 1];
      if (a && b && Math.abs(b[0] - a[0]) <= 180) segments += 1;
    }
  }
  if (segments === 0) {
    return { vertices: new Float32Array(0), indices: new Uint32Array(0) };
  }

  const vertices = new Float32Array(total * 2 * REGION_RIVER_STRIDE);
  const indices = new Uint32Array(segments * 6);
  let filled = 0;
  let first = 0;
  for (const poly of network.polylines) {
    const pts = poly.vertices;
    if (pts.length < 2) continue;
    for (let i = 0; i < pts.length; i++) {
      const cur = pts[i];
      if (!cur) continue;
      const prev = pts[i - 1];
      const next = pts[i + 1];
      const usePrev = prev && Math.abs(cur[0] - prev[0]) <= 180 ? prev : cur;
      const useNext = next && Math.abs(next[0] - cur[0]) <= 180 ? next : cur;
      const cosLat = Math.max(Math.cos(cur[1] * DEG_TO_RAD), 0.25);
      const dx = (useNext[0] - usePrev[0]) * cosLat;
      const dy = useNext[1] - usePrev[1];
      const len = Math.hypot(dx, dy) || 1;
      const tx = dx / len;
      const ty = dy / len;
      filled = writeRiverPoint(
        vertices,
        indices,
        first + i,
        cur[0],
        cur[1],
        -ty / cosLat,
        tx,
        cur[2],
        next !== undefined && Math.abs(next[0] - cur[0]) <= 180,
        filled,
      );
    }
    first += pts.length;
  }
  return { vertices, indices };
}
