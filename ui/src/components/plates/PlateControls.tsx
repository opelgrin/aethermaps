import { RotateCcw, RotateCw, Trash2 } from "lucide-react";

import { PLATE_EDIT_BOUNDS } from "../../bridge";
import type { PlateEdit, PlateInfo } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { compassPoint, newGesture, plateName } from "../../lib/plates";
import { formatDistanceKm, formatPlateSpeed } from "../../lib/units";
import { StudioSlider } from "../ui/StudioSlider";

export const PANEL_BUTTON =
  "inline-flex items-center gap-1.5 rounded-sm border border-line-strong bg-panel-raised px-2 py-1 font-medium text-ink-muted transition hover:bg-hover hover:text-ink disabled:cursor-not-allowed disabled:opacity-40";

const ICON_BUTTON = "rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink";

const TURN_STEP_DEG = 10;

/** Signed spin; a value that rounds to zero has no sign. */
function formatSpin(degPerMyr: number): string {
  const size = Math.abs(degPerMyr).toFixed(2);
  if (Number(size) === 0) return size;
  return `${degPerMyr > 0 ? "+" : "−"}${size}`;
}

type EditPlates = (edit: PlateEdit, gesture: string) => void;

export interface PlateControlsProps {
  plate: PlateInfo;
  /** Whether the world is a single plate of ocean floor, which cannot be removed. */
  isBlank: boolean;
  onEdit: EditPlates;
  onRemoveContinent: () => void;
}

/** Turns or removes what the plate carries. */
function ContinentActions({ plate, onEdit, onRemoveContinent }: Omit<PlateControlsProps, "isBlank">) {
  const several = plate.continents > 1;
  const cargo = several ? "these continents" : "this continent";
  const turn = (turn_deg: number) =>
    onEdit({ kind: "turn", plate: plate.id, turn_deg }, newGesture());
  return (
    <div className="flex items-center gap-0.5">
      <span className="mr-0.5 text-ink-muted">Turn</span>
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
        title={`Remove ${several ? "one of these continents" : "this continent"}; ocean floor takes its place`}
        onClick={onRemoveContinent}
        className={`${PANEL_BUTTON} ml-auto`}
      >
        <Trash2 className="h-3.5 w-3.5" />
        {several ? "Remove one" : "Remove continent"}
      </button>
    </div>
  );
}

/** Everything that can be changed about the selected plate, besides dragging it on the map. */
export function PlateControls({ plate, isBlank, onEdit, onRemoveContinent }: PlateControlsProps) {
  const units = useUnitSystem();
  const { id, speed_cm_yr, bearing_deg, spin_deg_per_myr, radius_km, continents } = plate;
  const setMotion = (change: Partial<PlateInfo>, control: string) =>
    onEdit(
      { kind: "set_motion", plate: id, speed_cm_yr, bearing_deg, spin_deg_per_myr, ...change },
      `${control}-${id}`,
    );

  return (
    <div data-testid="plate-controls" className="flex flex-col gap-2">
      <StudioSlider
        label="Speed"
        value={speed_cm_yr}
        {...PLATE_EDIT_BOUNDS.speed_cm_yr}
        valueText={`${formatPlateSpeed(speed_cm_yr, units)} ${compassPoint(bearing_deg)}`}
        onChange={(value) => setMotion({ speed_cm_yr: value }, "speed")}
      />
      <StudioSlider
        label="Spin"
        value={spin_deg_per_myr}
        {...PLATE_EDIT_BOUNDS.spin_deg_per_myr}
        valueText={`${formatSpin(spin_deg_per_myr)}°/Myr`}
        onChange={(value) => setMotion({ spin_deg_per_myr: value }, "spin")}
      />
      {continents === 0 && radius_km !== null && (
        <StudioSlider
          label="Reach"
          value={radius_km}
          {...PLATE_EDIT_BOUNDS.radius_km}
          valueText={formatDistanceKm(radius_km, units)}
          onChange={(value) =>
            onEdit({ kind: "resize_ocean_plate", plate: id, radius_km: value }, `reach-${id}`)
          }
        />
      )}
      {continents > 0 ? (
        <ContinentActions plate={plate} onEdit={onEdit} onRemoveContinent={onRemoveContinent} />
      ) : (
        <button
          type="button"
          data-testid="remove-plate-btn"
          disabled={isBlank}
          title={
            isBlank
              ? "A world needs at least one plate"
              : `Remove ${plateName(id)}; its neighbours take over the ocean floor`
          }
          onClick={() => onEdit({ kind: "remove_ocean_plate", plate: id }, newGesture())}
          className={`${PANEL_BUTTON} self-end`}
        >
          <Trash2 className="h-3.5 w-3.5" />
          Remove plate
        </button>
      )}
    </div>
  );
}
