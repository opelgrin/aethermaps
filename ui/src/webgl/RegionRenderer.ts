import type { RegionMeta, RegionRivers } from "../bridge";
import { KM_PER_DEG } from "../lib/globe";
import type { ResolvedTheme } from "../lib/theme";
import {
  compileProgram,
  createQuad,
  openContext,
  resolveUniforms,
  surfacePrograms,
  type SurfaceSampling,
} from "./glResources";
import { kmPerPx, regionSizeKm, type RegionMapView } from "./regionCamera";
import { buildRegionRivers, REGION_RIVER_STRIDE } from "./regionRivers";
import { REGION_FRAG, REGION_RIVER_FRAG, REGION_RIVER_VERT, SURFACE_2D_VERT } from "./shaders";
import {
  SHARED_SURFACE_UNIFORMS,
  SurfaceTextures,
  THEME_PALETTES,
  type GpuCapabilities,
} from "./SurfaceTextures";
import type { OverlayOptions } from "./types";

const SURFACE_UNIFORMS = [
  ...SHARED_SURFACE_UNIFORMS,
  "u_sizeKm",
  "u_cellM",
  "u_mapCenterRad",
  "u_graticuleDeg",
  "u_contourM",
  "u_markKm",
  "u_viewCenterKm",
  "u_viewHalfKm",
  "u_backdropColor",
  "u_frameBorderColor",
] as const;

const RIVER_UNIFORMS = ["u_viewCenterKm", "u_viewHalfKm", "u_kmPerPx", "u_faintestM3ps"] as const;

/**
 * Discharge (`m³/s`) of the smallest rivers drawn where a pixel covers 1 km. Rivers need a catchment
 * many pixels wide to be told apart, so the limit grows with the area of a pixel.
 */
const FAINTEST_RIVER_M3PS = 6;

const GRATICULE_STEPS_DEG = [10, 5, 2, 1, 0.5, 0.2, 0.1, 0.05] as const;
/** Lines of the graticule that should cross the longer side of the map. */
const GRATICULE_LINES = 3;

/** Distance between the lines of latitude and longitude on a map. */
function graticuleDeg({ width_km, height_km }: RegionMeta): number {
  const mostDeg = Math.max(width_km, height_km) / GRATICULE_LINES / KM_PER_DEG;
  return GRATICULE_STEPS_DEG.find((step) => step <= mostDeg) ?? 0.05;
}

/** Height between minor contour lines (`m`): smaller where cells are fine enough to show it. */
function contourM(cellM: number): number {
  return cellM <= 200 ? 100 : cellM <= 500 ? 200 : 500;
}

/** Draws a regional map: its surface, and rivers as lines above it. */
export class RegionRenderer {
  private readonly gl: WebGL2RenderingContext;
  private readonly surface;
  private readonly riverProgram: WebGLProgram;
  private readonly riverLocs;
  private readonly quad;
  private readonly riverVao: WebGLVertexArrayObject;
  private readonly riverVbo: WebGLBuffer;
  private readonly riverIbo: WebGLBuffer;
  private riverIndexCount = 0;
  readonly textures: SurfaceTextures;

  constructor(canvas: HTMLCanvasElement, options?: { preserveDrawingBuffer?: boolean }) {
    const gl = openContext(canvas, options);
    this.gl = gl;
    this.textures = new SurfaceTextures(gl, false);
    this.surface = surfacePrograms(gl, SURFACE_2D_VERT, REGION_FRAG, SURFACE_UNIFORMS);
    this.riverProgram = compileProgram(gl, REGION_RIVER_VERT, REGION_RIVER_FRAG);
    this.riverLocs = resolveUniforms(gl, this.riverProgram, RIVER_UNIFORMS);
    this.quad = createQuad(gl);

    const vao = gl.createVertexArray();
    const vbo = gl.createBuffer();
    const ibo = gl.createBuffer();
    if (!vao || !vbo || !ibo) {
      throw new Error("Failed to allocate WebGL2 river buffers");
    }
    this.riverVao = vao;
    this.riverVbo = vbo;
    this.riverIbo = ibo;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ibo);
    const strideBytes = REGION_RIVER_STRIDE * 4;
    for (const [location, size, offset] of [
      [0, 2, 0],
      [1, 2, 2],
      [2, 1, 4],
    ] as const) {
      gl.enableVertexAttribArray(location);
      gl.vertexAttribPointer(location, size, gl.FLOAT, false, strideBytes, offset * 4);
    }
    gl.bindVertexArray(null);
  }

  getGpuCapabilities(): GpuCapabilities {
    return this.textures.capabilities;
  }

  setRivers(rivers: RegionRivers): void {
    const gl = this.gl;
    const { vertices, indices } = buildRegionRivers(rivers);
    gl.bindVertexArray(this.riverVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.riverVbo);
    gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
    gl.bindVertexArray(null);
    this.riverIndexCount = indices.length;
  }

  render(
    view: RegionMapView,
    canvas: { width: number; height: number },
    overlays: OverlayOptions,
    theme: ResolvedTheme,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    gl.viewport(0, 0, canvas.width, canvas.height);
    const [r, g, b] = THEME_PALETTES[theme].clear;
    gl.clearColor(r, g, b, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (!this.textures.hasElevation) return;
    this.drawSurface(view, overlays, theme, sampling);
    if (overlays.rivers && this.riverIndexCount > 0) this.drawRivers(view);
    gl.bindVertexArray(null);
  }

  dispose(): void {
    const gl = this.gl;
    this.surface.dispose();
    gl.deleteProgram(this.riverProgram);
    gl.deleteVertexArray(this.quad.vao);
    gl.deleteBuffer(this.quad.vbo);
    gl.deleteVertexArray(this.riverVao);
    gl.deleteBuffer(this.riverVbo);
    gl.deleteBuffer(this.riverIbo);
    this.textures.dispose();
  }

  private drawSurface(
    view: RegionMapView,
    overlays: OverlayOptions,
    theme: ResolvedTheme,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    const { region, camera } = view;
    const { clear, frameBorder } = THEME_PALETTES[theme];
    const { widthKm, heightKm } = regionSizeKm(region);
    const scale = kmPerPx(view);
    gl.disable(gl.BLEND);
    this.textures.bind();
    const locs = this.surface.use(this.textures.layerMode, sampling);
    this.textures.setUniforms(locs, overlays, sampling);
    gl.uniform2f(locs.u_sizeKm, widthKm, heightKm);
    gl.uniform1f(locs.u_cellM, region.cell_m);
    const toRad = Math.PI / 180;
    gl.uniform2f(locs.u_mapCenterRad, region.center_lon_deg * toRad, region.center_lat_deg * toRad);
    gl.uniform1f(locs.u_graticuleDeg, graticuleDeg(region));
    gl.uniform1f(locs.u_contourM, contourM(region.cell_m));
    // Powers of two, so that patterns stay still while the map is dragged and rarely change size.
    gl.uniform1f(locs.u_markKm, 2 ** Math.round(Math.log2(scale)));
    gl.uniform2f(locs.u_viewCenterKm, camera.eastKm, camera.northKm);
    gl.uniform2f(locs.u_viewHalfKm, (view.widthPx / 2) * scale, (view.heightPx / 2) * scale);
    gl.uniform3f(locs.u_backdropColor, ...clear);
    gl.uniform3f(locs.u_frameBorderColor, ...frameBorder);
    gl.bindVertexArray(this.quad.vao);
    gl.drawArrays(gl.TRIANGLES, 0, 6);
  }

  private drawRivers(view: RegionMapView): void {
    const gl = this.gl;
    const { widthKm, heightKm } = regionSizeKm(view.region);
    const scale = kmPerPx(view);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    // Banks of rivers that run along the edge would reach beyond it.
    this.clipToMap(view, widthKm / scale, heightKm / scale);
    gl.useProgram(this.riverProgram);
    gl.uniform2f(this.riverLocs.u_viewCenterKm, view.camera.eastKm, view.camera.northKm);
    gl.uniform2f(
      this.riverLocs.u_viewHalfKm,
      (view.widthPx / 2) * scale,
      (view.heightPx / 2) * scale,
    );
    gl.uniform1f(this.riverLocs.u_kmPerPx, scale);
    gl.uniform1f(this.riverLocs.u_faintestM3ps, FAINTEST_RIVER_M3PS * scale ** 1.5);
    gl.bindVertexArray(this.riverVao);
    gl.drawElements(gl.TRIANGLES, this.riverIndexCount, gl.UNSIGNED_INT, 0);
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.BLEND);
  }

  /** Limits drawing to the map, which is `mapWidthPx x mapHeightPx` large on the screen. */
  private clipToMap(view: RegionMapView, mapWidthPx: number, mapHeightPx: number): void {
    const gl = this.gl;
    const scale = kmPerPx(view);
    const [toX, toY] = [
      gl.drawingBufferWidth / view.widthPx,
      gl.drawingBufferHeight / view.heightPx,
    ];
    const left = view.widthPx / 2 - view.camera.eastKm / scale - mapWidthPx / 2;
    const bottom = view.heightPx / 2 - view.camera.northKm / scale - mapHeightPx / 2;
    gl.enable(gl.SCISSOR_TEST);
    gl.scissor(
      Math.round(left * toX),
      Math.round(bottom * toY),
      Math.round(mapWidthPx * toX),
      Math.round(mapHeightPx * toY),
    );
  }
}
