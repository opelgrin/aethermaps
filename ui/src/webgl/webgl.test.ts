import { describe, expect, it } from "vitest";

import { OCEAN_TINT_STOPS, SEA_ICE_THRESHOLD_C, SST_ICE_RGB } from "../lib/palette.generated";
import {
  globePositionFromLatLon,
  latLonToScreen2D,
  latLonToScreen3D,
  screenToLatLon2D,
  screenToLatLon3D,
  wrapLonDeg,
} from "./camera";
import { buildGlobeSphereMesh } from "./globeMesh";
import { buildLayerLut, LUT_WIDTH } from "./luts";
import { GLOBE_3D_FRAG, SURFACE_2D_FRAG } from "./shaders";
import {
  buildRiverRibbonGeometry,
  buildStreamlineGeometry,
  OVERLAY_VERTEX_STRIDE,
} from "./streamlines";
import { DEFAULT_CAMERA_2D, DEFAULT_CAMERA_3D } from "./types";

describe("WebGL2 2D/3D camera math", () => {
  it("wraps longitudes seamlessly across ±180° in 2D pan/pick", () => {
    expect(wrapLonDeg(185)).toBeCloseTo(-175, 5);
    expect(wrapLonDeg(-190)).toBeCloseTo(170, 5);

    const pannedCam = { centerLon: 175, centerLat: 10, zoom: 2.0 };
    const rightHit = screenToLatLon2D(0.75, 0.5, 2.0, pannedCam);
    expect(rightHit.inside).toBe(true);
    expect(rightHit.lon).toBeLessThan(-100);
    expect(rightHit.lat).toBeCloseTo(10, 4);

    // Round-trip screen -> lat/lon -> screen
    const proj = latLonToScreen2D(rightHit.lat, rightHit.lon, 2.0, pannedCam);
    expect(proj.visible).toBe(true);
    expect(proj.nx).toBeCloseTo(0.75, 4);
    expect(proj.ny).toBeCloseTo(0.5, 4);
  });

  it("maps geographic coordinates onto 3D globe with +Y North and +X East", () => {
    const north = globePositionFromLatLon(90, 0);
    expect(north[1]).toBeCloseTo(1, 5);

    const prime = globePositionFromLatLon(0, 0);
    expect(prime[2]).toBeCloseTo(1, 5);

    const east = globePositionFromLatLon(0, 90);
    expect(east[0]).toBeCloseTo(1, 5);

    const cam = { yaw: 0, pitch: 0, distance: 2.6 };
    const centerHit = screenToLatLon3D(0.5, 0.5, 1.6, cam);
    expect(centerHit.hit).toBe(true);
    expect(centerHit.lat).toBeCloseTo(0, 4);
    expect(centerHit.lon).toBeCloseTo(0, 4);

    const missCorner = screenToLatLon3D(0.01, 0.01, 1.6, cam);
    expect(missCorner.hit).toBe(false);

    // Front point visible, antipode hidden
    expect(latLonToScreen3D(0, 0, 1.6, cam).visible).toBe(true);
    expect(latLonToScreen3D(0, 180, 1.6, cam).visible).toBe(false);
  });

  it("generates a closed unit UV sphere mesh matching universal UV orientation", () => {
    const mesh = buildGlobeSphereMesh(32, 16);
    expect(mesh.vertices.length).toBe(33 * 17 * 5);
    expect(mesh.indices.length).toBe(32 * 16 * 6);
    // North pole at v=0 -> y = +1
    expect(mesh.vertices[1]).toBeCloseTo(1, 5);
    // South pole at v=1 -> y = -1
    const lastRowStart = 16 * 33 * 5;
    expect(mesh.vertices[lastRowStart + 1]).toBeCloseTo(-1, 5);
  });
});

describe("WebGL2 LUTs and GPU overlay geometry", () => {
  it("keeps elevation sea-level LUT sharp at the 0 m midpoint split", () => {
    const lut = buildLayerLut("elevation", false);
    expect(lut.mode).toBe(0);
    expect(lut.lutRgba.length).toBe(LUT_WIDTH * 4);
    // Texel 127 (just below 0m) should be coastal ocean blue-dominant; texel 128 (>= 0m) lowland green-dominant
    const bBelow = lut.lutRgba[127 * 4 + 2] ?? 0;
    const rBelow = lut.lutRgba[127 * 4] ?? 0;
    const gAbove = lut.lutRgba[128 * 4 + 1] ?? 0;
    const bAbove = lut.lutRgba[128 * 4 + 2] ?? 0;
    expect(bBelow).toBeGreaterThan(rBelow);
    expect(gAbove).toBeGreaterThan(bAbove);
  });

  it("builds valid river ribbons and RK2 streamlines with finite vertices", () => {
    const riverVerts = buildRiverRibbonGeometry({
      min_discharge_m3ps: 500,
      max_discharge_m3ps: 25000,
      polylines: [
        {
          vertices: [
            [0, 10, 800],
            [2, 9, 4500],
            [4, 8, 18000],
          ],
        },
      ],
    });
    expect(riverVerts.length).toBe(2 * 6 * OVERLAY_VERTEX_STRIDE);
    expect(Array.from(riverVerts).every((v) => Number.isFinite(v))).toBe(true);

    // Uniform eastward zonal wind field (10 m/s)
    const w = 36;
    const h = 18;
    const u = new Float32Array(w * h).fill(10);
    const v = new Float32Array(w * h).fill(0);
    const streamVerts = buildStreamlineGeometry(u, v, w, h, { kind: "wind" });
    expect(streamVerts.length).toBeGreaterThan(0);
    expect(streamVerts.length % (3 * OVERLAY_VERTEX_STRIDE)).toBe(0);
    expect(Array.from(streamVerts).every((val) => Number.isFinite(val))).toBe(true);

    // Keep default camera constants sanity-checked
    expect(DEFAULT_CAMERA_2D.zoom).toBe(1);
    expect(DEFAULT_CAMERA_3D.distance).toBeGreaterThan(1.5);
  });

  it("generates GLSL surface shaders directly from palette.generated.ts constants", () => {
    const iceVec = `vec3(${(SST_ICE_RGB[0] / 255).toFixed(6)}, ${(SST_ICE_RGB[1] / 255).toFixed(6)}, ${(SST_ICE_RGB[2] / 255).toFixed(6)})`;
    for (const src of [SURFACE_2D_FRAG, GLOBE_3D_FRAG]) {
      expect(src).toContain(`val <= ${SEA_ICE_THRESHOLD_C}`);
      expect(src).toContain(`color = ${iceVec};`);
      for (const [depth, rgb] of OCEAN_TINT_STOPS) {
        const vec = `vec3(${(rgb[0] / 255).toFixed(6)}, ${(rgb[1] / 255).toFixed(6)}, ${(rgb[2] / 255).toFixed(6)})`;
        expect(src).toContain(`${depth}.0`);
        expect(src).toContain(vec);
      }
    }
  });
});
