import { memo } from "react";
import { RotateCcw, RotateCw, Trash2 } from "lucide-react";

import { PLATE_EDIT_BOUNDS } from "../../bridge";
import type { ContinentGeology, PlateEdit, PlateInfo } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import type { PlateTool } from "../../hooks/usePlateEditor";
import { CONTINENT_GEOLOGIES } from "../../lib/engine.generated";
import { compassPoint, newGesture, plateName } from "../../lib/plates";
import { formatDistanceKm, formatPlateSpeed } from "../../lib/units";
import { StudioSlider } from "../ui/StudioSlider";
import { PlateSwatch } from "./PlateSwatch";

interface PlateOptionsBarProps {
  selected: PlateInfo | null;
  tool: PlateTool;
  /** Kind of land to paint, and the width of the stroke. */
  geology: ContinentGeology;
  widthKm: number;
  /** Whether the world is a single plate of ocean floor, which cannot be removed. */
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
  onRemoveContinent: () => void;
  onEdit: (edit: PlateEdit, gesture: string) => void;
  onCancel: () => void;
  onBuild: () => void;
}

/** Signed spin; a value that rounds to zero has no sign. */
function formatSpin(degPerMyr: number): string {
  const size = Math.abs(degPerMyr).toFixed(2);
  if (Number(size) === 0) return size;
  return `${degPerMyr > 0 ? "+" : "−"}${size}`;
}

const TOOL_HINTS: Record<PlateTool, string> = {
  select: "Click a plate or a boundary",
  add: "Click open ocean to add a plate",
  split: "Drag a line across a plate to split it",
  join: "Click a plate, then the neighbour to join it with",
  continent: "Click, or paint a shape",
  remove_continent: "Click the continent to remove",
};

/** Where to start in a world without plates or land. */
const BLANK_HINT = "Split this ocean (S), add plates (A), or paint continents (C)";

const TURN_STEP_DEG = 10;
const ICON_BUTTON =
  "rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink";

function PlateControls({
  plate,
  isBlank,
  onRemoveContinent,
  onEdit,
}: {
  plate: PlateInfo;
  isBlank: boolean;
  onRemoveContinent: () => void;
  onEdit: (edit: PlateEdit, gesture: string) => void;
}) {
  const units = useUnitSystem();
  const { id, speed_cm_yr, bearing_deg, spin_deg_per_myr, radius_km, continents } = plate;
  const cargo = continents > 1 ? "these continents" : "this continent";
  const setMotion = (change: Partial<PlateInfo>, control: string) =>
    onEdit(
      { kind: "set_motion", plate: id, speed_cm_yr, bearing_deg, spin_deg_per_myr, ...change },
      `${control}-${id}`,
    );
  const turn = (turn_deg: number) => onEdit({ kind: "turn", plate: id, turn_deg }, newGesture());

  return (
    <>
      <span data-testid="selected-plate" className="font-medium text-ink">
        <PlateSwatch id={id} />
      </span>
      <div className="h-3.5 w-px bg-line" />
      <StudioSlider
        label="Speed"
        layout="inline"
        value={speed_cm_yr}
        {...PLATE_EDIT_BOUNDS.speed_cm_yr}
        valueText={`${formatPlateSpeed(speed_cm_yr, units)} ${compassPoint(bearing_deg)}`}
        trackWidthClass="w-20"
        valueWidthClass="w-20"
        onChange={(value) => setMotion({ speed_cm_yr: value }, "speed")}
      />
      <StudioSlider
        label="Spin"
        layout="inline"
        value={spin_deg_per_myr}
        {...PLATE_EDIT_BOUNDS.spin_deg_per_myr}
        valueText={`${formatSpin(spin_deg_per_myr)}°/Myr`}
        trackWidthClass="w-14"
        valueWidthClass="w-20"
        onChange={(value) => setMotion({ spin_deg_per_myr: value }, "spin")}
      />
      {continents > 0 ? (
        <div className="flex items-center gap-0.5">
          <span className="mr-0.5 text-[11px] text-ink-muted">Turn</span>
          <button
            type="button"
            data-testid="turn-left-btn"
            title={`Turn ${cargo} ${TURN_STEP_DEG}° counterclockwise`}
            aria-label="Turn continent counterclockwise"
            onClick={() => turn(-TURN_STEP_DEG)}
            className={ICON_BUTTON}
          >
            <RotateCcw className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            data-testid="turn-right-btn"
            title={`Turn ${cargo} ${TURN_STEP_DEG}° clockwise`}
            aria-label="Turn continent clockwise"
            onClick={() => turn(TURN_STEP_DEG)}
            className={ICON_BUTTON}
          >
            <RotateCw className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            data-testid="remove-continent-btn"
            title={`Remove ${continents > 1 ? "one of these continents" : "this continent"}; ocean floor takes its place`}
            aria-label="Remove continent"
            onClick={onRemoveContinent}
            className={`${ICON_BUTTON} ml-1`}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
        </div>
      ) : (
        <>
          {radius_km !== null && (
            <StudioSlider
              label="Reach"
              layout="inline"
              value={radius_km}
              {...PLATE_EDIT_BOUNDS.radius_km}
              valueText={formatDistanceKm(radius_km, units)}
              trackWidthClass="w-16"
              valueWidthClass="w-14"
              onChange={(value) =>
                onEdit({ kind: "resize_ocean_plate", plate: id, radius_km: value }, `reach-${id}`)
              }
            />
          )}
          <button
            type="button"
            data-testid="remove-plate-btn"
            disabled={isBlank}
            title={
              isBlank
                ? "A world needs at least one plate"
                : `Remove ${plateName(id)}; its neighbours take over the ocean floor`
            }
            aria-label={`Remove ${plateName(id)}`}
            onClick={() => onEdit({ kind: "remove_ocean_plate", plate: id }, newGesture())}
            className={`${ICON_BUTTON} disabled:cursor-not-allowed disabled:opacity-40`}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
        </>
      )}
    </>
  );
}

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
  const kind = CONTINENT_GEOLOGIES.find((item) => item.id === geology);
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
      <span data-testid="continent-geology-text" className="text-ink">
        {kind?.description}
      </span>
      <div className="h-3.5 w-px bg-line" />
      <StudioSlider
        label="Width"
        layout="inline"
        value={widthKm}
        {...PLATE_EDIT_BOUNDS.continent_width_km}
        valueText={formatDistanceKm(widthKm, units)}
        trackWidthClass="w-20"
        valueWidthClass="w-14"
        onChange={onWidth}
      />
      <span data-testid="plate-tool-hint" className="text-ink-muted">
        {TOOL_HINTS.continent}
      </span>
    </>
  );
}

/** Controls of the "Edit plates" task: the selected plate, the ocean, and how to finish. */
export const PlateOptionsBar = memo(function PlateOptionsBar({
  selected,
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
  onRemoveContinent,
  onEdit,
  onCancel,
  onBuild,
}: PlateOptionsBarProps) {
  const percent = (share: number) => `${Math.round(share * 100)}%`;
  return (
    <div
      data-testid="plate-options-bar"
      className="pointer-events-auto flex max-w-full flex-wrap items-center justify-center gap-x-4 gap-y-1.5 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-xs whitespace-nowrap shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center gap-2.5">
        {tool === "select" && selected ? (
          <PlateControls
            key={selected.id}
            plate={selected}
            isBlank={isBlank}
            onRemoveContinent={onRemoveContinent}
            onEdit={onEdit}
          />
        ) : tool === "continent" ? (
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
      </div>
      {/* Drops to a second row in narrow windows, so that the way out is always in sight. */}
      <div className="flex items-center gap-2.5">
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
