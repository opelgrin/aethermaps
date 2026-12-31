import { useEffect, useMemo, useRef, useState } from "react";

import { rasterAsFloat32 } from "../../bridge";
import type { LayerRaster, TerrainPreviewRequest } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { formatElevation } from "../../lib/units";
import { renderElevationPreview } from "./elevationPreview";
import type { PreviewStats } from "./elevationPreview";
import { terrainForArchetype } from "./procedural";
import type { ProceduralForm } from "./procedural";
import { parseSeed } from "../../lib/seed";
import { useDebouncedPreview } from "./useDebouncedPreview";

const PREVIEW_WIDTH = 256;
const PREVIEW_HEIGHT = 128;
const DEBOUNCE_MS = 120;

interface ProceduralPreviewProps {
  form: ProceduralForm;
  seaLevelOffsetM: number;
  onPreviewTerrain: (req: TerrainPreviewRequest) => Promise<LayerRaster>;
}

/** Live low-res Rust preview of the procedural tab's current archetype, seed, and sliders. */
export function ProceduralPreview({
  form,
  seaLevelOffsetM,
  onPreviewTerrain,
}: ProceduralPreviewProps) {
  const unitSystem = useUnitSystem();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [stats, setStats] = useState<PreviewStats | null>(null);

  const request = useMemo<TerrainPreviewRequest | null>(() => {
    const seed = parseSeed(form.seedText);
    if (seed === null) return null;
    return {
      ...terrainForArchetype(form.archetype, seed, form.custom, "Preview"),
      width: PREVIEW_WIDTH,
      height: PREVIEW_HEIGHT,
    };
  }, [form]);

  const { data: raster, loading, error } = useDebouncedPreview(
    request,
    onPreviewTerrain,
    DEBOUNCE_MS,
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !raster) return;
    setStats(
      renderElevationPreview(
        canvas,
        rasterAsFloat32(raster.bytes),
        raster.width,
        raster.height,
        seaLevelOffsetM,
      ),
    );
  }, [raster, seaLevelOffsetM]);

  return (
    <div className="relative overflow-hidden rounded-sm border border-line bg-sunken">
      <canvas
        ref={canvasRef}
        data-testid="terrain-preview-canvas"
        className="block aspect-2/1 max-h-[188px] w-full object-cover"
      />
      <div
        data-testid="terrain-preview-stats"
        className="flex items-center justify-between border-t border-line bg-panel px-2.5 py-1 font-mono text-[10px] text-ink-muted"
      >
        {error ? (
          <span className="truncate text-danger">{error}</span>
        ) : stats ? (
          <span>
            {Math.round(stats.oceanPct)}% ocean · {formatElevation(stats.minM, unitSystem)} to{" "}
            {formatElevation(stats.maxM, unitSystem, { signed: true })}
          </span>
        ) : (
          <span>Generating preview…</span>
        )}
        <span className="text-ink-subtle">
          {loading ? "Updating…" : `${PREVIEW_WIDTH}×${PREVIEW_HEIGHT} live preview`}
        </span>
      </div>
    </div>
  );
}
