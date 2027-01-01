import type { UniformLocations } from "./glResources";
import { lineUniforms, POLITICAL_LINE_STRIDE, type LineMesh } from "./politicalLines";
import {
  createRibbonBuffer,
  deleteRibbonBuffer,
  EMPTY_MESH,
  uploadRibbons,
  type RibbonBuffer,
} from "./ribbons";
import type { OverlayOptions } from "./types";

/** Uniforms of `POLITICAL_LINE_FRAG` and of all vertex shaders that go with it. */
export const POLITICAL_UNIFORMS = [
  "u_kmPerPx",
  "u_colors",
  "u_shapes",
  "u_landOnly",
  "u_elevTex",
  "u_lakeTex",
  "u_hasLakes",
] as const;

interface LineLook {
  /** Kilometres for each pixel of the display. */
  kmPerPx: number;
  /** Pixels of the display for each CSS pixel. */
  pixelRatio: number;
  hasLakes: boolean;
}

/** Borders, routes, and the outline of the selection, drawn alike on every kind of map. */
export class PoliticalLineLayer {
  private readonly gl: WebGL2RenderingContext;
  private readonly borders: RibbonBuffer;
  private readonly routes: RibbonBuffer;
  private readonly selection: RibbonBuffer;

  constructor(gl: WebGL2RenderingContext) {
    this.gl = gl;
    this.borders = createRibbonBuffer(gl, POLITICAL_LINE_STRIDE);
    this.routes = createRibbonBuffer(gl, POLITICAL_LINE_STRIDE);
    this.selection = createRibbonBuffer(gl, POLITICAL_LINE_STRIDE);
  }

  /** Shows borders and routes; `null` removes them. */
  setLines(lines: { borders: LineMesh; routes: LineMesh } | null): void {
    uploadRibbons(this.gl, this.borders, lines?.borders ?? EMPTY_MESH);
    uploadRibbons(this.gl, this.routes, lines?.routes ?? EMPTY_MESH);
  }

  setSelection(outline: LineMesh | null): void {
    uploadRibbons(this.gl, this.selection, outline ?? EMPTY_MESH);
  }

  isShown(overlays: OverlayOptions): boolean {
    return (
      (overlays.borders && this.borders.indexCount > 0) ||
      (overlays.routes && this.routes.indexCount > 0) ||
      this.selection.indexCount > 0
    );
  }

  /**
   * Draws all lines with the current program, whose uniforms for the view are set already. The
   * textures of the surface are bound. `draw` draws the mesh that is bound.
   */
  draw(
    locs: UniformLocations<typeof POLITICAL_UNIFORMS>,
    overlays: OverlayOptions,
    { kmPerPx, pixelRatio, hasLakes }: LineLook,
    draw: (indexCount: number) => void,
  ): void {
    const gl = this.gl;
    const { lines, edges } = lineUniforms(kmPerPx * pixelRatio, pixelRatio);
    gl.uniform1f(locs.u_kmPerPx, kmPerPx);
    gl.uniform1i(locs.u_elevTex, 0);
    gl.uniform1i(locs.u_lakeTex, 3);
    gl.uniform1i(locs.u_hasLakes, hasLakes && overlays.lakes ? 1 : 0);
    for (const [shown, buf, landOnly, looks] of [
      [overlays.borders, this.borders, 1, [lines]],
      [overlays.routes, this.routes, 0, [edges, lines]],
      [true, this.selection, 0, [lines]],
    ] as const) {
      if (!shown || buf.indexCount === 0) continue;
      gl.uniform1i(locs.u_landOnly, landOnly);
      gl.bindVertexArray(buf.vao);
      for (const { colors, shapes } of looks) {
        gl.uniform4fv(locs.u_colors, colors);
        gl.uniform2fv(locs.u_shapes, shapes);
        draw(buf.indexCount);
      }
    }
  }

  dispose(): void {
    deleteRibbonBuffer(this.gl, this.borders);
    deleteRibbonBuffer(this.gl, this.routes);
    deleteRibbonBuffer(this.gl, this.selection);
  }
}
