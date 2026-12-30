import { memo } from "react";

import type { RegionFrame } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { frameOutline, surroundsPole } from "../../lib/regions";
import { formatCellSize, formatFrameSize } from "../../lib/units";
import { pathOnScreen, surfacePath, type MapView, type ScreenPoint } from "../../webgl/mapView";
import { placedGrips } from "./frameDrag";

/** Regions shown on the world map while the user picks the place of a new one. */
export interface RegionCanvasView {
  /** Frame of the region to be made. */
  frame: RegionFrame | null;
  /** Cell size (`m`) chosen for `frame` under the current detail budget. */
  cellM: number | null;
  /** The region that was made last. */
  existing: (RegionFrame & { name: string }) | null;
  /** Takes the frame while the user draws or drags it; `null` while it must not change. */
  onChange: ((frame: RegionFrame | null) => void) | null;
}

/** Space between a frame and its label. */
const LABEL_GAP_PX = 10;
/** Room a label needs within the map. */
const LABEL_HALF_WIDTH_PX = 96;
const LABEL_HEIGHT_PX = 26;

/** Where a label goes: below the frame, or above it where there is no room. */
function labelPlace(view: MapView, points: readonly ScreenPoint[]): ScreenPoint | null {
  if (points.length === 0) return null;
  const [xs, ys] = [points.map((p) => p.x), points.map((p) => p.y)];
  const [left, right] = [Math.min(...xs), Math.max(...xs)];
  const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
  if (right < 0 || left > view.widthPx || bottom < 0 || top > view.heightPx) return null;
  const below = bottom + LABEL_GAP_PX;
  const y =
    below + LABEL_HEIGHT_PX <= view.heightPx
      ? below
      : Math.max(LABEL_GAP_PX, top - LABEL_GAP_PX - LABEL_HEIGHT_PX);
  const middle = (Math.max(0, left) + Math.min(view.widthPx, right)) / 2;
  const x = Math.max(LABEL_HALF_WIDTH_PX, Math.min(view.widthPx - LABEL_HALF_WIDTH_PX, middle));
  return { x, y };
}

function Outline({ view, frame, dashed }: { view: MapView; frame: RegionFrame; dashed: boolean }) {
  const path = frameOutline(frame);
  const line = surfacePath(view, path);
  const isClosed =
    !surroundsPole(frame) && pathOnScreen(view, path).every((point) => point !== null);
  const dash = dashed ? "6 5" : undefined;
  return (
    <g strokeLinejoin="round">
      {isClosed && <path d={line} className="fill-pin-ring" opacity={dashed ? 0.06 : 0.14} />}
      <path d={line} fill="none" stroke="#000" strokeOpacity={0.5} strokeWidth={dashed ? 3 : 4} strokeDasharray={dash} />
      <path d={line} fill="none" stroke="#fff" strokeWidth={dashed ? 1.25 : 2} strokeDasharray={dash} />
    </g>
  );
}

function FrameLabel({ view, frame, children }: { view: MapView; frame: RegionFrame; children: React.ReactNode }) {
  const outline = pathOnScreen(view, frameOutline(frame)).filter((point) => point !== null);
  const place = labelPlace(view, outline);
  if (!place) return null;
  return (
    <div
      style={{ left: place.x, top: place.y }}
      className="pointer-events-none absolute -translate-x-1/2 rounded-sm border border-line-strong/80 bg-panel/92 px-2 py-0.5 font-mono text-[11px] whitespace-nowrap text-ink shadow-atlas"
    >
      {children}
    </div>
  );
}

/** Outlines of regions on the world map; the map itself handles the pointer. */
export const RegionFrames = memo(function RegionFrames({
  view,
  regions: { frame, cellM, existing, onChange },
}: {
  view: MapView;
  regions: RegionCanvasView;
}) {
  const units = useUnitSystem();
  if (view.widthPx <= 0 || view.heightPx <= 0) return null;
  const grips = frame && onChange ? placedGrips(view, frame) : [];
  return (
    <>
      <svg aria-hidden="true" className="pointer-events-none absolute inset-0 h-full w-full">
        {existing && <Outline view={view} frame={existing} dashed />}
        {frame && (
          <g
            data-testid="region-frame"
            data-lat={frame.center_lat_deg.toFixed(2)}
            data-lon={frame.center_lon_deg.toFixed(2)}
            data-width-km={frame.width_km}
            data-height-km={frame.height_km}
          >
            <Outline view={view} frame={frame} dashed={false} />
            {grips.map(({ grip, at }) => (
              <rect
                key={`${grip.east}:${grip.north}`}
                data-testid={`region-grip-${grip.east}:${grip.north}`}
                x={at.x - 4}
                y={at.y - 4}
                width={8}
                height={8}
                rx={1.5}
                className="fill-brass"
                stroke="#fff"
                strokeWidth={1.5}
              />
            ))}
          </g>
        )}
      </svg>
      {existing && !frame && (
        <FrameLabel view={view} frame={existing}>
          {existing.name}
        </FrameLabel>
      )}
      {frame && (
        <FrameLabel view={view} frame={frame}>
          <span data-testid="region-size">
            {formatFrameSize(frame.width_km, frame.height_km, units)}
          </span>
          {cellM !== null && (
            <span className="text-ink-muted">
              {" "}
              · {formatCellSize(cellM, units)} cells
            </span>
          )}
        </FrameLabel>
      )}
    </>
  );
});
