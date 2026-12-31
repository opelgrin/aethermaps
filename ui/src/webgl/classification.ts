// Pack the original ID and a uniform-neighbourhood flag into RG8UI. Keep all
// eight ID bits intact. Ocean has no vote in either Cartographic filter.
// `wraps` tells whether the west and east edges meet.
export function classificationTexels(ids: Uint8Array, width: number, height: number, wraps = true) {
  const packed = new Uint8Array(2 * ids.length);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const i = y * width + x;
      const id = ids[i];
      if (!id) continue;
      packed[2 * i] = id;
      const left = x > 0 ? x - 1 : wraps ? width - 1 : 0;
      const right = x < width - 1 ? x + 1 : wraps ? 0 : x;
      let uniform = true;
      for (let row = Math.max(y - 1, 0); row <= Math.min(y + 1, height - 1); row++) {
        const base = row * width;
        const a = ids[base + left], b = ids[base + x], c = ids[base + right];
        if ((a && a !== id) || (b && b !== id) || (c && c !== id)) {
          uniform = false;
          break;
        }
      }
      if (uniform) packed[2 * i + 1] = 1;
    }
  }
  return packed;
}
