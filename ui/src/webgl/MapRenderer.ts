import type { PoliticalMap, RiverNetwork } from "../bridge";
import { rasterAsFloat32 } from "../bridge";
import { FAINTEST_RIVER_M3PS, FAINTEST_RIVER_POWER } from "../lib/engine.generated";
import { KM_PER_DEG } from "../lib/globe";
import type { ResolvedTheme } from "../lib/theme";
import {
  buildViewProjMatrix3D,
  cameraPosition3D,
  degreesPerPixel3D,
  worldHalfSpan2D,
} from "./camera";
import {
  compileProgram,
  createQuad,
  openContext,
  resolveUniforms,
  surfacePrograms,
  type SurfaceSampling,
  type UniformLocations,
} from "./glResources";
import { buildGlobeSphereMesh } from "./globeMesh";
import { POLITICAL_UNIFORMS, PoliticalLineLayer } from "./politicalLineLayer";
import { buildPoliticalLines, buildSelectionOutline } from "./politicalLines";
import { buildWorldRiverMesh, REGION_RIVER_STRIDE } from "./regionRivers";
import {
  GLOBE_3D_FRAG,
  GLOBE_3D_VERT,
  OVERLAY_2D_VERT,
  OVERLAY_3D_VERT,
  OVERLAY_FRAG,
  POLITICAL_LINE_2D_VERT,
  POLITICAL_LINE_3D_VERT,
  POLITICAL_LINE_FRAG,
  REGION_RIVER_FRAG,
  SURFACE_2D_FRAG,
  SURFACE_2D_VERT,
  WORLD_RIVER_2D_VERT,
  WORLD_RIVER_3D_VERT,
} from "./shaders";
import {
  createRibbonBuffer,
  deleteRibbonBuffer,
  EMPTY_MESH,
  uploadRibbons,
  type RibbonBuffer,
} from "./ribbons";
import { buildStreamlineGeometry, OVERLAY_VERTEX_STRIDE } from "./streamlines";
import {
  SHARED_SURFACE_UNIFORMS,
  SurfaceTextures,
  THEME_PALETTES,
  type GpuCapabilities,
} from "./SurfaceTextures";
import type { Camera2D, Camera3D, OverlayOptions, ViewMode } from "./types";

interface OverlayBuffer {
  vao: WebGLVertexArrayObject;
  vbo: WebGLBuffer;
  vertexCount: number;
}

const SURFACE_2D_UNIFORMS = [
  ...SHARED_SURFACE_UNIFORMS,
  "u_centerDeg",
  "u_halfSpanDeg",
  "u_backdropColor",
  "u_frameBorderColor",
] as const;
const GLOBE_3D_UNIFORMS = [
  ...SHARED_SURFACE_UNIFORMS,
  "u_viewProj",
  "u_cameraPos",
  "u_isLightTheme",
] as const;

const OVERLAY_2D_UNIFORMS = ["u_centerDeg", "u_halfSpanDeg", "u_lonShift", "u_widthScale"] as const;
const OVERLAY_3D_UNIFORMS = ["u_viewProj", "u_radius", "u_widthScale"] as const;
const RIVER_2D_UNIFORMS = [
  "u_centerDeg",
  "u_halfSpanDeg",
  "u_lonShift",
  "u_kmPerPx",
  "u_faintestM3ps",
] as const;
const RIVER_3D_UNIFORMS = ["u_viewProj", "u_radius", "u_kmPerPx", "u_faintestM3ps"] as const;
const POLITICAL_2D_UNIFORMS = [
  ...POLITICAL_UNIFORMS,
  "u_centerDeg",
  "u_halfSpanDeg",
  "u_lonShift",
] as const;
const POLITICAL_3D_UNIFORMS = [...POLITICAL_UNIFORMS, "u_viewProj", "u_radius"] as const;

type Overlay2DUniforms = UniformLocations<typeof OVERLAY_2D_UNIFORMS>;
type Overlay3DUniforms = UniformLocations<typeof OVERLAY_3D_UNIFORMS>;
type River2DUniforms = UniformLocations<typeof RIVER_2D_UNIFORMS>;
type River3DUniforms = UniformLocations<typeof RIVER_3D_UNIFORMS>;
type Political2DUniforms = UniformLocations<typeof POLITICAL_2D_UNIFORMS>;
type Political3DUniforms = UniformLocations<typeof POLITICAL_3D_UNIFORMS>;

/**
 * Single-context WebGL2 renderer powering both the seamless-wrap 2D equirectangular editor
 * canvas and the 3D WebGL globe using the exact same GPU textures.
 */
export class MapRenderer {
  private readonly gl: WebGL2RenderingContext;
  private readonly textures: SurfaceTextures;

  private readonly surface2D;
  private readonly globe3D;
  private readonly overlay2DProg: WebGLProgram;
  private readonly overlay3DProg: WebGLProgram;
  private readonly river2DProg: WebGLProgram;
  private readonly river3DProg: WebGLProgram;
  private readonly political2DProg: WebGLProgram;
  private readonly political3DProg: WebGLProgram;

  private readonly overlay2DLocs: Overlay2DUniforms;
  private readonly overlay3DLocs: Overlay3DUniforms;
  private readonly river2DLocs: River2DUniforms;
  private readonly river3DLocs: River3DUniforms;
  private readonly political2DLocs: Political2DUniforms;
  private readonly political3DLocs: Political3DUniforms;

  private readonly quadVao: WebGLVertexArrayObject;
  private readonly quadVbo: WebGLBuffer;

  private readonly globeVao: WebGLVertexArrayObject;
  private readonly globeVbo: WebGLBuffer;
  private readonly globeIbo: WebGLBuffer;
  private readonly globeIndexCount: number;

  private readonly riverBuf: RibbonBuffer;
  private readonly political: PoliticalLineLayer;
  private readonly windBuf: OverlayBuffer;
  private readonly oceanBuf: OverlayBuffer;
  private readonly plateBuf: OverlayBuffer;

  constructor(canvas: HTMLCanvasElement, options?: { preserveDrawingBuffer?: boolean }) {
    const gl = openContext(canvas, options);
    this.gl = gl;
    this.textures = new SurfaceTextures(gl, true);

    this.surface2D = surfacePrograms(gl, SURFACE_2D_VERT, SURFACE_2D_FRAG, SURFACE_2D_UNIFORMS);
    this.globe3D = surfacePrograms(gl, GLOBE_3D_VERT, GLOBE_3D_FRAG, GLOBE_3D_UNIFORMS);
    this.overlay2DProg = compileProgram(gl, OVERLAY_2D_VERT, OVERLAY_FRAG);
    this.overlay3DProg = compileProgram(gl, OVERLAY_3D_VERT, OVERLAY_FRAG);
    this.river2DProg = compileProgram(gl, WORLD_RIVER_2D_VERT, REGION_RIVER_FRAG);
    this.river3DProg = compileProgram(gl, WORLD_RIVER_3D_VERT, REGION_RIVER_FRAG);
    this.political2DProg = compileProgram(gl, POLITICAL_LINE_2D_VERT, POLITICAL_LINE_FRAG);
    this.political3DProg = compileProgram(gl, POLITICAL_LINE_3D_VERT, POLITICAL_LINE_FRAG);

    this.overlay2DLocs = resolveUniforms(gl, this.overlay2DProg, OVERLAY_2D_UNIFORMS);
    this.overlay3DLocs = resolveUniforms(gl, this.overlay3DProg, OVERLAY_3D_UNIFORMS);
    this.river2DLocs = resolveUniforms(gl, this.river2DProg, RIVER_2D_UNIFORMS);
    this.river3DLocs = resolveUniforms(gl, this.river3DProg, RIVER_3D_UNIFORMS);
    this.political2DLocs = resolveUniforms(gl, this.political2DProg, POLITICAL_2D_UNIFORMS);
    this.political3DLocs = resolveUniforms(gl, this.political3DProg, POLITICAL_3D_UNIFORMS);

    const quad = createQuad(gl);
    this.quadVao = quad.vao;
    this.quadVbo = quad.vbo;

    // High-res UV sphere for 3D globe preview
    const mesh = buildGlobeSphereMesh(128, 64);
    const globeVao = gl.createVertexArray();
    const globeVbo = gl.createBuffer();
    const globeIbo = gl.createBuffer();
    if (!globeVao || !globeVbo || !globeIbo) {
      throw new Error("Failed to allocate WebGL2 3D globe buffers");
    }
    this.globeVao = globeVao;
    this.globeVbo = globeVbo;
    this.globeIbo = globeIbo;
    this.globeIndexCount = mesh.indices.length;

    gl.bindVertexArray(this.globeVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.globeVbo);
    gl.bufferData(gl.ARRAY_BUFFER, mesh.vertices, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 5 * 4, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 5 * 4, 3 * 4);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.globeIbo);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, mesh.indices, gl.STATIC_DRAW);
    gl.bindVertexArray(null);

    this.riverBuf = createRibbonBuffer(gl, REGION_RIVER_STRIDE);
    this.political = new PoliticalLineLayer(gl);
    this.windBuf = createOverlayBuffer(gl);
    this.oceanBuf = createOverlayBuffer(gl);
    this.plateBuf = createOverlayBuffer(gl);
  }

  getGpuCapabilities(): GpuCapabilities {
    return this.textures.capabilities;
  }

  setElevation(...args: Parameters<SurfaceTextures["setElevation"]>): void {
    this.textures.setElevation(...args);
  }

  updateElevationRect(...args: Parameters<SurfaceTextures["updateElevationRect"]>): void {
    this.textures.updateElevationRect(...args);
  }

  setDataLayer(...args: Parameters<SurfaceTextures["setDataLayer"]>): void {
    this.textures.setDataLayer(...args);
  }

  setLakeMask(...args: Parameters<SurfaceTextures["setLakeMask"]>): void {
    this.textures.setLakeMask(...args);
  }

  setRivers(network: RiverNetwork | null): void {
    const gl = this.gl;
    if (!network || network.polylines.length === 0) {
      uploadRibbons(gl, this.riverBuf, EMPTY_MESH);
      return;
    }
    uploadRibbons(gl, this.riverBuf, buildWorldRiverMesh(network));
  }

  /** Shows the borders and routes of a political map; `null` removes them. */
  setPoliticalMap(map: PoliticalMap | null): void {
    this.political.setLines(map && buildPoliticalLines(map));
  }

  /** Outlines the given provinces of a political map together. */
  setSelectedProvinces(map: PoliticalMap | null, provinces: readonly number[]): void {
    this.political.setSelection(
      map && provinces.length > 0 ? buildSelectionOutline(map, provinces) : null,
    );
  }

  setWindField(
    uBytes: Uint8Array | null,
    vBytes: Uint8Array | null,
    width: number,
    height: number,
  ): void {
    this.setVectorField(this.windBuf, "wind", uBytes, vBytes, width, height);
  }

  setOceanCurrentField(
    uBytes: Uint8Array | null,
    vBytes: Uint8Array | null,
    width: number,
    height: number,
  ): void {
    this.setVectorField(this.oceanBuf, "ocean", uBytes, vBytes, width, height);
  }

  /** Shows plate boundaries built by `buildBoundaryGeometry`; `null` removes them. */
  setPlateBoundaries(vertices: Float32Array | null): void {
    uploadOverlayVertices(this.gl, this.plateBuf, vertices ?? new Float32Array(0));
  }

  private setVectorField(
    target: OverlayBuffer,
    kind: "wind" | "ocean",
    uBytes: Uint8Array | null,
    vBytes: Uint8Array | null,
    width: number,
    height: number,
  ): void {
    if (
      !uBytes ||
      !vBytes ||
      width <= 0 ||
      height <= 0 ||
      uBytes.byteLength !== width * height * 4 ||
      vBytes.byteLength !== width * height * 4
    ) {
      uploadOverlayVertices(this.gl, target, new Float32Array(0));
      return;
    }
    const verts = buildStreamlineGeometry(
      rasterAsFloat32(uBytes),
      rasterAsFloat32(vBytes),
      width,
      height,
      { kind },
    );
    uploadOverlayVertices(this.gl, target, verts);
  }

  render(
    mode: ViewMode,
    viewportWidth: number,
    viewportHeight: number,
    cam2d: Camera2D,
    cam3d: Camera3D,
    overlays: OverlayOptions,
    theme: ResolvedTheme = "dark",
    sampling: SurfaceSampling = {},
  ): void {
    const gl = this.gl;
    if (viewportWidth <= 0 || viewportHeight <= 0 || gl.isContextLost()) {
      return;
    }

    const palette = THEME_PALETTES[theme];
    gl.viewport(0, 0, viewportWidth, viewportHeight);
    gl.clearColor(palette.clear[0], palette.clear[1], palette.clear[2], 1.0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (!this.textures.hasElevation) {
      return;
    }

    const aspect = viewportWidth / viewportHeight;
    const displayHeight = viewportHeight / (sampling.supersampling ?? 1);
    this.textures.bind();

    if (mode === "2d") {
      this.render2D(aspect, displayHeight, cam2d, overlays, theme, sampling);
    } else {
      this.render3D(aspect, displayHeight, cam3d, overlays, theme, sampling);
    }
  }

  dispose(): void {
    const gl = this.gl;
    this.surface2D.dispose();
    this.globe3D.dispose();
    gl.deleteProgram(this.overlay2DProg);
    gl.deleteProgram(this.overlay3DProg);
    gl.deleteProgram(this.river2DProg);
    gl.deleteProgram(this.river3DProg);
    gl.deleteProgram(this.political2DProg);
    gl.deleteProgram(this.political3DProg);

    gl.deleteVertexArray(this.quadVao);
    gl.deleteBuffer(this.quadVbo);
    gl.deleteVertexArray(this.globeVao);
    gl.deleteBuffer(this.globeVbo);
    gl.deleteBuffer(this.globeIbo);

    this.textures.dispose();

    deleteRibbonBuffer(gl, this.riverBuf);
    this.political.dispose();
    deleteOverlayBuffer(gl, this.windBuf);
    deleteOverlayBuffer(gl, this.oceanBuf);
    deleteOverlayBuffer(gl, this.plateBuf);
  }

  private render2D(
    aspect: number,
    displayHeight: number,
    cam: Camera2D,
    overlays: OverlayOptions,
    theme: ResolvedTheme,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, cam.zoom);
    const palette = THEME_PALETTES[theme];

    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);

    const locs = this.surface2D.use(this.textures.layerMode, sampling);
    this.textures.setUniforms(locs, overlays, sampling);
    gl.uniform2f(locs.u_centerDeg, cam.centerLon, cam.centerLat);
    gl.uniform2f(locs.u_halfSpanDeg, halfLonDeg, halfLatDeg);
    gl.uniform3f(
      locs.u_backdropColor,
      palette.clear[0],
      palette.clear[1],
      palette.clear[2],
    );
    gl.uniform3f(
      locs.u_frameBorderColor,
      palette.frameBorder[0],
      palette.frameBorder[1],
      palette.frameBorder[2],
    );

    gl.bindVertexArray(this.quadVao);
    gl.drawArrays(gl.TRIANGLES, 0, 6);

    // Vector/GPU overlays rendered across horizontal wrap copies (-360, 0, +360)
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    if (overlays.rivers && this.riverBuf.indexCount > 0) {
      const kmPerPx = ((2 * halfLatDeg) / Math.max(displayHeight, 1)) * KM_PER_DEG;
      gl.useProgram(this.river2DProg);
      gl.uniform2f(this.river2DLocs.u_centerDeg, cam.centerLon, cam.centerLat);
      gl.uniform2f(this.river2DLocs.u_halfSpanDeg, halfLonDeg, halfLatDeg);
      gl.uniform1f(this.river2DLocs.u_kmPerPx, kmPerPx);
      gl.uniform1f(
        this.river2DLocs.u_faintestM3ps,
        FAINTEST_RIVER_M3PS * kmPerPx ** FAINTEST_RIVER_POWER,
      );
      gl.bindVertexArray(this.riverBuf.vao);
      for (const shift of [-360, 0, 360]) {
        gl.uniform1f(this.river2DLocs.u_lonShift, shift);
        gl.drawElements(gl.TRIANGLES, this.riverBuf.indexCount, gl.UNSIGNED_INT, 0);
      }
    }

    if (this.political.isShown(overlays)) {
      const locs = this.political2DLocs;
      gl.useProgram(this.political2DProg);
      gl.uniform2f(locs.u_centerDeg, cam.centerLon, cam.centerLat);
      gl.uniform2f(locs.u_halfSpanDeg, halfLonDeg, halfLatDeg);
      const kmPerPx = ((2 * halfLatDeg) / Math.max(displayHeight, 1)) * KM_PER_DEG;
      const look = { kmPerPx, pixelRatio: sampling.pixelRatio ?? 1, hasLakes: this.textures.hasLakeMask };
      this.political.draw(locs, overlays, look, (count) => {
        for (const shift of [-360, 0, 360]) {
          gl.uniform1f(locs.u_lonShift, shift);
          gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_INT, 0);
        }
      });
    }

    gl.useProgram(this.overlay2DProg);
    gl.uniform2f(this.overlay2DLocs.u_centerDeg, cam.centerLon, cam.centerLat);
    gl.uniform2f(this.overlay2DLocs.u_halfSpanDeg, halfLonDeg, halfLatDeg);

    const ribbonScale = Math.pow(1 / Math.max(cam.zoom, 0.5), 0.55);

    const drawWrapped = (buf: OverlayBuffer, scaleFactor: number) => {
      if (buf.vertexCount === 0) return;
      gl.uniform1f(this.overlay2DLocs.u_widthScale, ribbonScale * scaleFactor);
      gl.bindVertexArray(buf.vao);
      for (const shift of [-360, 0, 360]) {
        gl.uniform1f(this.overlay2DLocs.u_lonShift, shift);
        gl.drawArrays(gl.TRIANGLES, 0, buf.vertexCount);
      }
    };

    if (overlays.oceanCurrents) drawWrapped(this.oceanBuf, 1.15);
    if (overlays.winds) drawWrapped(this.windBuf, 1.0);
    drawWrapped(this.plateBuf, 1.0);

    gl.bindVertexArray(null);
    gl.disable(gl.BLEND);
  }

  private render3D(
    aspect: number,
    displayHeight: number,
    cam: Camera3D,
    overlays: OverlayOptions,
    theme: ResolvedTheme,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    const viewProj = buildViewProjMatrix3D(aspect, cam);
    const eye = cameraPosition3D(cam);

    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(true);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.BACK);
    gl.disable(gl.BLEND);

    const locs = this.globe3D.use(this.textures.layerMode, sampling);
    this.textures.setUniforms(locs, overlays, sampling);
    gl.uniformMatrix4fv(locs.u_viewProj, false, viewProj);
    gl.uniform3f(locs.u_cameraPos, eye[0], eye[1], eye[2]);
    gl.uniform1f(locs.u_isLightTheme, theme === "light" ? 1.0 : 0.0);

    gl.bindVertexArray(this.globeVao);
    gl.drawElements(gl.TRIANGLES, this.globeIndexCount, gl.UNSIGNED_INT, 0);

    gl.disable(gl.CULL_FACE);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false);

    if (overlays.rivers && this.riverBuf.indexCount > 0) {
      const kmPerPx = degreesPerPixel3D(displayHeight, cam.distance) * KM_PER_DEG;
      gl.useProgram(this.river3DProg);
      gl.uniformMatrix4fv(this.river3DLocs.u_viewProj, false, viewProj);
      gl.uniform1f(this.river3DLocs.u_radius, 1.003);
      gl.uniform1f(this.river3DLocs.u_kmPerPx, kmPerPx);
      gl.uniform1f(
        this.river3DLocs.u_faintestM3ps,
        FAINTEST_RIVER_M3PS * kmPerPx ** FAINTEST_RIVER_POWER,
      );
      gl.bindVertexArray(this.riverBuf.vao);
      gl.drawElements(gl.TRIANGLES, this.riverBuf.indexCount, gl.UNSIGNED_INT, 0);
    }

    if (this.political.isShown(overlays)) {
      const locs = this.political3DLocs;
      gl.useProgram(this.political3DProg);
      gl.uniformMatrix4fv(locs.u_viewProj, false, viewProj);
      gl.uniform1f(locs.u_radius, 1.0035);
      const kmPerPx = degreesPerPixel3D(displayHeight, cam.distance) * KM_PER_DEG;
      const look = { kmPerPx, pixelRatio: sampling.pixelRatio ?? 1, hasLakes: this.textures.hasLakeMask };
      this.political.draw(locs, overlays, look, (count) => {
        gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_INT, 0);
      });
    }

    gl.useProgram(this.overlay3DProg);
    gl.uniformMatrix4fv(this.overlay3DLocs.u_viewProj, false, viewProj);
    const distScale = Math.max(0.55, Math.min(1.3, cam.distance / 2.5));

    const drawShell = (buf: OverlayBuffer, radius: number, scale: number) => {
      if (buf.vertexCount === 0) return;
      gl.uniform1f(this.overlay3DLocs.u_radius, radius);
      gl.uniform1f(this.overlay3DLocs.u_widthScale, distScale * scale);
      gl.bindVertexArray(buf.vao);
      gl.drawArrays(gl.TRIANGLES, 0, buf.vertexCount);
    };

    if (overlays.oceanCurrents) drawShell(this.oceanBuf, 1.005, 1.15);
    if (overlays.winds) drawShell(this.windBuf, 1.008, 1.0);
    drawShell(this.plateBuf, 1.004, 1.0);

    gl.bindVertexArray(null);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.DEPTH_TEST);
  }
}

function createOverlayBuffer(gl: WebGL2RenderingContext): OverlayBuffer {
  const vao = gl.createVertexArray();
  const vbo = gl.createBuffer();
  if (!vao || !vbo) {
    throw new Error("Failed to allocate WebGL2 overlay VAO/VBO");
  }
  const strideBytes = OVERLAY_VERTEX_STRIDE * 4;
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, strideBytes, 0);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 2, gl.FLOAT, false, strideBytes, 2 * 4);
  gl.enableVertexAttribArray(2);
  gl.vertexAttribPointer(2, 4, gl.FLOAT, false, strideBytes, 4 * 4);
  gl.bindVertexArray(null);
  return { vao, vbo, vertexCount: 0 };
}

function uploadOverlayVertices(
  gl: WebGL2RenderingContext,
  buf: OverlayBuffer,
  vertices: Float32Array,
): void {
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.vbo);
  gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
  buf.vertexCount = Math.floor(vertices.length / OVERLAY_VERTEX_STRIDE);
}

function deleteOverlayBuffer(gl: WebGL2RenderingContext, buf: OverlayBuffer): void {
  gl.deleteVertexArray(buf.vao);
  gl.deleteBuffer(buf.vbo);
}
