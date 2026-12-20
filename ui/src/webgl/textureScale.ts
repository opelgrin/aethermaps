/**
 * CPU-side texture downsampling helpers used only when a world raster exceeds the active
 * GPU's `GL_MAX_TEXTURE_SIZE` (e.g. `4096×2048` on a `2048`-limited WebGL2 context).
 *
 * Simulation, brush sculpting, point inspection, and exports remain full-resolution in Rust;
 * only the GPU display texture is clamped so lower-end GPUs degrade gracefully without
 * `GL_INVALID_VALUE`.
 */

export interface TextureScale {
  srcWidth: number;
  srcHeight: number;
  texWidth: number;
  texHeight: number;
  downscaled: boolean;
}

export interface DownsampledSubRect {
  x: number;
  y: number;
  width: number;
  height: number;
  data: Float32Array;
}

/** Computes GPU-safe `(texWidth, texHeight)` preserving aspect ratio within `maxTextureSize`. */
export function clampTextureDims(
  srcWidth: number,
  srcHeight: number,
  maxTextureSize: number,
): TextureScale {
  const limit = Math.max(64, Math.floor(maxTextureSize));
  if (srcWidth <= limit && srcHeight <= limit) {
    return {
      srcWidth,
      srcHeight,
      texWidth: srcWidth,
      texHeight: srcHeight,
      downscaled: false,
    };
  }
  const ratio = Math.min(limit / srcWidth, limit / srcHeight);
  const texWidth = Math.max(1, Math.min(limit, Math.floor(srcWidth * ratio)));
  const texHeight = Math.max(1, Math.min(limit, Math.floor(srcHeight * ratio)));
  return {
    srcWidth,
    srcHeight,
    texWidth,
    texHeight,
    downscaled: true,
  };
}

/** Box-averages a continuous `Float32Array` raster onto `(dstW, dstH)` for GPU display. */
export function downsampleFloat32Raster(
  src: Float32Array,
  srcW: number,
  srcH: number,
  dstW: number,
  dstH: number,
): Float32Array {
  const out = new Float32Array(dstW * dstH);
  boxAverageRect(src, srcW, srcH, dstW, dstH, 0, 0, dstW, dstH, out);
  return out;
}

/** Nearest-center subsamples a categorical `Uint8Array` raster so class IDs remain exact integers. */
export function downsampleUint8Raster(
  src: Uint8Array,
  srcW: number,
  srcH: number,
  dstW: number,
  dstH: number,
): Uint8Array {
  const out = new Uint8Array(dstW * dstH);
  const sxScale = srcW / dstW;
  const syScale = srcH / dstH;
  for (let ty = 0; ty < dstH; ty++) {
    const sy = Math.min(srcH - 1, Math.floor((ty + 0.5) * syScale));
    const srcRow = sy * srcW;
    const dstRow = ty * dstW;
    for (let tx = 0; tx < dstW; tx++) {
      const sx = Math.min(srcW - 1, Math.floor((tx + 0.5) * sxScale));
      out[dstRow + tx] = src[srcRow + sx] ?? 0;
    }
  }
  return out;
}

/**
 * Projects a source-grid dirty rectangle `(rectX, rectY, rectW, rectH)` onto the downscaled GPU
 * texture and box-averages the affected destination texels from the already-patched `fullSrc`.
 */
export function downsampleFloat32SubRect(
  fullSrc: Float32Array,
  srcW: number,
  srcH: number,
  dstW: number,
  dstH: number,
  rectX: number,
  rectY: number,
  rectW: number,
  rectH: number,
): DownsampledSubRect {
  const dx0 = Math.max(0, Math.min(dstW - 1, Math.floor((rectX * dstW) / srcW)));
  const dy0 = Math.max(0, Math.min(dstH - 1, Math.floor((rectY * dstH) / srcH)));
  const dx1 = Math.max(dx0 + 1, Math.min(dstW, Math.ceil(((rectX + rectW) * dstW) / srcW)));
  const dy1 = Math.max(dy0 + 1, Math.min(dstH, Math.ceil(((rectY + rectH) * dstH) / srcH)));
  const outW = dx1 - dx0;
  const outH = dy1 - dy0;
  const data = new Float32Array(outW * outH);
  boxAverageRect(fullSrc, srcW, srcH, dstW, dstH, dx0, dy0, outW, outH, data);
  return { x: dx0, y: dy0, width: outW, height: outH, data };
}

function boxAverageRect(
  src: Float32Array,
  srcW: number,
  srcH: number,
  dstW: number,
  dstH: number,
  dx0: number,
  dy0: number,
  outW: number,
  outH: number,
  out: Float32Array,
): void {
  const sxScale = srcW / dstW;
  const syScale = srcH / dstH;
  for (let ly = 0; ly < outH; ly++) {
    const ty = dy0 + ly;
    const sy0 = Math.floor(ty * syScale);
    const sy1 = Math.min(srcH, Math.max(sy0 + 1, Math.ceil((ty + 1) * syScale)));
    const outRow = ly * outW;
    for (let lx = 0; lx < outW; lx++) {
      const tx = dx0 + lx;
      const sx0 = Math.floor(tx * sxScale);
      const sx1 = Math.min(srcW, Math.max(sx0 + 1, Math.ceil((tx + 1) * sxScale)));
      let sum = 0;
      let count = 0;
      for (let sy = sy0; sy < sy1; sy++) {
        const rowOff = sy * srcW;
        for (let sx = sx0; sx < sx1; sx++) {
          sum += src[rowOff + sx] ?? 0;
          count += 1;
        }
      }
      out[outRow + lx] = count > 0 ? sum / count : 0;
    }
  }
}
