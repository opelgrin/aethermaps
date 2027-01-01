import { rasterAsFloat32 } from "../bridge";
import type { ResolvedTheme } from "../lib/theme";
import { classificationTexels } from "./classification";
import { floatMipmaps, patchFloatMipmaps } from "./floatMipmaps";
import {
  createLutTexture,
  createRasterTexture,
  uploadR32F,
  uploadUint8,
  type SurfaceSampling,
  type UniformLocations,
} from "./glResources";
import { buildLayerLut, LUT_WIDTH } from "./luts";
import type { LayerShaderParams } from "./luts";
import {
  clampTextureDims,
  downsampleFloat32Raster,
  downsampleFloat32SubRect,
  downsampleUint8Raster,
} from "./textureScale";
import type { OverlayOptions } from "./types";

export interface GpuCapabilities {
  maxCanvasSize: number;
  maxTextureSize: number;
  floatLinearSupported: boolean;
}

/** Uniforms that tell water from land; see `setWaterUniforms`. */
export const WATER_UNIFORMS = ["u_elevTex", "u_lakeTex", "u_hasLakes"] as const;
type WaterUniforms = UniformLocations<typeof WATER_UNIFORMS>;

export const SHARED_SURFACE_UNIFORMS = [
  ...WATER_UNIFORMS,
  "u_elevSize",
  "u_dataFloatTex",
  "u_dataUintTex",
  "u_dataSize",
  "u_lakeSize",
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

export const THEME_PALETTES: Record<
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

export type SharedSurfaceUniforms = UniformLocations<typeof SHARED_SURFACE_UNIFORMS>;

/** Textures of a map's surface: elevation, the data layer with its colours, and standing water. */
export class SurfaceTextures {
  readonly capabilities: GpuCapabilities;
  private readonly gl: WebGL2RenderingContext;
  private readonly wraps: boolean;

  private readonly elevTex: WebGLTexture;
  private readonly dataFloatTex: WebGLTexture;
  private readonly dataUintTex: WebGLTexture;
  private readonly lakeTex: WebGLTexture;
  private readonly lutTex: WebGLTexture;

  private elevSrcSize: [number, number] = [1, 1];
  private elevSize: [number, number] = [1, 1];
  private elevLevels: ReturnType<typeof floatMipmaps> = [];
  private elevDownscaled = false;
  private dataSize: [number, number] = [1, 1];
  private dataFloatAlloc: [number, number] = [1, 1];
  private dataUintAlloc: [number, number] = [1, 1];
  private lakeSize: [number, number] = [1, 1];
  private hasElevationData = false;
  private hasLakes = false;
  private layerParams: LayerShaderParams;

  /** @param wraps Whether the west and east edges of the rasters meet. */
  constructor(gl: WebGL2RenderingContext, wraps: boolean) {
    this.gl = gl;
    this.wraps = wraps;
    this.capabilities = readCapabilities(gl);

    // Dummy texels until data arrives.
    const linear = this.capabilities.floatLinearSupported;
    const floatFilter = linear ? gl.LINEAR : gl.NEAREST;
    const floatMinFilter = linear ? gl.LINEAR_MIPMAP_LINEAR : gl.NEAREST_MIPMAP_NEAREST;
    const wrap = wraps ? gl.REPEAT : gl.CLAMP_TO_EDGE;
    this.elevTex = createRasterTexture(gl, wrap, floatFilter, floatMinFilter);
    this.dataFloatTex = createRasterTexture(gl, wrap, floatFilter, floatMinFilter);
    this.dataUintTex = createRasterTexture(gl, wrap, gl.NEAREST);
    this.lakeTex = createRasterTexture(gl, wrap, gl.NEAREST);
    this.lutTex = createLutTexture(gl);

    uploadR32F(gl, this.elevTex, new Float32Array([0]), 1, 1, false);
    uploadR32F(gl, this.dataFloatTex, new Float32Array([0]), 1, 1, false);
    uploadUint8(gl, this.dataUintTex, new Uint8Array(2), 1, 1, false, 2);
    uploadUint8(gl, this.lakeTex, new Uint8Array([0]), 1, 1, false);

    this.layerParams = buildLayerLut("elevation", false);
    this.uploadLut(this.layerParams);
  }

  get hasElevation(): boolean {
    return this.hasElevationData;
  }

  /** How the current data layer is coloured, as in `LayerShaderParams.mode`. */
  get layerMode(): number {
    return this.layerParams.mode;
  }

  dispose(): void {
    this.elevLevels = [];
    for (const tex of [
      this.elevTex, this.dataFloatTex, this.dataUintTex, this.lakeTex, this.lutTex,
    ]) {
      this.gl.deleteTexture(tex);
    }
  }

  setElevation(bytes: Uint8Array, width: number, height: number): void {
    if (width <= 0 || height <= 0 || bytes.byteLength !== width * height * 4) {
      return;
    }
    const scale = clampTextureDims(width, height, this.capabilities.maxTextureSize);
    const src = rasterAsFloat32(bytes);
    const upload = scale.downscaled
      ? downsampleFloat32Raster(src, width, height, scale.texWidth, scale.texHeight)
      : src;
    const reuse =
      this.hasElevationData &&
      this.elevSize[0] === scale.texWidth &&
      this.elevSize[1] === scale.texHeight;
    this.elevLevels = uploadR32F(this.gl, this.elevTex, upload, scale.texWidth, scale.texHeight, reuse);
    this.elevSrcSize = [width, height];
    this.elevSize = [scale.texWidth, scale.texHeight];
    this.elevDownscaled = scale.downscaled;
    this.hasElevationData = true;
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
      !this.hasElevationData ||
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
      if (!this.hasElevationData || this.elevSrcSize[0] !== width || this.elevSrcSize[1] !== height) {
        this.setElevation(bytes, width, height);
      }
      this.dataSize = [this.elevSize[0], this.elevSize[1]];
      return;
    }

    if (params.mode === 2) {
      if (width <= 0 || height <= 0 || bytes.byteLength !== width * height) {
        return;
      }
      const scale = clampTextureDims(width, height, this.capabilities.maxTextureSize);
      const upload = scale.downscaled
        ? downsampleUint8Raster(bytes, width, height, scale.texWidth, scale.texHeight)
        : bytes;
      const reuse =
        this.dataUintAlloc[0] === scale.texWidth && this.dataUintAlloc[1] === scale.texHeight;
      const packed = classificationTexels(upload, scale.texWidth, scale.texHeight, this.wraps);
      uploadUint8(this.gl, this.dataUintTex, packed, scale.texWidth, scale.texHeight, reuse, 2);
      this.dataUintAlloc = [scale.texWidth, scale.texHeight];
      this.dataSize = [scale.texWidth, scale.texHeight];
    } else {
      if (width <= 0 || height <= 0 || bytes.byteLength !== width * height * 4) {
        return;
      }
      const scale = clampTextureDims(width, height, this.capabilities.maxTextureSize);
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
    const scale = clampTextureDims(width, height, this.capabilities.maxTextureSize);
    const upload = scale.downscaled
      ? downsampleUint8Raster(bytes, width, height, scale.texWidth, scale.texHeight)
      : bytes;
    const reuse =
      this.hasLakes &&
      this.lakeSize[0] === scale.texWidth &&
      this.lakeSize[1] === scale.texHeight;
    uploadUint8(this.gl, this.lakeTex, upload, scale.texWidth, scale.texHeight, reuse);
    this.lakeSize = [scale.texWidth, scale.texHeight];
    this.hasLakes = true;
  }

  /** Binds the textures to units 0 to 4, where `setUniforms` expects them. */
  bind(): void {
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

  /** Sets the uniforms that tell water from land, for any program drawn above the surface. */
  setWaterUniforms(locs: WaterUniforms, showLakes: boolean): void {
    const gl = this.gl;
    gl.uniform1i(locs.u_elevTex, 0);
    gl.uniform1i(locs.u_lakeTex, 3);
    gl.uniform1i(locs.u_hasLakes, this.hasLakes && showLakes ? 1 : 0);
  }

  /** Sets the uniforms that all maps share. */
  setUniforms(
    locs: SharedSurfaceUniforms,
    overlays: OverlayOptions,
    sampling: SurfaceSampling,
  ): void {
    const gl = this.gl;
    this.setWaterUniforms(locs, true);
    gl.uniform2i(locs.u_elevSize, this.elevSize[0], this.elevSize[1]);
    gl.uniform1i(locs.u_dataFloatTex, 1);
    gl.uniform1i(locs.u_dataUintTex, 2);
    gl.uniform2i(locs.u_dataSize, this.dataSize[0], this.dataSize[1]);
    gl.uniform2i(locs.u_lakeSize, this.lakeSize[0], this.lakeSize[1]);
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
    gl.uniform1i(locs.u_floatLinear, this.capabilities.floatLinearSupported ? 1 : 0);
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

function readCapabilities(gl: WebGL2RenderingContext): GpuCapabilities {
  const rawMaxTex = Number(gl.getParameter(gl.MAX_TEXTURE_SIZE));
  const maxTextureSize = Number.isFinite(rawMaxTex) && rawMaxTex >= 64 ? rawMaxTex : 2048;
  const viewport = gl.getParameter(gl.MAX_VIEWPORT_DIMS) as Int32Array;
  return {
    maxTextureSize,
    maxCanvasSize: Math.min(
      maxTextureSize,
      Number(gl.getParameter(gl.MAX_RENDERBUFFER_SIZE)),
      ...viewport,
    ),
    floatLinearSupported: gl.getExtension("OES_texture_float_linear") !== null,
  };
}
