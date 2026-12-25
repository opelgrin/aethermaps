import { colorForValue } from "../../lib/colorscales";

export interface PreviewStats {
  oceanPct: number;
  minM: number;
  maxM: number;
}

/** Area-weighted ocean share (%) of `elev` at `seaLevelOffsetM`. */
export function computeOceanPct(
  elev: Float32Array,
  width: number,
  height: number,
  seaLevelOffsetM: number,
): number {
  let oceanWeight = 0;
  let totalWeight = 0;
  for (let y = 0; y < height; y++) {
    const latRad = ((90 - ((y + 0.5) * 180) / height) * Math.PI) / 180;
    const rowWeight = Math.max(0, Math.cos(latRad));
    const rowOff = y * width;
    let oceanCells = 0;
    for (let x = 0; x < width; x++) {
      if ((elev[rowOff + x] ?? 0) < seaLevelOffsetM) oceanCells++;
    }
    oceanWeight += oceanCells * rowWeight;
    totalWeight += width * rowWeight;
  }
  return totalWeight > 0 ? (oceanWeight / totalWeight) * 100 : 0;
}

export function renderElevationPreview(
  canvas: HTMLCanvasElement,
  elev: Float32Array,
  width: number,
  height: number,
  seaLevelOffsetM: number,
): PreviewStats {
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return { oceanPct: 0, minM: 0, maxM: 0 };

  const out = ctx.createImageData(width, height);
  const dst = out.data;

  let oceanWeight = 0;
  let totalWeight = 0;
  let minM = Number.POSITIVE_INFINITY;
  let maxM = Number.NEGATIVE_INFINITY;

  for (let y = 0; y < height; y++) {
    const latRad = ((90 - ((y + 0.5) * 180) / height) * Math.PI) / 180;
    const rowWeight = Math.max(0, Math.cos(latRad));
    const yUp = Math.max(0, y - 1);
    const yDn = Math.min(height - 1, y + 1);
    const rowOff = y * width;

    for (let x = 0; x < width; x++) {
      const idx = rowOff + x;
      const eff = (elev[idx] ?? 0) - seaLevelOffsetM;
      if (eff < minM) minM = eff;
      if (eff > maxM) maxM = eff;
      if (eff < 0) oceanWeight += rowWeight;
      totalWeight += rowWeight;

      const rgb = colorForValue("elevation", eff, false);

      // Subtle directional hillshade on land so mountain ridges read cleanly in the mini-preview
      let shade = 1.0;
      if (eff >= 0) {
        const xL = (x + width - 1) % width;
        const xR = (x + 1) % width;
        const hL = (elev[rowOff + xL] ?? eff) - seaLevelOffsetM;
        const hR = (elev[rowOff + xR] ?? eff) - seaLevelOffsetM;
        const hU = (elev[yUp * width + x] ?? eff) - seaLevelOffsetM;
        const hD = (elev[yDn * width + x] ?? eff) - seaLevelOffsetM;
        const dx = (hR - hL) / 1800;
        const dy = (hD - hU) / 1800;
        const nz = 1.0;
        const len = Math.hypot(dx, dy, nz);
        const dot = (-dx * 0.55 - dy * 0.55 + nz * 0.63) / len;
        shade = Math.max(0.65, Math.min(1.22, 0.45 + 0.9 * dot));
      }

      const px = idx * 4;
      dst[px] = Math.min(255, Math.max(0, Math.round(rgb[0] * shade)));
      dst[px + 1] = Math.min(255, Math.max(0, Math.round(rgb[1] * shade)));
      dst[px + 2] = Math.min(255, Math.max(0, Math.round(rgb[2] * shade)));
      dst[px + 3] = 255;
    }
  }

  ctx.putImageData(out, 0, 0);
  const oceanPct = totalWeight > 0 ? (oceanWeight / totalWeight) * 100 : 0;
  return {
    oceanPct,
    minM: Number.isFinite(minM) ? minM : 0,
    maxM: Number.isFinite(maxM) ? maxM : 0,
  };
}
