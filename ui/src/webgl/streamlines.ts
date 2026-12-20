import type { RiverNetwork } from "../bridge";
import { wrapLonDeg } from "./camera";

/**
 * Interleaved overlay triangle vertex format (`8` floats per vertex):
 * `[lonDeg, latDeg, perpLonDeg, perpLatDeg, r, g, b, a]`
 */
export const OVERLAY_VERTEX_STRIDE = 8;

const DEG_TO_RAD = Math.PI / 180;

export interface StreamlineBuildOptions {
  kind: "wind" | "ocean";
}

/**
 * Converts extracted Rust [`RiverNetwork`] polylines into GPU triangle ribbon vertices
 * whose half-width scales smoothly with `log10(discharge_m3ps)`.
 */
export function buildRiverRibbonGeometry(network: RiverNetwork): Float32Array {
  let segmentCount = 0;
  for (const poly of network.polylines) {
    const pts = poly.vertices;
    for (let i = 0; i < pts.length - 1; i++) {
      const a = pts[i];
      const b = pts[i + 1];
      if (a && b && Math.abs(b[0] - a[0]) <= 180) {
        segmentCount += 1;
      }
    }
  }
  if (segmentCount === 0) {
    return new Float32Array(0);
  }

  const out = new Float32Array(segmentCount * 6 * OVERLAY_VERTEX_STRIDE);
  let cursor = 0;
  const logMin = Math.log10(Math.max(network.min_discharge_m3ps, 1));
  const logMax = Math.log10(Math.max(network.max_discharge_m3ps, network.min_discharge_m3ps * 10));
  const logSpan = Math.max(logMax - logMin, 1e-3);

  for (const poly of network.polylines) {
    const pts = poly.vertices;
    if (pts.length < 2) continue;

    for (let i = 0; i < pts.length - 1; i++) {
      const a = pts[i];
      const b = pts[i + 1];
      if (!a || !b) continue;
      if (Math.abs(b[0] - a[0]) > 180) continue;

      const prev = pts[i - 1] ?? a;
      const next = pts[i + 2] ?? b;

      const ta = normalizedTangent(prev[0], prev[1], b[0], b[1]);
      const tb = normalizedTangent(a[0], a[1], next[0], next[1]);

      const na = computePerpDeg(ta[0], ta[1], a[1]);
      const nb = computePerpDeg(tb[0], tb[1], b[1]);

      const tA = clamp01((Math.log10(Math.max(a[2], 1)) - logMin) / logSpan);
      const tB = clamp01((Math.log10(Math.max(b[2], 1)) - logMin) / logSpan);

      const hwA = 0.08 + 0.34 * tA;
      const hwB = 0.08 + 0.34 * tB;

      const colA = riverColor(tA);
      const colB = riverColor(tB);

      cursor = writeQuad(
        out,
        cursor,
        a[0],
        a[1],
        na[0] * hwA,
        na[1] * hwA,
        colA,
        b[0],
        b[1],
        nb[0] * hwB,
        nb[1] * hwB,
        colB,
      );
    }
  }

  return out;
}

/**
 * Integrates RK2 streamlines over a sim-grid vector field `(uGrid, vGrid)` in `m/s`
 * (`+u` East, `+v` North) and emits tapered GPU ribbon + arrowhead triangles.
 */
export function buildStreamlineGeometry(
  uGrid: Float32Array,
  vGrid: Float32Array,
  width: number,
  height: number,
  options: StreamlineBuildOptions,
): Float32Array {
  if (width <= 0 || height <= 0 || uGrid.length < width * height || vGrid.length < width * height) {
    return new Float32Array(0);
  }

  const isOcean = options.kind === "ocean";
  const minSpeed = isOcean ? 0.035 : 1.0;
  const refSpeed = isOcean ? 0.45 : 12.0;
  const latRows = isOcean ? 22 : 16;
  const maxLonCols = isOcean ? 38 : 28;
  const maxSteps = isOcean ? 18 : 14;
  const stepDeg = isOcean ? 0.9 : 1.15;
  const baseWidth = isOcean ? 0.18 : 0.14;

  const out: number[] = [];

  for (let r = 0; r < latRows; r++) {
    const lat0 = 80 - ((r + 0.5) / latRows) * 160;
    const cosLat0 = Math.max(Math.cos(lat0 * DEG_TO_RAD), 0.18);
    const cols = Math.max(6, Math.round(maxLonCols * cosLat0));
    const lonPhase = (r % 2) * (180 / cols);

    for (let c = 0; c < cols; c++) {
      const lon0 = wrapLonDeg(-180 + ((c + 0.5) / cols) * 360 + lonPhase);
      const [u0, v0] = sampleVectorBilinear(uGrid, vGrid, width, height, lat0, lon0);
      if (Math.hypot(u0, v0) < minSpeed) {
        continue;
      }

      const trace = integrateStreamline(
        uGrid,
        vGrid,
        width,
        height,
        lon0,
        lat0,
        maxSteps,
        stepDeg,
        minSpeed,
      );
      if (trace.length < 3) {
        continue;
      }

      emitStreamlineSegments(out, trace, refSpeed, baseWidth, isOcean);
    }
  }

  return new Float32Array(out);
}

interface TracePoint {
  lon: number;
  lat: number;
  speed: number;
}

function integrateStreamline(
  uGrid: Float32Array,
  vGrid: Float32Array,
  width: number,
  height: number,
  startLon: number,
  startLat: number,
  maxSteps: number,
  stepDeg: number,
  minSpeed: number,
): TracePoint[] {
  const pts: TracePoint[] = [];
  let lon = startLon;
  let lat = startLat;

  for (let step = 0; step < maxSteps; step++) {
    const [u1, v1] = sampleVectorBilinear(uGrid, vGrid, width, height, lat, lon);
    const s1 = Math.hypot(u1, v1);
    if (s1 < minSpeed) {
      break;
    }
    pts.push({ lon, lat, speed: s1 });

    // RK2 midpoint step in geographic degrees with spherical 1/cos(lat) longitude scaling
    const cos1 = Math.max(Math.cos(lat * DEG_TO_RAD), 0.18);
    const midLon = wrapLonDeg(lon + ((u1 / s1) * stepDeg * 0.5) / cos1);
    const midLat = Math.max(-85, Math.min(85, lat + (v1 / s1) * stepDeg * 0.5));

    const [u2, v2] = sampleVectorBilinear(uGrid, vGrid, width, height, midLat, midLon);
    const s2 = Math.hypot(u2, v2);
    if (s2 < minSpeed) {
      break;
    }

    const cos2 = Math.max(Math.cos(midLat * DEG_TO_RAD), 0.18);
    const nextLon = wrapLonDeg(lon + ((u2 / s2) * stepDeg) / cos2);
    const nextLat = Math.max(-86, Math.min(86, lat + (v2 / s2) * stepDeg));

    if (Math.abs(nextLat) >= 85.8) {
      break;
    }
    lon = nextLon;
    lat = nextLat;
  }

  return pts;
}

function emitStreamlineSegments(
  out: number[],
  trace: readonly TracePoint[],
  refSpeed: number,
  baseWidth: number,
  isOcean: boolean,
): void {
  const n = trace.length;
  for (let i = 0; i < n - 1; i++) {
    const a = trace[i];
    const b = trace[i + 1];
    if (!a || !b) continue;
    // Skip antimeridian jump cleanly
    if (Math.abs(b.lon - a.lon) > 180) continue;

    const fracA = i / (n - 1);
    const fracB = (i + 1) / (n - 1);

    const tan = normalizedTangent(a.lon, a.lat, b.lon, b.lat);
    const perpA = computePerpDeg(tan[0], tan[1], a.lat);
    const perpB = computePerpDeg(tan[0], tan[1], b.lat);

    const speedNormA = clamp01(a.speed / refSpeed);
    const speedNormB = clamp01(b.speed / refSpeed);

    const hwA = baseWidth * (0.45 + 0.75 * fracA) * (0.75 + 0.45 * speedNormA);
    const hwB = baseWidth * (0.45 + 0.75 * fracB) * (0.75 + 0.45 * speedNormB);

    const colA = streamlineColor(speedNormA, fracA, isOcean);
    const colB = streamlineColor(speedNormB, fracB, isOcean);

    pushQuad(
      out,
      a.lon,
      a.lat,
      perpA[0] * hwA,
      perpA[1] * hwA,
      colA,
      b.lon,
      b.lat,
      perpB[0] * hwB,
      perpB[1] * hwB,
      colB,
    );
  }

  // Add a crisp arrowhead triangle at the streamline tip
  const tail = trace[n - 2];
  const tip = trace[n - 1];
  if (tail && tip && Math.abs(tip.lon - tail.lon) < 180) {
    const tan = normalizedTangent(tail.lon, tail.lat, tip.lon, tip.lat);
    const perp = computePerpDeg(tan[0], tan[1], tip.lat);
    const cosTip = Math.max(Math.cos(tip.lat * DEG_TO_RAD), 0.25);
    const speedNorm = clamp01(tip.speed / refSpeed);
    const headLen = baseWidth * (4.6 + 2.2 * speedNorm);
    const headHalfW = baseWidth * (2.2 + 0.9 * speedNorm);

    const tipLon = tip.lon + (tan[0] * headLen) / cosTip;
    const tipLat = Math.max(-88, Math.min(88, tip.lat + tan[1] * headLen));
    const col = streamlineColor(speedNorm, 1.0, isOcean);

    if (Math.abs(tipLon - tip.lon) < 40) {
      pushVertex(out, tipLon, tipLat, 0, 0, col);
      pushVertex(out, tip.lon, tip.lat, perp[0] * headHalfW, perp[1] * headHalfW, col);
      pushVertex(out, tip.lon, tip.lat, -perp[0] * headHalfW, -perp[1] * headHalfW, col);
    }
  }
}

export function sampleVectorBilinear(
  uGrid: Float32Array,
  vGrid: Float32Array,
  width: number,
  height: number,
  latDeg: number,
  lonDeg: number,
): [number, number] {
  const uNorm = (wrapLonDeg(lonDeg) + 180) / 360;
  const vNorm = Math.max(0, Math.min(1, (90 - latDeg) / 180));

  const fx = uNorm * width - 0.5;
  const fy = Math.max(0, Math.min(height - 1, vNorm * height - 0.5));

  const x0 = Math.floor(fx);
  const y0 = Math.floor(fy);
  const tx = fx - x0;
  const ty = fy - y0;

  const wx0 = ((x0 % width) + width) % width;
  const wx1 = (wx0 + 1) % width;
  const cy0 = Math.max(0, Math.min(height - 1, y0));
  const cy1 = Math.max(0, Math.min(height - 1, y0 + 1));

  const i00 = cy0 * width + wx0;
  const i10 = cy0 * width + wx1;
  const i01 = cy1 * width + wx0;
  const i11 = cy1 * width + wx1;

  const u0 = (uGrid[i00] ?? 0) * (1 - tx) + (uGrid[i10] ?? 0) * tx;
  const u1 = (uGrid[i01] ?? 0) * (1 - tx) + (uGrid[i11] ?? 0) * tx;
  const v0 = (vGrid[i00] ?? 0) * (1 - tx) + (vGrid[i10] ?? 0) * tx;
  const v1 = (vGrid[i01] ?? 0) * (1 - tx) + (vGrid[i11] ?? 0) * tx;

  return [u0 * (1 - ty) + u1 * ty, v0 * (1 - ty) + v1 * ty];
}

function normalizedTangent(x0: number, y0: number, x1: number, y1: number): [number, number] {
  const cosLat = Math.max(Math.cos(((y0 + y1) * 0.5) * DEG_TO_RAD), 0.25);
  const dx = (x1 - x0) * cosLat;
  const dy = y1 - y0;
  const len = Math.hypot(dx, dy);
  if (len < 1e-6) {
    return [1, 0];
  }
  return [dx / len, dy / len];
}

function computePerpDeg(tx: number, ty: number, latDeg: number): [number, number] {
  const cosLat = Math.max(Math.cos(latDeg * DEG_TO_RAD), 0.25);
  return [-ty / cosLat, tx];
}

function riverColor(norm: number): [number, number, number, number] {
  const r = 0.24 + 0.14 * norm;
  const g = 0.64 + 0.22 * norm;
  const b = 0.90 + 0.08 * norm;
  const a = 0.78 + 0.20 * norm;
  return [r, g, b, a];
}

function streamlineColor(
  speedNorm: number,
  fracAlong: number,
  isOcean: boolean,
): [number, number, number, number] {
  const alpha = (0.12 + 0.78 * fracAlong) * (0.55 + 0.45 * speedNorm);
  if (isOcean) {
    // Cool cyan gyres transitioning to warm golden-coral for intense western boundary currents
    const r = 0.26 + 0.74 * speedNorm;
    const g = 0.84 - 0.14 * speedNorm;
    const b = 0.98 - 0.62 * speedNorm;
    return [r, g, b, alpha];
  }
  // Crisp luminous wind ribbons
  return [0.90, 0.96, 1.0, alpha * 0.9];
}

function writeQuad(
  out: Float32Array,
  offset: number,
  ax: number,
  ay: number,
  apx: number,
  apy: number,
  colA: readonly [number, number, number, number],
  bx: number,
  by: number,
  bpx: number,
  bpy: number,
  colB: readonly [number, number, number, number],
): number {
  let o = offset;
  o = writeVertex(out, o, ax, ay, apx, apy, colA);
  o = writeVertex(out, o, ax, ay, -apx, -apy, colA);
  o = writeVertex(out, o, bx, by, bpx, bpy, colB);
  o = writeVertex(out, o, ax, ay, -apx, -apy, colA);
  o = writeVertex(out, o, bx, by, -bpx, -bpy, colB);
  o = writeVertex(out, o, bx, by, bpx, bpy, colB);
  return o;
}

function writeVertex(
  out: Float32Array,
  offset: number,
  lon: number,
  lat: number,
  px: number,
  py: number,
  col: readonly [number, number, number, number],
): number {
  out[offset] = lon;
  out[offset + 1] = lat;
  out[offset + 2] = px;
  out[offset + 3] = py;
  out[offset + 4] = col[0];
  out[offset + 5] = col[1];
  out[offset + 6] = col[2];
  out[offset + 7] = col[3];
  return offset + OVERLAY_VERTEX_STRIDE;
}

function pushQuad(
  out: number[],
  ax: number,
  ay: number,
  apx: number,
  apy: number,
  colA: readonly [number, number, number, number],
  bx: number,
  by: number,
  bpx: number,
  bpy: number,
  colB: readonly [number, number, number, number],
): void {
  // Triangle 1: A+, A-, B+
  pushVertex(out, ax, ay, apx, apy, colA);
  pushVertex(out, ax, ay, -apx, -apy, colA);
  pushVertex(out, bx, by, bpx, bpy, colB);
  // Triangle 2: A-, B-, B+
  pushVertex(out, ax, ay, -apx, -apy, colA);
  pushVertex(out, bx, by, -bpx, -bpy, colB);
  pushVertex(out, bx, by, bpx, bpy, colB);
}

function pushVertex(
  out: number[],
  lon: number,
  lat: number,
  px: number,
  py: number,
  col: readonly [number, number, number, number],
): void {
  out.push(lon, lat, px, py, col[0], col[1], col[2], col[3]);
}

function clamp01(v: number): number {
  return Math.max(0, Math.min(1, v));
}
