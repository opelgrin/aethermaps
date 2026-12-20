export interface GlobeMeshData {
  /** Interleaved `[px, py, pz, u, v]` floats per vertex (`5` floats). */
  vertices: Float32Array;
  indices: Uint32Array;
}

/**
 * Generates a high-resolution unit UV sphere matching AetherMaps coordinate conventions:
 * - `u = 0` is `-180°W`, `u = 0.5` is `0°` (`+Z`), `u = 1` is `+180°E`
 * - `v = 0` is `+90°N` (`+Y`), `v = 1` is `-90°S` (`-Y`)
 */
export function buildGlobeSphereMesh(lonSegments = 128, latSegments = 64): GlobeMeshData {
  const cols = lonSegments + 1;
  const rows = latSegments + 1;
  const vertices = new Float32Array(cols * rows * 5);

  let ptr = 0;
  for (let iy = 0; iy < rows; iy++) {
    const v = iy / latSegments;
    const latRad = (0.5 - v) * Math.PI; // +pi/2 at v=0 (North), -pi/2 at v=1 (South)
    const sinLat = Math.sin(latRad);
    const cosLat = Math.cos(latRad);

    for (let ix = 0; ix < cols; ix++) {
      const u = ix / lonSegments;
      const lonRad = (u - 0.5) * 2 * Math.PI; // -pi at u=0, 0 at u=0.5, +pi at u=1
      const px = cosLat * Math.sin(lonRad);
      const py = sinLat;
      const pz = cosLat * Math.cos(lonRad);

      vertices[ptr++] = px;
      vertices[ptr++] = py;
      vertices[ptr++] = pz;
      vertices[ptr++] = u;
      vertices[ptr++] = v;
    }
  }

  const indices = new Uint32Array(lonSegments * latSegments * 6);
  let iPtr = 0;
  for (let iy = 0; iy < latSegments; iy++) {
    for (let ix = 0; ix < lonSegments; ix++) {
      const a = iy * cols + ix;
      const b = a + 1;
      const c = a + cols;
      const d = c + 1;

      // Counter-clockwise winding viewed from outside the sphere
      indices[iPtr++] = a;
      indices[iPtr++] = c;
      indices[iPtr++] = b;

      indices[iPtr++] = b;
      indices[iPtr++] = c;
      indices[iPtr++] = d;
    }
  }

  return { vertices, indices };
}
