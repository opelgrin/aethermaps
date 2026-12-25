import { formatElevationInput, type UnitSystem } from "../../lib/units";

export const HEIGHTMAP_MIN_M = { initial: -5000, min: -10000, max: -10 };
export const HEIGHTMAP_MAX_M = { initial: 6000, min: 10, max: 10000 };

export interface HeightmapImportForm {
  pngBytes: ArrayBuffer | null;
  pngFilename: string | null;
  previewBitmap: ImageData | null;
  seaLevelNorm: number;
  minElevText: string;
  maxElevText: string;
  autoBathymetry: boolean;
}

export function initialHeightmapImportForm(unitSystem: UnitSystem): HeightmapImportForm {
  return {
    pngBytes: null,
    pngFilename: null,
    previewBitmap: null,
    seaLevelNorm: 0.45,
    minElevText: formatElevationInput(HEIGHTMAP_MIN_M.initial, unitSystem),
    maxElevText: formatElevationInput(HEIGHTMAP_MAX_M.initial, unitSystem),
    autoBathymetry: true,
  };
}
