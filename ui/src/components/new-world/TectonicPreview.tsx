import { useEffect, useMemo, useRef, useState } from "react";

import { errorText } from "../../bridge";
import type { LayoutPreview, LayoutPreviewRequest, TectonicParams } from "../../bridge";
import { BOUNDARY_NAMES, PROVINCE_NAMES } from "../../lib/engine.generated";
import { BOUNDARY_COLORS, PROVINCE_COLORS } from "../../lib/palette.generated";
import type { Rgb } from "../../lib/palette.generated";
import { renderElevationPreview } from "./elevationPreview";
import { classViewPixels, provincesOnLand } from "./layoutPreview";
import type { ClassView } from "./layoutPreview";

type View = "land" | ClassView;

const VIEWS: readonly { id: View; label: string }[] = [
  { id: "land", label: "Land & sea" },
  { id: "provinces", label: "Provinces" },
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
  const [layout, setLayout] = useState<LayoutPreview | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [oceanPct, setOceanPct] = useState<number | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    if (!params) return;
    let stale = false;
    const timer = window.setTimeout(() => {
      setLoading(true);
      onPreviewLayout({ tectonics: params, width: PREVIEW_WIDTH, height: PREVIEW_HEIGHT })
        .then((next) => {
          if (stale) return;
          setLayout(next);
          setError(null);
        })
        .catch((err: unknown) => {
          if (!stale) setError(errorText(err));
        })
        .finally(() => {
          if (!stale) setLoading(false);
        });
    }, DEBOUNCE_MS);
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
  }, [params, onPreviewLayout]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !layout) return;
    const { width, height, elevation } = layout;
    // Drawing the land first also measures it, whichever view is shown.
    setOceanPct(renderElevationPreview(canvas, elevation, width, height, seaLevelOffsetM).oceanPct);
    if (view !== "land") {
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
      <canvas
        ref={canvasRef}
        data-testid="tectonic-preview-canvas"
        className="mx-auto block aspect-2/1 max-h-[200px]"
      />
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
                  style={{ backgroundColor: color ? `rgb(${color.join(" ")})` : undefined }}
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
