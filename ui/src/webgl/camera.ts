import type { Camera2D, Camera3D, ViewMode } from "./types";

const DEG_TO_RAD = Math.PI / 180;
const RAD_TO_DEG = 180 / Math.PI;
const FOV_Y_RAD = 42 * DEG_TO_RAD;

// Interactive camera limits shared by the 2D editor and 3D globe (and their bookmark round-trips).
const ZOOM_2D_MIN = 0.85;
const ZOOM_2D_MAX = 16;
const DISTANCE_3D_MIN = 1.32;
const DISTANCE_3D_MAX = 4.8;
/** `zoom2D ≈ ZOOM_DISTANCE_K / distance3D` keeps 2D ↔ 3D framing visually consistent. */
const ZOOM_DISTANCE_K = 2.75;

export function clampZoom2D(zoom: number): number {
  return Math.max(ZOOM_2D_MIN, Math.min(ZOOM_2D_MAX, zoom));
}

export function clampDistance3D(distance: number): number {
  return Math.max(DISTANCE_3D_MIN, Math.min(DISTANCE_3D_MAX, distance));
}

/** Equivalent 2D zoom for a 3D globe camera distance. */
export function zoomFromDistance3D(distance: number): number {
  return clampZoom2D(ZOOM_DISTANCE_K / Math.max(distance, 0.5));
}

/** Equivalent 3D globe camera distance for a 2D zoom. */
export function distanceFromZoom2D(zoom: number): number {
  return clampDistance3D(ZOOM_DISTANCE_K / zoom);
}

export function wrapLonDeg(lonDeg: number): number {
  const shifted = ((((lonDeg + 180) % 360) + 360) % 360) - 180;
  return shifted >= 180 ? -180 : shifted;
}

/** Index of the raster cell that holds a point, in a grid of `width` by `height` cells. */
export function cellIndexAt(
  width: number,
  height: number,
  { lat, lon }: { lat: number; lon: number },
): number {
  const x = Math.min(width - 1, Math.floor(((wrapLonDeg(lon) + 180) / 360) * width));
  const y = Math.max(0, Math.min(height - 1, Math.floor(((90 - lat) / 180) * height)));
  return y * width + x;
}

export function clampLatDeg(latDeg: number, limit = 89.999): number {
  return Math.max(-limit, Math.min(limit, latDeg));
}

/**
 * Visible half-extents `(halfLonDeg, halfLatDeg)` of the 2D equirectangular viewport.
 * At `zoom = 1`, the full `360° × 180°` world fits inside the viewport with slight margin.
 */
export function worldHalfSpan2D(
  aspect: number,
  zoom: number,
): { halfLonDeg: number; halfLatDeg: number } {
  const safeAspect = Math.max(0.1, aspect);
  const safeZoom = Math.max(0.5, Math.min(24, zoom));
  const worldAspect = 2.0;
  const padding = 1.03;

  if (safeAspect >= worldAspect) {
    const halfLatDeg = (90 * padding) / safeZoom;
    const halfLonDeg = halfLatDeg * safeAspect;
    return { halfLonDeg, halfLatDeg };
  }
  const halfLonDeg = (180 * padding) / safeZoom;
  const halfLatDeg = halfLonDeg / safeAspect;
  return { halfLonDeg, halfLatDeg };
}

/**
 * Converts normalized screen coordinates `(nx, ny)` in `[0, 1]` (`ny = 0` top / North)
 * to wrapped geographic `(lat, lon)` degrees on the 2D seamless-wrap equirectangular map.
 */
export function screenToLatLon2D(
  nx: number,
  ny: number,
  aspect: number,
  cam: Camera2D,
): { lat: number; lon: number; inside: boolean } {
  const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, cam.zoom);
  const ndcX = nx * 2 - 1;
  const ndcY = 1 - ny * 2;
  const rawLat = cam.centerLat + ndcY * halfLatDeg;
  const rawLon = cam.centerLon + ndcX * halfLonDeg;
  const inside = rawLat >= -90 && rawLat <= 90;
  return {
    lat: clampLatDeg(rawLat, 90),
    lon: wrapLonDeg(rawLon),
    inside,
  };
}

/**
 * Converts `(lonDeg, latDeg)` to normalized screen coordinates `[nx, ny]` in `[0, 1]`
 * for overlaying DOM markers (e.g. pinned cell cursor) on the 2D canvas.
 */
export function latLonToScreen2D(
  latDeg: number,
  lonDeg: number,
  aspect: number,
  cam: Camera2D,
): { nx: number; ny: number; visible: boolean } {
  const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, cam.zoom);
  // Pick the horizontal wrap copy closest to camera center.
  const dLon = wrapLonDeg(lonDeg - cam.centerLon);
  const ndcX = dLon / halfLonDeg;
  const ndcY = (latDeg - cam.centerLat) / halfLatDeg;
  const nx = (ndcX + 1) * 0.5;
  const ny = (1 - ndcY) * 0.5;
  const visible = nx >= -0.05 && nx <= 1.05 && ny >= -0.05 && ny <= 1.05;
  return { nx, ny, visible };
}

/**
 * Projects `(latDeg, lonDeg)` onto a 3D sphere of radius `radius`:
 * - `+Y` = North Pole (`+90°`)
 * - `+Z` = Prime Meridian (`0° lon, 0° lat`)
 * - `+X` = `+90°E` (East is to the right when facing Prime Meridian)
 */
export function globePositionFromLatLon(
  latDeg: number,
  lonDeg: number,
  radius = 1.0,
): [number, number, number] {
  const lat = latDeg * DEG_TO_RAD;
  const lon = lonDeg * DEG_TO_RAD;
  const cosLat = Math.cos(lat);
  return [
    radius * cosLat * Math.sin(lon),
    radius * Math.sin(lat),
    radius * cosLat * Math.cos(lon),
  ];
}

export function cameraPosition3D(cam: Camera3D): [number, number, number] {
  const cosPitch = Math.cos(cam.pitch);
  return [
    cam.distance * cosPitch * Math.sin(cam.yaw),
    cam.distance * Math.sin(cam.pitch),
    cam.distance * cosPitch * Math.cos(cam.yaw),
  ];
}

interface OrbitBasis3D {
  eye: [number, number, number];
  right: [number, number, number];
  up: [number, number, number];
  forward: [number, number, number];
}

function orbitBasis3D(cam: Camera3D): OrbitBasis3D {
  const eye = cameraPosition3D(cam);
  const invLen = 1 / Math.hypot(eye[0], eye[1], eye[2]);
  // Forward points from eye toward origin (0,0,0).
  const forward: [number, number, number] = [
    -eye[0] * invLen,
    -eye[1] * invLen,
    -eye[2] * invLen,
  ];
  // right = normalize(cross(forward, worldUp(0, 1, 0))) = normalize((-fz, 0, fx))
  const rx = -forward[2];
  const rz = forward[0];
  const rLen = Math.hypot(rx, rz);
  const right: [number, number, number] =
    rLen > 1e-6 ? [rx / rLen, 0, rz / rLen] : [1, 0, 0];
  // up = cross(right, forward)
  const up: [number, number, number] = [
    right[1] * forward[2] - right[2] * forward[1],
    right[2] * forward[0] - right[0] * forward[2],
    right[0] * forward[1] - right[1] * forward[0],
  ];
  return { eye, right, up, forward };
}

/** Length on the globe covered by one pixel in the middle of a 3D view (`deg`). */
export function degreesPerPixel3D(heightPx: number, distance: number): number {
  const spanRad = 2 * Math.tan(FOV_Y_RAD * 0.5) * (distance - 1);
  return (spanRad * RAD_TO_DEG) / Math.max(heightPx, 1);
}

/** Length on the globe covered by one CSS pixel in the middle of the view (`deg`). */
export function degreesPerPixel(
  viewMode: ViewMode,
  widthPx: number,
  heightPx: number,
  cam2d: Camera2D,
  cam3d: Camera3D,
): number {
  if (viewMode === "2d") {
    return (2 * worldHalfSpan2D(widthPx / heightPx, cam2d.zoom).halfLatDeg) / heightPx;
  }
  return degreesPerPixel3D(heightPx, cam3d.distance);
}

/**
 * Column-major 4×4 view-projection matrix for the 3D orbit globe camera.
 */
export function buildViewProjMatrix3D(aspect: number, cam: Camera3D): Float32Array {
  const safeAspect = Math.max(0.1, aspect);
  const { eye, right, up, forward } = orbitBasis3D(cam);

  // View matrix (column-major): rows are right, up, -forward
  const zAxis: [number, number, number] = [-forward[0], -forward[1], -forward[2]];
  const tx = -(right[0] * eye[0] + right[1] * eye[1] + right[2] * eye[2]);
  const ty = -(up[0] * eye[0] + up[1] * eye[1] + up[2] * eye[2]);
  const tz = -(zAxis[0] * eye[0] + zAxis[1] * eye[1] + zAxis[2] * eye[2]);

  const view = new Float32Array([
    right[0],
    up[0],
    zAxis[0],
    0,
    right[1],
    up[1],
    zAxis[1],
    0,
    right[2],
    up[2],
    zAxis[2],
    0,
    tx,
    ty,
    tz,
    1,
  ]);

  const near = 0.05;
  const far = 30.0;
  const f = 1.0 / Math.tan(FOV_Y_RAD * 0.5);
  const nf = 1.0 / (near - far);

  const proj = new Float32Array([
    f / safeAspect,
    0,
    0,
    0,
    0,
    f,
    0,
    0,
    0,
    0,
    (far + near) * nf,
    -1,
    0,
    0,
    2 * far * near * nf,
    0,
  ]);

  return multiplyMat4(proj, view);
}

/**
 * Analytic ray-sphere picking on the unit 3D globe (`radius = 1.0`).
 */
export function screenToLatLon3D(
  nx: number,
  ny: number,
  aspect: number,
  cam: Camera3D,
): { lat: number; lon: number; hit: boolean } {
  const safeAspect = Math.max(0.1, aspect);
  const { eye, right, up, forward } = orbitBasis3D(cam);

  const ndcX = nx * 2 - 1;
  const ndcY = 1 - ny * 2;
  const tanHalfFov = Math.tan(FOV_Y_RAD * 0.5);

  const dx = forward[0] + right[0] * ndcX * tanHalfFov * safeAspect + up[0] * ndcY * tanHalfFov;
  const dy = forward[1] + right[1] * ndcX * tanHalfFov * safeAspect + up[1] * ndcY * tanHalfFov;
  const dz = forward[2] + right[2] * ndcX * tanHalfFov * safeAspect + up[2] * ndcY * tanHalfFov;
  const dLen = Math.hypot(dx, dy, dz);
  const dir: [number, number, number] = [dx / dLen, dy / dLen, dz / dLen];

  // Solve |eye + t * dir|^2 = 1
  const b = eye[0] * dir[0] + eye[1] * dir[1] + eye[2] * dir[2];
  const c = eye[0] * eye[0] + eye[1] * eye[1] + eye[2] * eye[2] - 1.0;
  const disc = b * b - c;
  if (disc < 0) {
    return { lat: 0, lon: 0, hit: false };
  }
  const t = -b - Math.sqrt(disc);
  if (t <= 0) {
    return { lat: 0, lon: 0, hit: false };
  }
  const hx = eye[0] + t * dir[0];
  const hy = eye[1] + t * dir[1];
  const hz = eye[2] + t * dir[2];

  const lat = Math.asin(Math.max(-1, Math.min(1, hy))) * RAD_TO_DEG;
  const lon = Math.atan2(hx, hz) * RAD_TO_DEG;
  return { lat, lon: wrapLonDeg(lon), hit: true };
}

/**
 * Projects a geographic `(latDeg, lonDeg)` point onto normalized 3D screen coordinates `(nx, ny)`,
 * returning `visible = false` when the point lies on the far hemisphere of the globe.
 */
export function latLonToScreen3D(
  latDeg: number,
  lonDeg: number,
  aspect: number,
  cam: Camera3D,
): { nx: number; ny: number; visible: boolean } {
  const pos = globePositionFromLatLon(latDeg, lonDeg, 1.004);
  const eye = cameraPosition3D(cam);
  const toEyeX = eye[0] - pos[0];
  const toEyeY = eye[1] - pos[1];
  const toEyeZ = eye[2] - pos[2];
  // Front-facing hemisphere check: dot(normal, toEye) > 0
  const facing = pos[0] * toEyeX + pos[1] * toEyeY + pos[2] * toEyeZ > 0.02;
  if (!facing) {
    return { nx: -1, ny: -1, visible: false };
  }
  return projectToScreen(buildViewProjMatrix3D(aspect, cam), pos);
}

/** Normalized screen coordinates of a point in space, and whether they are within the view. */
export function projectToScreen(
  vp: Float32Array,
  pos: readonly [number, number, number],
): { nx: number; ny: number; visible: boolean } {
  const cx = (vp[0] ?? 0) * pos[0] + (vp[4] ?? 0) * pos[1] + (vp[8] ?? 0) * pos[2] + (vp[12] ?? 0);
  const cy = (vp[1] ?? 0) * pos[0] + (vp[5] ?? 0) * pos[1] + (vp[9] ?? 0) * pos[2] + (vp[13] ?? 0);
  const cw = (vp[3] ?? 0) * pos[0] + (vp[7] ?? 0) * pos[1] + (vp[11] ?? 0) * pos[2] + (vp[15] ?? 0);
  if (cw <= 1e-6) {
    return { nx: -1, ny: -1, visible: false };
  }
  const ndcX = cx / cw;
  const ndcY = cy / cw;
  const nx = (ndcX + 1) * 0.5;
  const ny = (1 - ndcY) * 0.5;
  return { nx, ny, visible: nx >= 0 && nx <= 1 && ny >= 0 && ny <= 1 };
}

function multiplyMat4(a: Float32Array, b: Float32Array): Float32Array {
  const out = new Float32Array(16);
  for (let col = 0; col < 4; col++) {
    for (let row = 0; row < 4; row++) {
      let sum = 0;
      for (let k = 0; k < 4; k++) {
        sum += (a[k * 4 + row] ?? 0) * (b[col * 4 + k] ?? 0);
      }
      out[col * 4 + row] = sum;
    }
  }
  return out;
}
