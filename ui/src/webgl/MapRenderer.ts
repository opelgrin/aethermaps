import type { RiverNetwork } from "../bridge";
import { rasterAsFloat32 } from "../bridge";
import { buildViewProjMatrix3D, cameraPosition3D, worldHalfSpan2D } from "./camera";
import { classificationTexels } from "./classification";
import { floatMipmaps, patchFloatMipmaps } from "./floatMipmaps";
import { buildGlobeSphereMesh } from "./globeMesh";
import { buildLayerLut, LUT_WIDTH } from "./luts";
import type { LayerShaderParams } from "./luts";
import {
  GLOBE_3D_FRAG,
  GLOBE_3D_VERT,
  OVERLAY_2D_VERT,
  OVERLAY_3D_VERT,
  OVERLAY_FRAG,
  SURFACE_2D_FRAG,
  SURFACE_2D_VERT,
} from "./shaders";
import {
  buildRiverRibbonGeometry,
  buildStreamlineGeometry,
  OVERLAY_VERTEX_STRIDE,
} from "./streamlines";
import {
  clampTextureDims,
  downsampleFloat32Raster,
  downsampleFloat32SubRect,
  downsampleUint8Raster,
} from "./textureScale";
import type { ResolvedTheme } from "../lib/theme";
import type { Camera2D, Camera3D, ClassificationMode, OverlayOptions, ViewMode } from "./types";

export interface GpuCapabilities {
  maxCanvasSize: number;
  maxTextureSize: number;
  floatLinearSupported: boolean;
}

interface SurfaceSampling {
  supersampling?: number;
  classification?: ClassificationMode;
  interactive?: boolean;
}

interface OverlayBuffer {
  vao: WebGLVertexArrayObject;
  vbo: WebGLBuffer;
  vertexCount: number;
}

const SHARED_SURFACE_UNIFORMS = [
  "u_elevTex",
  "u_elevSize",
  "u_dataFloatTex",
  "u_dataUintTex",
  "u_dataSize",
  "u_lakeTex",
  "u_lakeSize",
  "u_hasLakes",
  "u_lutTex",
  "u_layerMode",
  "u_minVal",
  "u_maxVal",
  "u_logScale",
  "u_maskOcean",
  "u_maskLand",
  "u_seaIceHighlight",
  "u_showHillshade",
  "u_showCoastlines",
  "u_showIsolines",
  "u_showLakes",
  "u_showGraticule",
  "u_floatLinear",
  "u_supersampling",
] as const;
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

const THEME_PALETTES: Record<
  ResolvedTheme,
  { clear: readonly [number, number, number]; frameBorder: readonly [number, number, number] }
> = {
  // Obsidian Slate (`--aether-canvas: #0d0e0f`)
  dark: {
    clear: [0.051, 0.055, 0.059],
    frameBorder: [0.22, 0.34, 0.48],
  },
  // Atlas Plate (`--aether-canvas: #dcd7cd`, `--aether-ink-subtle: #6d685d`)
  light: {
    clear: [220 / 255, 215 / 255, 205 / 255],
    frameBorder: [109 / 255, 104 / 255, 93 / 255],
  },
};
const OVERLAY_2D_UNIFORMS = ["u_centerDeg", "u_halfSpanDeg", "u_lonShift", "u_widthScale"] as const;
const OVERLAY_3D_UNIFORMS = ["u_viewProj", "u_radius", "u_widthScale"] as const;

type UniformLocations<Names extends readonly string[]> = Record<
  Names[number],
  WebGLUniformLocation | null
>;
type SharedSurfaceUniforms = UniformLocations<typeof SHARED_SURFACE_UNIFORMS>;
type Overlay2DUniforms = UniformLocations<typeof OVERLAY_2D_UNIFORMS>;
type Overlay3DUniforms = UniformLocations<typeof OVERLAY_3D_UNIFORMS>;

/** Looks up every uniform in `names` once at construction (cached for the program's lifetime). */
function resolveUniforms<const Names extends readonly string[]>(
  gl: WebGL2RenderingContext,
  prog: WebGLProgram,
  names: Names,
): UniformLocations<Names> {
  return Object.fromEntries(
    names.map((name) => [name, gl.getUniformLocation(prog, name)]),
  ) as UniformLocations<Names>;
}

// Keep the neighborhood classifier out of the default shader. Even an inactive
// uniform branch can cost registers and scratch memory on software renderers.
function surfacePrograms<const Names extends readonly string[]>(
  gl: WebGL2RenderingContext,
  vertex: string,
  fragment: string,
  names: Names,
) {
  function compile(source: string) {
    const program = compileProgram(gl, vertex, source);
    return { program, locs: resolveUniforms(gl, program, names) };
  }
  const standard = compile(fragment);
  let cartographic: typeof standard | undefined;
  let interactive: typeof standard | undefined;
  function compileCartographic(preview: boolean) {
    const defines = preview ? "#define CARTOGRAPHIC\n#define INTERACTIVE" : "#define CARTOGRAPHIC";
    return compile(fragment.replace("#version 300 es", `$&\n${defines}`));
  }
  return {
    use(mode: number, sampling: SurfaceSampling) {
      let active = standard;
      if (mode === 2 && sampling.classification === "cartographic") {
        if (sampling.interactive) {
          interactive ??= compileCartographic(true);
          active = interactive;
        } else {
          cartographic ??= compileCartographic(false);
          active = cartographic;
        }
      }
      gl.useProgram(active.program);
      return active.locs;
    },
    dispose() {
      gl.deleteProgram(standard.program);
      if (cartographic) gl.deleteProgram(cartographic.program);
      if (interactive) gl.deleteProgram(interactive.program);
    },
  };
}

/**
 * Single-context WebGL2 renderer powering both the seamless-wrap 2D equirectangular editor
 * canvas and the 3D WebGL globe using the exact same GPU textures.
 */
export class MapRenderer {
  private readonly gl: WebGL2RenderingContext;
  private readonly floatLinearSupported: boolean;
  private readonly maxTextureSize: number;
  private readonly maxCanvasSize: number;

  private readonly surface2D;
  private readonly globe3D;
  private readonly overlay2DProg: WebGLProgram;
  private readonly overlay3DProg: WebGLProgram;

  private readonly overlay2DLocs: Overlay2DUniforms;
  private readonly overlay3DLocs: Overlay3DUniforms;

  private readonly quadVao: WebGLVertexArrayObject;
  private readonly quadVbo: WebGLBuffer;

  private readonly globeVao: WebGLVertexArrayObject;
  private readonly globeVbo: WebGLBuffer;
  private readonly globeIbo: WebGLBuffer;
  private readonly globeIndexCount: number;

  private readonly elevTex: WebGLTexture;
  private readonly dataFloatTex: WebGLTexture;
  private readonly dataUintTex: WebGLTexture;
  private readonly lakeTex: WebGLTexture;
  private readonly lutTex: WebGLTexture;

  private readonly riverBuf: OverlayBuffer;
  private readonly windBuf: OverlayBuffer;
  private readonly oceanBuf: OverlayBuffer;
  private readonly plateBuf: OverlayBuffer;

  private elevSrcSize: [number, number] = [1, 1];
  private elevSize: [number, number] = [1, 1];
  private elevLevels: ReturnType<typeof floatMipmaps> = [];
  private elevDownscaled = false;
  private dataSize: [number, number] = [1, 1];
  private dataFloatAlloc: [number, number] = [1, 1];
  private dataUintAlloc: [number, number] = [1, 1];
  private lakeSize: [number, number] = [1, 1];
  private lakeAlloc: [number, number] = [1, 1];
  private hasElevation = false;
  private hasLakes = false;
  private layerParams: LayerShaderParams;

  /**
   * @param preserveDrawingBuffer Keep the back buffer after compositing so `readPixels` works
   *   outside the render task. Costs a copy every frame, so it is only enabled for pixel tests.
   */
  constructor(canvas: HTMLCanvasElement, { preserveDrawingBuffer = false } = {}) {
    const gl = canvas.getContext("webgl2", {
      antialias: true,
      alpha: false,
      preserveDrawingBuffer,
    });
    if (!gl) {
      throw new Error("WebGL2 context is not available in this browser");
    }
    this.gl = gl;
    this.floatLinearSupported = gl.getExtension("OES_texture_float_linear") !== null;
    const rawMaxTex = Number(gl.getParameter(gl.MAX_TEXTURE_SIZE));
    this.maxTextureSize = Number.isFinite(rawMaxTex) && rawMaxTex >= 64 ? rawMaxTex : 2048;
    const viewport = gl.getParameter(gl.MAX_VIEWPORT_DIMS) as Int32Array;
    this.maxCanvasSize = Math.min(
      this.maxTextureSize,
      gl.getParameter(gl.MAX_RENDERBUFFER_SIZE),
      ...viewport,
    );

    this.surface2D = surfacePrograms(gl, SURFACE_2D_VERT, SURFACE_2D_FRAG, SURFACE_2D_UNIFORMS);
    this.globe3D = surfacePrograms(gl, GLOBE_3D_VERT, GLOBE_3D_FRAG, GLOBE_3D_UNIFORMS);
    this.overlay2DProg = compileProgram(gl, OVERLAY_2D_VERT, OVERLAY_FRAG);
    this.overlay3DProg = compileProgram(gl, OVERLAY_3D_VERT, OVERLAY_FRAG);

    this.overlay2DLocs = resolveUniforms(gl, this.overlay2DProg, OVERLAY_2D_UNIFORMS);
    this.overlay3DLocs = resolveUniforms(gl, this.overlay3DProg, OVERLAY_3D_UNIFORMS);

    // Full-screen quad for 2D equirectangular view
    const quadVao = gl.createVertexArray();
    const quadVbo = gl.createBuffer();
    if (!quadVao || !quadVbo) {
      throw new Error("Failed to allocate WebGL2 2D quad buffers");
    }
    this.quadVao = quadVao;
    this.quadVbo = quadVbo;
    gl.bindVertexArray(this.quadVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.quadVbo);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, 1, -1, 1, 1, -1, 1]),
      gl.STATIC_DRAW,
    );
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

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

    // Allocate shared GPU textures (initialized with 1x1 dummy texels until data arrives)
    const floatFilter = this.floatLinearSupported ? gl.LINEAR : gl.NEAREST;
    const floatMinFilter = this.floatLinearSupported ? gl.LINEAR_MIPMAP_LINEAR : gl.NEAREST_MIPMAP_NEAREST;
    this.elevTex = createRasterTexture(gl, floatFilter, floatMinFilter);
    this.dataFloatTex = createRasterTexture(gl, floatFilter, floatMinFilter);
    this.dataUintTex = createRasterTexture(gl, gl.NEAREST);
    this.lakeTex = createRasterTexture(gl, gl.NEAREST);
    this.lutTex = createLutTexture(gl);

    uploadR32F(gl, this.elevTex, new Float32Array([0]), 1, 1, false);
    uploadR32F(gl, this.dataFloatTex, new Float32Array([0]), 1, 1, false);
    uploadUint8(gl, this.dataUintTex, new Uint8Array(2), 1, 1, false, 2);
    uploadUint8(gl, this.lakeTex, new Uint8Array([0]), 1, 1, false);

    this.layerParams = buildLayerLut("elevation", false);
    this.uploadLut(this.layerParams);

    this.riverBuf = createOverlayBuffer(gl);
    this.windBuf = createOverlayBuffer(gl);
    this.oceanBuf = createOverlayBuffer(gl);
    this.plateBuf = createOverlayBuffer(gl);
  }

  getGpuCapabilities(): GpuCapabilities {
    return {
      maxCanvasSize: this.maxCanvasSize,
      maxTextureSize: this.maxTextureSize,
      floatLinearSupported: this.floatLinearSupported,
    };
  }

  setElevation(bytes: Uint8Array, width: number, height: number): void {
    if (width <= 0 || height <= 0 || bytes.byteLength !== width * height * 4) {
      return;
    }
    const scale = clampTextureDims(width, height, this.maxTextureSize);
    const src = rasterAsFloat32(bytes);
    const upload = scale.downscaled
      ? downsampleFloat32Raster(src, width, height, scale.texWidth, scale.texHeight)
      : src;
    const reuse =
      this.hasElevation &&
      this.elevSize[0] === scale.texWidth &&
      this.elevSize[1] === scale.texHeight;
    this.elevLevels = uploadR32F(this.gl, this.elevTex, upload, scale.texWidth, scale.texHeight, reuse);
    this.elevSrcSize = [width, height];
    this.elevSize = [scale.texWidth, scale.texHeight];
    this.elevDownscaled = scale.downscaled;
    this.hasElevation = true;
  }

  updateElevationRect(
    x: number,
    y: number,
    width: number,
    height: number,
    subData: Float32Array,
    fullSourceElevation?: Float32Array,
  ): void {
    if (
      !this.hasElevation ||
      width <= 0 ||
      height <= 0 ||
      x < 0 ||
      y < 0 ||
      x + width > this.elevSrcSize[0] ||
      y + height > this.elevSrcSize[1] ||
      (fullSourceElevation && fullSourceElevation.length !== this.elevSrcSize[0] * this.elevSrcSize[1]) ||
      subData.length !== width * height
    ) {
      return;
    }
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.elevTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    let patch = { x, y, width, height, data: subData };
    if (this.elevDownscaled) {
      if (!fullSourceElevation) return;
      patch = downsampleFloat32SubRect(
        fullSourceElevation, this.elevSrcSize[0], this.elevSrcSize[1],
        this.elevSize[0], this.elevSize[1], x, y, width, height,
      );
    }
    // Without an already-patched canvas buffer, detach the borrowed level zero
    // before applying a standalone patch. Downscaled levels are already owned.
    const base = this.elevLevels[0];
    if (base && !this.elevDownscaled && !fullSourceElevation) base.data = base.data.slice();
    const updates = patchFloatMipmaps(
      this.elevLevels,
      patch,
      this.elevDownscaled ? undefined : fullSourceElevation,
    );
    updates.forEach((rect, level) => {
      gl.texSubImage2D(gl.TEXTURE_2D, level, rect.x, rect.y, rect.width, rect.height,
        gl.RED, gl.FLOAT, rect.data);
    });
  }

  setDataLayer(
    bytes: Uint8Array,
    width: number,
    height: number,
    params: LayerShaderParams,
  ): void {
    this.layerParams = params;
    this.uploadLut(params);

    if (params.mode === 0) {
      // Elevation texture is maintained authoritatively by setElevation(); only upload if dims
      // haven't been initialized yet so we never duplicate a 33.5 MB 4K texture transfer.
      if (!this.hasElevation || this.elevSrcSize[0] !== width || this.elevSrcSize[1] !== height) {
        this.setElevation(bytes, width, height);
      }
      this.dataSize = [this.elevSize[0], this.elevSize[1]];
      return;
    }

    if (params.mode === 2) {
      if (width <= 0 || height <= 0 || bytes.byteLength !== width * height) {
        return;
      }
      const scale = clampTextureDims(width, height, this.maxTextureSize);
      const upload = scale.downscaled
        ? downsampleUint8Raster(bytes, width, height, scale.texWidth, scale.texHeight)
        : bytes;
      const reuse =
        this.dataUintAlloc[0] === scale.texWidth && this.dataUintAlloc[1] === scale.texHeight;
      const packed = classificationTexels(upload, scale.texWidth, scale.texHeight);
      uploadUint8(this.gl, this.dataUintTex, packed, scale.texWidth, scale.texHeight, reuse, 2);
      this.dataUintAlloc = [scale.texWidth, scale.texHeight];
      this.dataSize = [scale.texWidth, scale.texHeight];
    } else {
      if (width <= 0 || height <= 0 || bytes.byteLength !== width * height * 4) {
        return;
      }
      const scale = clampTextureDims(width, height, this.maxTextureSize);
      const src = rasterAsFloat32(bytes);
      const upload = scale.downscaled
        ? downsampleFloat32Raster(src, width, height, scale.texWidth, scale.texHeight)
        : src;
      const reuse =
        this.dataFloatAlloc[0] === scale.texWidth && this.dataFloatAlloc[1] === scale.texHeight;
      uploadR32F(this.gl, this.dataFloatTex, upload, scale.texWidth, scale.texHeight, reuse);
      this.dataFloatAlloc = [scale.texWidth, scale.texHeight];
      this.dataSize = [scale.texWidth, scale.texHeight];
    }
  }

  setLakeMask(bytes: Uint8Array | null, width: number, height: number): void {
    if (!bytes || width <= 0 || height <= 0 || bytes.byteLength !== width * height) {
      this.hasLakes = false;
      return;
    }
    const scale = clampTextureDims(width, height, this.maxTextureSize);
    const upload = scale.downscaled
      ? downsampleUint8Raster(bytes, width, height, scale.texWidth, scale.texHeight)
      : bytes;
    const reuse =
      this.hasLakes &&
      this.lakeAlloc[0] === scale.texWidth &&
      this.lakeAlloc[1] === scale.texHeight;
    uploadUint8(this.gl, this.lakeTex, upload, scale.texWidth, scale.texHeight, reuse);
    this.lakeAlloc = [scale.texWidth, scale.texHeight];
    this.lakeSize = [scale.texWidth, scale.texHeight];
    this.hasLakes = true;
  }

  setRivers(network: RiverNetwork | null): void {
    if (!network || network.polylines.length === 0) {
      uploadOverlayVertices(this.gl, this.riverBuf, new Float32Array(0));
      return;
    }
    const verts = buildRiverRibbonGeometry(network);
    uploadOverlayVertices(this.gl, this.riverBuf, verts);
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

    if (!this.hasElevation) {
      return;
    }

    const aspect = viewportWidth / viewportHeight;
    this.bindSharedTextures();

    if (mode === "2d") {
      this.render2D(aspect, cam2d, overlays, theme, sampling);
    } else {
      this.render3D(aspect, cam3d, overlays, theme, sampling);
    }
  }

  dispose(): void {
    const gl = this.gl;
    this.surface2D.dispose();
    this.globe3D.dispose();
    gl.deleteProgram(this.overlay2DProg);
    gl.deleteProgram(this.overlay3DProg);

    gl.deleteVertexArray(this.quadVao);
    gl.deleteBuffer(this.quadVbo);
    gl.deleteVertexArray(this.globeVao);
    gl.deleteBuffer(this.globeVbo);
    gl.deleteBuffer(this.globeIbo);

    this.elevLevels = [];
    gl.deleteTexture(this.elevTex);
    gl.deleteTexture(this.dataFloatTex);
    gl.deleteTexture(this.dataUintTex);
    gl.deleteTexture(this.lakeTex);
    gl.deleteTexture(this.lutTex);

    deleteOverlayBuffer(gl, this.riverBuf);
    deleteOverlayBuffer(gl, this.windBuf);
    deleteOverlayBuffer(gl, this.oceanBuf);
    deleteOverlayBuffer(gl, this.plateBuf);
  }

  private render2D(
    aspect: number,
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

    const locs = this.surface2D.use(this.layerParams.mode, sampling);
    this.bindSharedSurfaceUniforms(locs, overlays, sampling);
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

    if (overlays.rivers) drawWrapped(this.riverBuf, 1.0);
    if (overlays.oceanCurrents) drawWrapped(this.oceanBuf, 1.15);
    if (overlays.winds) drawWrapped(this.windBuf, 1.0);
    drawWrapped(this.plateBuf, 1.0);

    gl.bindVertexArray(null);
    gl.disable(gl.BLEND);
  }

  private render3D(
    aspect: number,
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

    const locs = this.globe3D.use(this.layerParams.mode, sampling);
    this.bindSharedSurfaceUniforms(locs, overlays, sampling);
    gl.uniformMatrix4fv(locs.u_viewProj, false, viewProj);
    gl.uniform3f(locs.u_cameraPos, eye[0], eye[1], eye[2]);
    gl.uniform1f(locs.u_isLightTheme, theme === "light" ? 1.0 : 0.0);

    gl.bindVertexArray(this.globeVao);
    gl.drawElements(gl.TRIANGLES, this.globeIndexCount, gl.UNSIGNED_INT, 0);

    gl.disable(gl.CULL_FACE);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false);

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

    if (overlays.rivers) drawShell(this.riverBuf, 1.003, 0.95);
    if (overlays.oceanCurrents) drawShell(this.oceanBuf, 1.005, 1.15);
    if (overlays.winds) drawShell(this.windBuf, 1.008, 1.0);
    drawShell(this.plateBuf, 1.004, 1.0);

    gl.bindVertexArray(null);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.DEPTH_TEST);
  }

  private bindSharedTextures(): void {
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.elevTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.dataFloatTex);
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, this.dataUintTex);
    gl.activeTexture(gl.TEXTURE3);
    gl.bindTexture(gl.TEXTURE_2D, this.lakeTex);
    gl.activeTexture(gl.TEXTURE4);
    gl.bindTexture(gl.TEXTURE_2D, this.lutTex);
  }

  private bindSharedSurfaceUniforms(
    locs: SharedSurfaceUniforms,
    overlays: OverlayOptions,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    gl.uniform1i(locs.u_elevTex, 0);
    gl.uniform2i(locs.u_elevSize, this.elevSize[0], this.elevSize[1]);
    gl.uniform1i(locs.u_dataFloatTex, 1);
    gl.uniform1i(locs.u_dataUintTex, 2);
    gl.uniform2i(locs.u_dataSize, this.dataSize[0], this.dataSize[1]);
    gl.uniform1i(locs.u_lakeTex, 3);
    gl.uniform2i(locs.u_lakeSize, this.lakeSize[0], this.lakeSize[1]);
    gl.uniform1i(locs.u_hasLakes, this.hasLakes ? 1 : 0);
    gl.uniform1i(locs.u_lutTex, 4);

    gl.uniform1i(locs.u_layerMode, this.layerParams.mode);
    gl.uniform1f(locs.u_minVal, this.layerParams.minVal);
    gl.uniform1f(locs.u_maxVal, this.layerParams.maxVal);
    gl.uniform1i(locs.u_logScale, this.layerParams.logScale ? 1 : 0);
    gl.uniform1i(locs.u_maskOcean, this.layerParams.maskOcean ? 1 : 0);
    gl.uniform1i(locs.u_maskLand, this.layerParams.maskLand ? 1 : 0);
    gl.uniform1i(locs.u_seaIceHighlight, this.layerParams.seaIceHighlight ? 1 : 0);

    gl.uniform1i(locs.u_showHillshade, overlays.hillshade ? 1 : 0);
    gl.uniform1i(locs.u_showCoastlines, overlays.coastlines ? 1 : 0);
    gl.uniform1i(locs.u_showIsolines, overlays.isolines ? 1 : 0);
    gl.uniform1i(locs.u_showLakes, overlays.lakes ? 1 : 0);
    gl.uniform1i(locs.u_showGraticule, overlays.graticule ? 1 : 0);
    gl.uniform1f(locs.u_supersampling, sampling.supersampling ?? 1);
    gl.uniform1i(locs.u_floatLinear, this.floatLinearSupported ? 1 : 0);
  }

  private uploadLut(params: LayerShaderParams): void {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.lutTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    const filter = params.mode === 2 ? gl.NEAREST : gl.LINEAR;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.RGBA8,
      LUT_WIDTH,
      1,
      0,
      gl.RGBA,
      gl.UNSIGNED_BYTE,
      params.lutRgba,
    );
  }
}

function compileProgram(
  gl: WebGL2RenderingContext,
  vertSource: string,
  fragSource: string,
): WebGLProgram {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSource);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSource);
  const prog = gl.createProgram();
  if (!prog) {
    throw new Error("Failed to allocate WebGL2 shader program");
  }
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(prog) ?? "unknown link error";
    gl.deleteProgram(prog);
    throw new Error(`WebGL2 program link error: ${log}`);
  }
  return prog;
}

function compileShader(
  gl: WebGL2RenderingContext,
  type: number,
  source: string,
): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) {
    throw new Error("Failed to create WebGL2 shader");
  }
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile error: ${log}`);
  }
  return shader;
}

function createRasterTexture(gl: WebGL2RenderingContext, filter: number, minFilter = filter): WebGLTexture {
  const tex = gl.createTexture();
  if (!tex) {
    throw new Error("Failed to allocate WebGL2 texture");
  }
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, minFilter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
  return tex;
}

function createLutTexture(gl: WebGL2RenderingContext): WebGLTexture {
  const tex = gl.createTexture();
  if (!tex) {
    throw new Error("Failed to allocate WebGL2 LUT texture");
  }
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  return tex;
}

function uploadR32F(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  data: Float32Array,
  width: number,
  height: number,
  reuseExisting: boolean,
) {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  const levels = floatMipmaps({ data, width, height });
  levels.forEach(({ data, width, height }, level) => {
    if (reuseExisting) {
      gl.texSubImage2D(gl.TEXTURE_2D, level, 0, 0, width, height, gl.RED, gl.FLOAT, data);
    } else {
      gl.texImage2D(gl.TEXTURE_2D, level, gl.R32F, width, height, 0, gl.RED, gl.FLOAT, data);
    }
  });
  return levels;
}

function uploadUint8(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  data: Uint8Array,
  width: number,
  height: number,
  reuseExisting: boolean,
  channels: 1 | 2 = 1,
): void {
  const format = channels === 2 ? gl.RG_INTEGER : gl.RED_INTEGER;
  const internalFormat = channels === 2 ? gl.RG8UI : gl.R8UI;
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  if (reuseExisting) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, width, height, format, gl.UNSIGNED_BYTE, data);
  } else {
    gl.texImage2D(gl.TEXTURE_2D, 0, internalFormat, width, height, 0, format, gl.UNSIGNED_BYTE, data);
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
