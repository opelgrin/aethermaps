import { downsampleFloat32Raster, downsampleFloat32SubRect } from "./textureScale";
import type { DownsampledSubRect } from "./textureScale";

interface Level {
  width: number;
  height: number;
  data: Float32Array;
}

// Build the same levels on all WebGL2 devices, including those where R32F
// isn't renderable or filterable. Level zero borrows the existing raster.
export function floatMipmaps(base: Level): Level[] {
  const levels = [base];
  let src = base;
  while (src.width > 1 || src.height > 1) {
    const width = Math.max(1, src.width >> 1);
    const height = Math.max(1, src.height >> 1);
    const data = downsampleFloat32Raster(src.data, src.width, src.height, width, height);
    src = { width, height, data };
    levels.push(src);
  }
  return levels;
}

// Propagate only texels touched by the brush. Keep parent levels current so
// the next dirty rectangle can overlap this one without a full rebuild.
export function patchFloatMipmaps(
  levels: Level[],
  patch: DownsampledSubRect,
  updatedBase?: Float32Array,
): DownsampledSubRect[] {
  const patches = [patch];
  for (const [index, level] of levels.entries()) {
    const parent = levels[index - 1];
    if (parent) {
      patch = downsampleFloat32SubRect(
        parent.data,
        parent.width,
        parent.height,
        level.width,
        level.height,
        patch.x,
        patch.y,
        patch.width,
        patch.height,
      );
      patches.push(patch);
    } else if (updatedBase) {
      // The canvas already applied this patch for hover and brush readouts.
      level.data = updatedBase;
      continue;
    }
    for (let row = 0; row < patch.height; row++) {
      const start = row * patch.width;
      level.data.set(
        patch.data.subarray(start, start + patch.width),
        (patch.y + row) * level.width + patch.x,
      );
    }
  }
  return patches;
}
