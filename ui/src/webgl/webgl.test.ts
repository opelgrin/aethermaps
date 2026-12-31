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
import { classificationTexels } from "./classification";
import { floatMipmaps, patchFloatMipmaps } from "./floatMipmaps";
import { buildGlobeSphereMesh } from "./globeMesh";
import { buildLayerLut, LUT_WIDTH } from "./luts";
import { MapRenderer } from "./MapRenderer";
import { GLOBE_3D_FRAG, SURFACE_2D_FRAG } from "./shaders";
import { buildWorldRiverMesh, REGION_RIVER_STRIDE } from "./regionRivers";
import {
  buildStreamlineGeometry,
  OVERLAY_VERTEX_STRIDE,
} from "./streamlines";
import {
  clampTextureDims,
  downsampleFloat32Raster,
  downsampleFloat32SubRect,
  downsampleUint8Raster,
} from "./textureScale";
import { DEFAULT_CAMERA_2D, DEFAULT_CAMERA_3D, DEFAULT_OVERLAY_OPTIONS } from "./types";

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
    const riverMesh = buildWorldRiverMesh({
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
    expect(riverMesh.vertices.length).toBe(3 * 2 * REGION_RIVER_STRIDE);
    expect(riverMesh.indices.length).toBe(2 * 6);
    expect(Array.from(riverMesh.vertices).every((v) => Number.isFinite(v))).toBe(true);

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

  it.each([
    ["wind", 10],
    ["wind", -10],
    ["ocean", 0.4],
    ["ocean", -0.4],
  ] as const)("draws %s streamlines at %f m/s unbroken across the antimeridian", (kind, speed) => {
    const w = 36;
    const h = 18;
    const u = new Float32Array(w * h).fill(speed);
    const v = new Float32Array(w * h);
    const verts = buildStreamlineGeometry(u, v, w, h, { kind });

    // Zonal flow looks the same from every longitude, so every line must have the same
    // number of ribbon triangles before its arrowhead (whose first vertex has no perp offset).
    const triangleStride = 3 * OVERLAY_VERTEX_STRIDE;
    const ribbonTriangles = new Set<number>();
    let run = 0;
    let maxAbsLon = 0;
    let maxSpanDeg = 0;
    for (let i = 0; i < verts.length; i += triangleStride) {
      const lons = [0, 1, 2].map((k) => verts[i + k * OVERLAY_VERTEX_STRIDE] ?? NaN);
      maxAbsLon = Math.max(maxAbsLon, ...lons.map(Math.abs));
      maxSpanDeg = Math.max(maxSpanDeg, Math.max(...lons) - Math.min(...lons));
      if (verts[i + 2] === 0 && verts[i + 3] === 0) {
        ribbonTriangles.add(run);
        run = 0;
      } else {
        run += 1;
      }
    }
    expect(run).toBe(0);
    expect(ribbonTriangles.size).toBe(1);
    expect(maxAbsLon).toBeGreaterThan(180);
    expect(maxSpanDeg).toBeLessThan(10);
  });

  it("generates GLSL surface shaders directly from palette.generated.ts constants", () => {
    const iceVec = `vec3(${(SST_ICE_RGB[0] / 255).toFixed(6)}, ${(SST_ICE_RGB[1] / 255).toFixed(6)}, ${(SST_ICE_RGB[2] / 255).toFixed(6)})`;
    for (const src of [SURFACE_2D_FRAG, GLOBE_3D_FRAG]) {
      expect(src).toContain(`val <= ${SEA_ICE_THRESHOLD_C}`);
      expect(src).toContain(`color = ${iceVec};`);
      expect(src).toContain("uniform ivec2 u_lakeSize;");
      for (const [depth, rgb] of OCEAN_TINT_STOPS) {
        const vec = `vec3(${(rgb[0] / 255).toFixed(6)}, ${(rgb[1] / 255).toFixed(6)}, ${(rgb[2] / 255).toFixed(6)})`;
        expect(src).toContain(`${depth}.0`);
        expect(src).toContain(vec);
      }
    }
  });
});

interface MockGlCalls {
  texImages: { width: number; height: number; internalFormat: number }[];
  texSubImages: { x: number; y: number; width: number; height: number }[];
  texFilters: number[];
  uniforms1i: Map<string, number>;
  clearColors: [number, number, number, number][];
}

function createMockWebGL2(opts: { maxTextureSize: number; floatLinear: boolean }): {
  canvas: HTMLCanvasElement;
  calls: MockGlCalls;
} {
  const calls: MockGlCalls = {
    texImages: [],
    texSubImages: [],
    texFilters: [],
    uniforms1i: new Map(),
    clearColors: [],
  };
  let nextId = 1;
  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    LINK_STATUS: 0x8b82,
    COMPILE_STATUS: 0x8b81,
    ARRAY_BUFFER: 0x8892,
    ELEMENT_ARRAY_BUFFER: 0x8893,
    STATIC_DRAW: 0x88e4,
    FLOAT: 0x1406,
    UNSIGNED_BYTE: 0x1401,
    UNSIGNED_INT: 0x1405,
    TEXTURE_2D: 0x0de1,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    REPEAT: 0x2901,
    CLAMP_TO_EDGE: 0x812f,
    LINEAR: 0x2601,
    NEAREST: 0x2600,
    NEAREST_MIPMAP_NEAREST: 0x2700,
    LINEAR_MIPMAP_LINEAR: 0x2703,
    UNPACK_ALIGNMENT: 0x0cf5,
    RGBA8: 0x8058,
    RGBA: 0x1908,
    R32F: 0x822e,
    RG_INTEGER: 0x8228,
    RG8UI: 0x8238,
    R8UI: 0x8232,
    RED: 0x1903,
    RED_INTEGER: 0x8d94,
    MAX_TEXTURE_SIZE: 0x0d33,
    MAX_VIEWPORT_DIMS: 0x0d3a,
    MAX_RENDERBUFFER_SIZE: 0x84e8,
    TEXTURE0: 0x84c0,
    TEXTURE1: 0x84c1,
    TEXTURE2: 0x84c2,
    TEXTURE3: 0x84c3,
    TEXTURE4: 0x84c4,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    DEPTH_TEST: 0x0b71,
    CULL_FACE: 0x0b44,
    BLEND: 0x0be2,
    SRC_ALPHA: 0x0302,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    TRIANGLES: 0x0004,
    getExtension: (name: string) =>
      name === "OES_texture_float_linear" && opts.floatLinear ? {} : null,
    getParameter: (pname: number) => pname === 0x0d3a ? new Int32Array([4096, 4096]) : opts.maxTextureSize,
    createShader: () => ({ id: nextId++ }),
    shaderSource: () => undefined,
    compileShader: () => undefined,
    getShaderParameter: () => true,
    deleteShader: () => undefined,
    createProgram: () => ({ id: nextId++ }),
    attachShader: () => undefined,
    linkProgram: () => undefined,
    getProgramParameter: () => true,
    deleteProgram: () => undefined,
    getUniformLocation: (_prog: unknown, name: string) => ({ name }),
    createVertexArray: () => ({ id: nextId++ }),
    bindVertexArray: () => undefined,
    deleteVertexArray: () => undefined,
    createBuffer: () => ({ id: nextId++ }),
    bindBuffer: () => undefined,
    bufferData: () => undefined,
    deleteBuffer: () => undefined,
    enableVertexAttribArray: () => undefined,
    vertexAttribPointer: () => undefined,
    createTexture: () => ({ id: nextId++ }),
    bindTexture: () => undefined,
    deleteTexture: () => undefined,
    activeTexture: () => undefined,
    pixelStorei: () => undefined,
    texParameteri: (_target: number, pname: number, param: number) => {
      if (pname === 0x2801 || pname === 0x2800) {
        calls.texFilters.push(param);
      }
    },
    texImage2D: (
      _target: number,
      _level: number,
      internalFormat: number,
      width: number,
      height: number,
    ) => {
      calls.texImages.push({ width, height, internalFormat });
    },
    texSubImage2D: (
      _target: number,
      _level: number,
      x: number,
      y: number,
      width: number,
      height: number,
    ) => {
      calls.texSubImages.push({ x, y, width, height });
    },
    isContextLost: () => false,
    viewport: () => undefined,
    clearColor: (r: number, g: number, b: number, a: number) => {
      calls.clearColors.push([r, g, b, a]);
    },
    clear: () => undefined,
    disable: () => undefined,
    enable: () => undefined,
    blendFunc: () => undefined,
    useProgram: () => undefined,
    uniform1i: (loc: { name: string } | null, value: number) => {
      if (loc) calls.uniforms1i.set(loc.name, value);
    },
    uniform1f: () => undefined,
    uniform2i: () => undefined,
    uniform2f: () => undefined,
    uniform3f: () => undefined,
    drawArrays: () => undefined,
  };
  const canvas = {
    getContext: (type: string) => (type === "webgl2" ? gl : null),
  } as unknown as HTMLCanvasElement;
  return { canvas, calls };
}

describe("continuous display mipmaps", () => {
  it.each([[16, 8], [15, 7], [1, 9]])("matches a rebuild after brush patches on %ix%i", (width, height) => {
    const data = Float32Array.from({ length: width * height }, (_, i) => i % 7);
    const levels = floatMipmaps({ data: data.slice(), width, height });
    for (const x of [0, width - 1, Math.floor(width / 2)]) {
      const y = height - 2;
      data[y * width + x] = 900;
      data[(y + 1) * width + x] = -500;
      patchFloatMipmaps(levels, { x, y, width: 1, height: 2, data: new Float32Array([900, -500]) });
      expect(levels).toEqual(floatMipmaps({ data, width, height }));
    }
    const mean = data.reduce((a, b) => a + b, 0) / data.length;
    expect(levels.at(-1)?.data[0]).toBeCloseTo(mean, 4);
  });
});

describe("WebGL2 MAX_TEXTURE_SIZE guard and float-linear fallback", () => {
  it("clamps oversized rasters and preserves categorical IDs and dirty sub-rects", () => {
    expect(clampTextureDims(2048, 1024, 4096)).toEqual({
      srcWidth: 2048,
      srcHeight: 1024,
      texWidth: 2048,
      texHeight: 1024,
      downscaled: false,
    });
    expect(clampTextureDims(4096, 2048, 2048)).toEqual({
      srcWidth: 4096,
      srcHeight: 2048,
      texWidth: 2048,
      texHeight: 1024,
      downscaled: true,
    });

    // 4x2 float grid -> 2x1 box averages
    const fSrc = new Float32Array([10, 20, 100, 200, 30, 40, 300, 400]);
    const fDown = downsampleFloat32Raster(fSrc, 4, 2, 2, 1);
    expect(Array.from(fDown)).toEqual([25, 250]);

    // Dirty sub-rect matches the corresponding full-downsampled texel
    const patched = new Float32Array(fSrc);
    patched[0] = 50;
    const sub = downsampleFloat32SubRect(patched, 4, 2, 2, 1, 0, 0, 2, 2);
    expect(sub.x).toBe(0);
    expect(sub.y).toBe(0);
    expect(sub.width).toBe(1);
    expect(sub.height).toBe(1);
    expect(sub.data[0]).toBe(35);

    // Categorical uint8 downsampling never invents fractional/interpolated class IDs
    const uSrc = new Uint8Array([1, 1, 14, 14, 1, 1, 14, 14]);
    const uDown = downsampleUint8Raster(uSrc, 4, 2, 2, 1);
    expect(Array.from(uDown)).toEqual([1, 14]);
  });

  it("clamps oversized uploads inside MapRenderer and handles missing OES_texture_float_linear", () => {
    const { canvas, calls } = createMockWebGL2({ maxTextureSize: 128, floatLinear: false });
    const renderer = new MapRenderer(canvas);
    expect(renderer.getGpuCapabilities()).toEqual({
      maxCanvasSize: 128,
      maxTextureSize: 128,
      floatLinearSupported: false,
    });
    // Initial R32F textures must use NEAREST when OES_texture_float_linear is absent.
    expect(calls.texFilters.slice(0, 4)).toEqual([0x2700, 0x2600, 0x2700, 0x2600]);

    // Upload a 256x128 world onto a 128-limited GPU -> clamped to 128x64.
    const elev = new Float32Array(256 * 128).fill(500);
    renderer.setElevation(new Uint8Array(elev.buffer), 256, 128);
    expect(calls.texImages.slice(-8).map(({ width, height }) => [width, height])).toEqual([
      [128, 64], [64, 32], [32, 16], [16, 8], [8, 4], [4, 2], [2, 1], [1, 1],
    ]);

    // Dirty rect update maps cleanly into the clamped 128x64 texture without exceeding bounds.
    const patch = new Float32Array(16 * 16).fill(900);
    renderer.updateElevationRect(10, 12, 16, 16, patch, elev);
    expect(calls.texSubImages).toHaveLength(8);
    expect(calls.texSubImages[0]).toEqual({ x: 5, y: 6, width: 8, height: 8 });
    expect(calls.texSubImages.at(-1)).toEqual({ x: 0, y: 0, width: 1, height: 1 });

    // Render sets u_floatLinear = 0 for manual shader bilinear fallback and respects theme backdrop.
    renderer.render("2d", 640, 320, DEFAULT_CAMERA_2D, DEFAULT_CAMERA_3D, DEFAULT_OVERLAY_OPTIONS);
    expect(calls.uniforms1i.get("u_floatLinear")).toBe(0);
    expect(calls.clearColors[calls.clearColors.length - 1]?.[0] ?? 1).toBeLessThan(0.1);

    renderer.render(
      "2d",
      640,
      320,
      DEFAULT_CAMERA_2D,
      DEFAULT_CAMERA_3D,
      DEFAULT_OVERLAY_OPTIONS,
      "light",
    );
    expect(calls.clearColors[calls.clearColors.length - 1]?.[0] ?? 0).toBeGreaterThan(0.8);
    renderer.dispose();
  });
});

describe("classification neighbourhoods", () => {
  it("preserves every ID, ignores ocean and wraps horizontally only", () => {
    const ids = new Uint8Array([
      255, 255, 0, 0, 1,
      255, 0, 0, 0, 1,
      2, 2, 2, 2, 2,
    ]);
    const texels = classificationTexels(ids, 5, 3);
    expect(texels.filter((_, i) => i % 2 === 0)).toEqual(ids);
    expect([...texels.filter((_, i) => i % 2 === 1)]).toEqual([
      0, 1, 0, 0, 0,
      0, 0, 0, 0, 0,
      0, 0, 1, 0, 0,
    ]);
  });
});
