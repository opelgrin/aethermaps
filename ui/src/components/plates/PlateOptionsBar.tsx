import { memo } from "react";

import { PLATE_EDIT_BOUNDS } from "../../bridge";
import type { ContinentGeology, PlateInfo } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import type { PlateTool } from "../../hooks/usePlateEditor";
import { CONTINENT_GEOLOGIES } from "../../lib/engine.generated";
import { formatDistanceKm } from "../../lib/units";
import { PutDownToolButton } from "../ui/PutDownToolButton";
import { StudioSlider } from "../ui/StudioSlider";
import { PlateSwatch } from "./PlateSwatch";

interface PlateOptionsBarProps {
  selected: PlateInfo | null;
  /** Whether a boundary is selected instead of a plate. */
  hasBoundary: boolean;
  tool: PlateTool;
  /** Kind of land to paint, and the width of the stroke. */
  geology: ContinentGeology;
  widthKm: number;
  /** Whether the world is a single plate of ocean floor. */
  isBlank: boolean;
  /** Share of the surface under water; `null` until the first preview arrives. */
  oceanFraction: number | null;
  /** Share the world started with; `null` if it had no land, so that there is none to keep. */
  originalOceanFraction: number | null;
  keepOceanShare: boolean;
  changeCount: number;
  onKeepOceanShare: (keep: boolean) => void;
  onGeology: (geology: ContinentGeology) => void;
  onWidth: (widthKm: number) => void;
  onPutDownTool: () => void;
  onCancel: () => void;
  onBuild: () => void;
}

/** What to do next; the side panel explains how to paint, as that takes more words. */
const TOOL_HINTS: Record<Exclude<PlateTool, "continent">, string> = {
  select: "Click a plate or a boundary",
  add: "Click open ocean to add a plate",
  split: "Drag a line across a plate to split it",
  join: "Click a plate, then the neighbour to join it with",
  remove_continent: "Click the continent to remove",
};

/** Where to start in a world without plates or land. */
const BLANK_HINT = "Split this ocean (S), add plates (A), or paint continents (C)";

/** Kind of land and width of the stroke for the continent tool. */
function ContinentControls({
  geology,
  widthKm,
  onGeology,
  onWidth,
}: {
  geology: ContinentGeology;
  widthKm: number;
  onGeology: (geology: ContinentGeology) => void;
  onWidth: (widthKm: number) => void;
}) {
  const units = useUnitSystem();
  return (
    <>
      <label className="flex items-center gap-1.5 text-ink-muted">
        Land
        <select
          data-testid="continent-geology-select"
          value={geology}
          onChange={(e) => {
            const chosen = CONTINENT_GEOLOGIES.find((item) => item.id === e.target.value);
            if (chosen) onGeology(chosen.id);
          }}
          className="rounded-sm border border-line-strong bg-panel-raised px-1.5 py-0.5 text-xs text-ink focus:border-brass focus:outline-none"
        >
          {CONTINENT_GEOLOGIES.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
      </label>
      <StudioSlider
        label="Width"
        layout="inline"
        value={widthKm}
        {...PLATE_EDIT_BOUNDS.continent_width_km}
        valueText={formatDistanceKm(widthKm, units)}
        trackWidthClass="w-10 @3xl:w-20"
        valueWidthClass="w-14"
        onChange={onWidth}
      />
    </>
  );
}

/**
 * Settings of the plate tool in hand, the ocean, and how to finish. What is selected has its controls
 * in the side panel.
 */
export const PlateOptionsBar = memo(function PlateOptionsBar({
  selected,
  hasBoundary,
  tool,
  geology,
  widthKm,
  isBlank,
  oceanFraction,
  originalOceanFraction,
  keepOceanShare,
  changeCount,
  onKeepOceanShare,
  onGeology,
  onWidth,
  onPutDownTool,
  onCancel,
  onBuild,
}: PlateOptionsBarProps) {
  const percent = (share: number) => `${Math.round(share * 100)}%`;
  return (
    <div
      data-testid="plate-options-bar"
      className="pointer-events-auto flex max-w-full flex-wrap items-center justify-center gap-x-4 gap-y-1.5 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-xs whitespace-nowrap shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center gap-2 empty:hidden @3xl:gap-2.5">
        {tool === "select" && (selected || hasBoundary) ? null : tool === "continent" ? (
          <ContinentControls
            geology={geology}
            widthKm={widthKm}
            onGeology={onGeology}
            onWidth={onWidth}
          />
        ) : (
          <span data-testid="plate-tool-hint" className="text-ink-muted">
            {tool === "join" && selected ? (
              <>
                Click a neighbour to join it with <PlateSwatch id={selected.id} />
              </>
            ) : tool === "select" && isBlank ? (
              BLANK_HINT
            ) : (
              TOOL_HINTS[tool]
            )}
          </span>
        )}
        {tool !== "select" && <PutDownToolButton onClick={onPutDownTool} />}
      </div>
      {/* Drops to a second row in narrow windows, so that the way out is always in sight. */}
      <div className="flex items-center gap-2 @3xl:gap-2.5">
        <span data-testid="plate-ocean-share" className="font-mono text-[11px] text-ink">
          {oceanFraction === null ? "…" : `Ocean ${percent(oceanFraction)}`}
        </span>
        {originalOceanFraction !== null && (
          <label
            title="Raise or lower the sea so that the ocean always covers the share the world started with"
            className="flex cursor-pointer items-center gap-1.5 text-[11px] text-ink-muted hover:text-ink"
          >
            <input
              type="checkbox"
              data-testid="keep-ocean-toggle"
              checked={keepOceanShare}
              onChange={(e) => onKeepOceanShare(e.target.checked)}
              className="accent-verdigris"
            />
            Keep {percent(originalOceanFraction)}
          </label>
        )}
        <div className="h-3.5 w-px bg-line" />
        <button
          type="button"
          data-testid="cancel-plates-btn"
          onClick={onCancel}
          className="rounded-sm px-2 py-1 font-medium text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          Cancel
        </button>
        <button
          type="button"
          data-testid="build-terrain-btn"
          disabled={changeCount === 0}
          title={changeCount === 0 ? "Change a plate first" : "Replace the terrain with one built from these plates"}
          onClick={onBuild}
          className="rounded-sm bg-ink px-2.5 py-1 font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50"
        >
          Build terrain
        </button>
      </div>
    </div>
  );
});
