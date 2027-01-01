import type { RegionMeta, RegionRivers } from "../bridge";
import { FAINTEST_RIVER_M3PS, FAINTEST_RIVER_POWER } from "../lib/engine.generated";
import { KM_PER_DEG } from "../lib/globe";
import type { ResolvedTheme } from "../lib/theme";
import {
  compileProgram,
  createQuad,
  openContext,
  resolveUniforms,
  surfacePrograms,
  type SurfaceSampling,
  type UniformLocations,
} from "./glResources";
import { POLITICAL_UNIFORMS, PoliticalLineLayer } from "./politicalLineLayer";
import { kmPerPx, regionSizeKm, type RegionMapView } from "./regionCamera";
import { buildRegionRivers, REGION_RIVER_STRIDE } from "./regionRivers";
import {
  createRibbonBuffer,
  deleteRibbonBuffer,
  uploadRibbons,
  type RibbonBuffer,
} from "./ribbons";
import {
  POLITICAL_LINE_FRAG,
  POLITICAL_LINE_REGION_VERT,
  REGION_FRAG,
  REGION_RIVER_FRAG,
  REGION_RIVER_VERT,
  SURFACE_2D_VERT,
} from "./shaders";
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

const VIEW_UNIFORMS = ["u_viewCenterKm", "u_viewHalfKm"] as const;
const RIVER_UNIFORMS = [...VIEW_UNIFORMS, "u_kmPerPx", "u_faintestM3ps"] as const;
const REGION_POLITICAL_UNIFORMS = [...VIEW_UNIFORMS, ...POLITICAL_UNIFORMS, "u_sizeKm"] as const;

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

/** Draws a regional map: its surface, and rivers, borders, and routes as lines above it. */
export class RegionRenderer {
  private readonly gl: WebGL2RenderingContext;
  private readonly surface;
  private readonly riverProgram: WebGLProgram;
  private readonly riverLocs;
  private readonly politicalProgram: WebGLProgram;
  private readonly politicalLocs;
  private readonly quad;
  private readonly rivers: RibbonBuffer;
  private readonly political: PoliticalLineLayer;
  readonly textures: SurfaceTextures;

  constructor(canvas: HTMLCanvasElement, options?: { preserveDrawingBuffer?: boolean }) {
    const gl = openContext(canvas, options);
    this.gl = gl;
    this.textures = new SurfaceTextures(gl, false);
    this.surface = surfacePrograms(gl, SURFACE_2D_VERT, REGION_FRAG, SURFACE_UNIFORMS);
    this.riverProgram = compileProgram(gl, REGION_RIVER_VERT, REGION_RIVER_FRAG);
    this.riverLocs = resolveUniforms(gl, this.riverProgram, RIVER_UNIFORMS);
    this.politicalProgram = compileProgram(gl, POLITICAL_LINE_REGION_VERT, POLITICAL_LINE_FRAG);
    this.politicalLocs = resolveUniforms(gl, this.politicalProgram, REGION_POLITICAL_UNIFORMS);
    this.quad = createQuad(gl);
    this.rivers = createRibbonBuffer(gl, REGION_RIVER_STRIDE);
    this.political = new PoliticalLineLayer(gl);
  }

  getGpuCapabilities(): GpuCapabilities {
    return this.textures.capabilities;
  }

  setRivers(rivers: RegionRivers): void {
    uploadRibbons(this.gl, this.rivers, buildRegionRivers(rivers));
  }

  /** Shows borders and routes; `null` removes them. */
  setPoliticalLines(lines: Parameters<PoliticalLineLayer["setLines"]>[0]): void {
    this.political.setLines(lines);
  }

  /** Shows the outline of the selected land; `null` removes it. */
  setSelection(outline: Parameters<PoliticalLineLayer["setSelection"]>[0]): void {
    this.political.setSelection(outline);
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
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    // Lines along the edge would reach beyond it.
    this.clipToMap(view);
    if (overlays.rivers && this.rivers.indexCount > 0) this.drawRivers(view);
    if (this.political.isShown(overlays)) {
      const pixelRatio = canvas.height / (sampling.supersampling ?? 1) / view.heightPx;
      this.drawPoliticalLines(view, overlays, pixelRatio);
    }
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.BLEND);
    gl.bindVertexArray(null);
  }

  dispose(): void {
    const gl = this.gl;
    this.surface.dispose();
    gl.deleteProgram(this.riverProgram);
    gl.deleteVertexArray(this.quad.vao);
    gl.deleteBuffer(this.quad.vbo);
    deleteRibbonBuffer(gl, this.rivers);
    gl.deleteProgram(this.politicalProgram);
    this.political.dispose();
    this.textures.dispose();
  }

  private drawSurface(
    view: RegionMapView,
    overlays: OverlayOptions,
    theme: ResolvedTheme,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    const { region } = view;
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
    this.setView(locs, view);
    gl.uniform3f(locs.u_backdropColor, ...clear);
    gl.uniform3f(locs.u_frameBorderColor, ...frameBorder);
    gl.bindVertexArray(this.quad.vao);
    gl.drawArrays(gl.TRIANGLES, 0, 6);
  }

  private drawRivers(view: RegionMapView): void {
    const gl = this.gl;
    const scale = kmPerPx(view);
    gl.useProgram(this.riverProgram);
    this.setView(this.riverLocs, view);
    gl.uniform1f(this.riverLocs.u_kmPerPx, scale);
    gl.uniform1f(this.riverLocs.u_faintestM3ps, FAINTEST_RIVER_M3PS * scale ** FAINTEST_RIVER_POWER);
    gl.bindVertexArray(this.rivers.vao);
    gl.drawElements(gl.TRIANGLES, this.rivers.indexCount, gl.UNSIGNED_INT, 0);
  }

  private drawPoliticalLines(
    view: RegionMapView,
    overlays: OverlayOptions,
    pixelRatio: number,
  ): void {
    const gl = this.gl;
    const { widthKm, heightKm } = regionSizeKm(view.region);
    gl.useProgram(this.politicalProgram);
    this.setView(this.politicalLocs, view);
    gl.uniform2f(this.politicalLocs.u_sizeKm, widthKm, heightKm);
    const look = {
      kmPerPx: kmPerPx(view) / pixelRatio,
      pixelRatio,
      hasLakes: this.textures.hasLakeMask,
    };
    this.political.draw(this.politicalLocs, overlays, look, (count) => {
      gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_INT, 0);
    });
  }

  private setView(
    locs: UniformLocations<typeof VIEW_UNIFORMS>,
    view: RegionMapView,
  ): void {
    const { camera, widthPx, heightPx } = view;
    const scale = kmPerPx(view);
    this.gl.uniform2f(locs.u_viewCenterKm, camera.eastKm, camera.northKm);
    this.gl.uniform2f(locs.u_viewHalfKm, (widthPx / 2) * scale, (heightPx / 2) * scale);
  }

  /** Limits drawing to the map. */
  private clipToMap(view: RegionMapView): void {
    const gl = this.gl;
    const scale = kmPerPx(view);
    const { widthKm, heightKm } = regionSizeKm(view.region);
    const [mapWidthPx, mapHeightPx] = [widthKm / scale, heightKm / scale];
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
