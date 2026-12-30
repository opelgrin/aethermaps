import type { RegionRivers } from "../bridge";

/** Floats per vertex: position (`km`), direction across the river, discharge (`m³/s`). */
export const REGION_RIVER_STRIDE = 5;

export interface RiverMesh {
  /** Two vertices per river point, one for each bank. */
  vertices: Float32Array;
  indices: Uint32Array;
}

/** Ribbons along rivers. Their width depends on the zoom, so the shader spreads them out. */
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
      const vertex = [
        coordinate(i, 0),
        coordinate(i, 1),
        -dy / length,
        dx / length,
        points[3 * (first + i) + 2] ?? 0,
      ];
      const at = 2 * (first + i);
      vertices.set(vertex, at * REGION_RIVER_STRIDE);
      vertices.set(vertex, (at + 1) * REGION_RIVER_STRIDE);
      if (i + 1 < count) {
        indices.set([at, at + 1, at + 2, at + 2, at + 1, at + 3], filled);
        filled += 6;
      }
    }
    first += count;
  }
  return { vertices, indices };
}
