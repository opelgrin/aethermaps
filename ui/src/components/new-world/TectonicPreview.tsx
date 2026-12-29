import { useEffect, useMemo, useRef, useState } from "react";

import type { LayoutPreview, LayoutPreviewRequest, TectonicParams } from "../../bridge";
import { cssRgb } from "../../lib/colorscales";
import { BOUNDARY_NAMES, PROVINCE_NAMES } from "../../lib/engine.generated";
import { BOUNDARY_COLORS, PROVINCE_COLORS } from "../../lib/palette.generated";
import type { Rgb } from "../../lib/palette.generated";
import { computeOceanPct, renderElevationPreview } from "./elevationPreview";
import { classViewPixels, provincesOnLand } from "./layoutPreview";
import type { ClassView } from "./layoutPreview";
import { useDebouncedPreview } from "./useDebouncedPreview";

type View = "land" | ClassView;

const VIEWS: readonly { id: View; label: string }[] = [
  { id: "land", label: "Land & sea" },
  { id: "provinces", label: "Geology" },
  { id: "plates", label: "Plates" },
];

const PREVIEW_WIDTH = 512;
const PREVIEW_HEIGHT = 256;
/** Wait for a pause in slider movement; a layout takes a few hundred milliseconds. */
const DEBOUNCE_MS = 150;

interface TectonicPreviewProps {
  /** `null` while a seed field holds no valid number. */
  params: TectonicParams | null;
  seaLevelOffsetM: number;
  onPreviewLayout: (req: LayoutPreviewRequest) => Promise<LayoutPreview>;
}

/** Live view of the plates, provinces, and coastlines that the created world will have. */
export function TectonicPreview({
  params,
  seaLevelOffsetM,
  onPreviewLayout,
}: TectonicPreviewProps) {
  const [view, setView] = useState<View>("land");
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const request = useMemo<LayoutPreviewRequest | null>(
    () => (params ? { tectonics: params, width: PREVIEW_WIDTH, height: PREVIEW_HEIGHT } : null),
    [params],
  );
  const { data: layout, loading, error } = useDebouncedPreview(
    request,
    onPreviewLayout,
    DEBOUNCE_MS,
  );

  const oceanPct = useMemo(
    () =>
      layout
        ? computeOceanPct(layout.elevation, layout.width, layout.height, seaLevelOffsetM)
        : null,
    [layout, seaLevelOffsetM],
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !layout) return;
    const { width, height, elevation } = layout;
    if (view === "land") {
      renderElevationPreview(canvas, elevation, width, height, seaLevelOffsetM);
    } else {
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      const pixels = classViewPixels(layout, view, seaLevelOffsetM);
      canvas.getContext("2d")?.putImageData(new ImageData(pixels, width, height), 0, 0);
    }
  }, [layout, view, seaLevelOffsetM]);

  const legend = useMemo((): readonly (readonly [string, Rgb | undefined])[] => {
    if (view === "plates") {
      return BOUNDARY_NAMES.map((name, i) => [name, BOUNDARY_COLORS[i]] as const);
    }
    if (view === "provinces" && layout) {
      return provincesOnLand(layout, seaLevelOffsetM).map(
        (id) => [PROVINCE_NAMES[id] ?? "", PROVINCE_COLORS[id]] as const,
      );
    }
    return [];
  }, [layout, seaLevelOffsetM, view]);

  return (
    <div className="overflow-hidden rounded-sm border border-line bg-sunken">
      <div className="relative flex aspect-2/1 max-h-[200px] w-full items-center justify-center bg-sunken">
        <canvas
          ref={canvasRef}
          data-testid="tectonic-preview-canvas"
          className={`mx-auto block aspect-2/1 max-h-[200px] ${layout ? "" : "opacity-0"}`}
        />
        {!layout && (
          <span
            data-testid="tectonic-preview-placeholder"
            className="pointer-events-none absolute inset-0 flex items-center justify-center font-mono text-[10px] text-ink-muted"
          >
            {error ?? "Generating preview…"}
          </span>
        )}
      </div>
      <div className="flex items-center justify-between gap-2 border-t border-line bg-panel px-2 py-1">
        <div role="group" aria-label="Preview view" className="flex gap-1">
          {VIEWS.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={view === id}
              data-testid={`tectonic-view-${id}`}
              onClick={() => setView(id)}
              className={`rounded-xs border px-2 py-0.5 text-[10px] font-medium transition ${
                view === id
                  ? "border-brass-line bg-brass-soft text-brass"
                  : "border-line bg-panel-raised text-ink-muted hover:border-line-strong hover:text-ink"
              }`}
            >
              {label}
            </button>
          ))}
        </div>
        <span
          data-testid="tectonic-preview-status"
          className={`truncate font-mono text-[10px] ${error ? "text-danger" : "text-ink-muted"}`}
        >
          {error ??
            (loading || oceanPct === null ? "Updating…" : `${Math.round(oceanPct)}% ocean`)}
        </span>
      </div>
      <div className="min-h-[3.4rem] border-t border-line bg-panel px-2 py-1 text-[10px] text-ink-muted">
        {legend.length > 0 ? (
          <ul className="flex flex-wrap gap-x-2.5 gap-y-0.5">
            {legend.map(([name, color]) => (
              <li key={name} className="flex items-center gap-1">
                <span
                  aria-hidden="true"
                  className="h-2 w-2 rounded-xs"
                  style={{ backgroundColor: color ? cssRgb(color) : undefined }}
                />
                {name}
              </li>
            ))}
          </ul>
        ) : (
          "Rough shape only. Mountains, rivers and finer coasts form when you create the world."
        )}
      </div>
    </div>
  );
}
