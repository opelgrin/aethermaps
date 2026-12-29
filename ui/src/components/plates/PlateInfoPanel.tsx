import { memo } from "react";

import type { ContinentGeology, PlateInfo } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { BOUNDARY_NAMES, CONTINENT_GEOLOGIES } from "../../lib/engine.generated";
import { BOUNDARY_COLORS } from "../../lib/palette.generated";
import { boundarySetting, compassPoint, plateName, type BoundaryPiece } from "../../lib/plates";
import { formatPlateSpeed } from "../../lib/units";
import { PlateSwatch } from "./PlateSwatch";

export const PLATE_PANEL_WIDTH_PX = 256;

/** Speeds below this read as "0.0" and are left out (`cm/yr`). */
const SHOWN_CM_YR = 0.05;

function kindColor(kind: number): string {
  return `rgb(${(BOUNDARY_COLORS[kind - 1] ?? [0, 0, 0]).join(" ")})`;
}

/** Colour key of the boundary lines; takes the place of the layer legend. */
export function BoundaryLegend() {
  return (
    <div
      data-testid="plate-legend"
      className="flex flex-col gap-1 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-[11px] text-ink shadow-atlas backdrop-blur-md"
    >
      <span className="font-medium">Plate boundaries</span>
      {BOUNDARY_NAMES.map((name, index) => (
        <span key={name} className="flex items-center gap-2 text-ink-muted">
          <span
            aria-hidden="true"
            className="h-1 w-5 rounded-full ring-1 ring-backdrop/60"
            style={{ background: kindColor(index + 1) }}
          />
          {name}
        </span>
      ))}
    </div>
  );
}

type JoinPlates = (plate: number, other: number) => void;

function BoundaryDetails({ piece, onJoin }: { piece: BoundaryPiece; onJoin: JoinPlates | null }) {
  const units = useUnitSystem();
  const { name, kind, sinks, description } = boundarySetting(piece.setting);
  const { convergenceCmYr: closing, shearCmYr: sliding } = piece;
  const speeds = [
    Math.abs(closing) >= SHOWN_CM_YR &&
      `${closing > 0 ? "Closing" : "Spreading"} at ${formatPlateSpeed(Math.abs(closing), units)}`,
    sliding >= SHOWN_CM_YR && `Sliding at ${formatPlateSpeed(sliding, units)}`,
  ].filter((text) => text !== false);

  return (
    <div data-testid="boundary-details" className="flex flex-col gap-2">
      <div className="flex items-center gap-2 text-[13px] font-semibold text-ink">
        <span
          aria-hidden="true"
          className="h-1 w-5 rounded-full ring-1 ring-backdrop/60"
          style={{ background: kindColor(kind) }}
        />
        {name}
      </div>
      <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-ink">
        <PlateSwatch id={piece.lower} />
        <span className="text-ink-muted">{sinks ? "sinks beneath" : "meets"}</span>
        <PlateSwatch id={piece.upper} />
      </div>
      {speeds.length > 0 && (
        <div className="font-mono text-[11px] text-ink-muted">{speeds.join(" · ")}</div>
      )}
      <p className="leading-relaxed text-ink-muted">{description}</p>
      {onJoin && (
        <button
          type="button"
          data-testid="join-boundary-btn"
          title={`Make ${plateName(piece.lower)} part of ${plateName(piece.upper)}`}
          onClick={() => onJoin(piece.upper, piece.lower)}
          className="self-start rounded-sm border border-line-strong bg-panel-raised px-2 py-1 font-medium text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          Join these plates
        </button>
      )}
    </div>
  );
}

function PlateDetails({ plate }: { plate: PlateInfo }) {
  const units = useUnitSystem();
  const { continents } = plate;
  const what = continents === 0 ? "plate" : continents === 1 ? "continent" : "continents";
  const cargo =
    continents === 0
      ? "Ocean floor only"
      : continents === 1
        ? "Carries a continent"
        : `Carries ${continents} continents`;
  return (
    <div data-testid="plate-details" className="flex flex-col gap-2">
      <div className="text-[13px] font-semibold text-ink">
        <PlateSwatch id={plate.id} />
      </div>
      <div className="font-mono text-[11px] text-ink-muted">
        {cargo}
        {" · "}
        {formatPlateSpeed(plate.speed_cm_yr, units)} {compassPoint(plate.bearing_deg)}
      </div>
      <p className="leading-relaxed text-ink-muted">
        Drag the arrow to change where the plate is heading and how fast. Drag the numbered handle
        to move the {what} {continents > 1 ? "together" : "itself"}.
      </p>
    </div>
  );
}

/** Describes the land being painted, and how to paint it. */
function PaintDetails({ geology }: { geology: ContinentGeology }) {
  const kind = CONTINENT_GEOLOGIES.find((item) => item.id === geology);
  return (
    <div data-testid="paint-details" className="flex flex-col gap-2">
      <div className="text-[13px] font-semibold text-ink">{kind?.name}</div>
      <p data-testid="continent-geology-text" className="leading-relaxed text-ink">
        {kind?.description}
      </p>
      <p className="leading-relaxed text-ink-muted">
        Paint about where the land goes, or click for a round continent. The coast takes its own
        shape. Paint on from a continent you painted to extend it.
      </p>
    </div>
  );
}

interface PlateInfoPanelProps {
  /** Kind of land in hand; `null` while the user is not painting. */
  painting: ContinentGeology | null;
  selected: PlateInfo | null;
  boundary: BoundaryPiece | null;
  /** Whether the world is a single plate of ocean floor. */
  isBlank: boolean;
  /** Joins the plates of the selected boundary; `null` while that is not possible. */
  onJoin: JoinPlates | null;
}

/** Explains the land being painted, or the selected boundary or plate, in plain words. */
export const PlateInfoPanel = memo(function PlateInfoPanel({
  painting,
  selected,
  boundary,
  isBlank,
  onJoin,
}: PlateInfoPanelProps) {
  return (
    <aside
      aria-label="Plate details"
      data-testid="plate-info-panel"
      style={{ width: PLATE_PANEL_WIDTH_PX }}
      className="pointer-events-auto absolute top-3 right-3 z-20 rounded-md border border-line-strong/80 bg-panel/92 px-3 py-2.5 text-xs shadow-atlas backdrop-blur-md"
    >
      {painting ? (
        <PaintDetails geology={painting} />
      ) : boundary ? (
        <BoundaryDetails piece={boundary} onJoin={onJoin} />
      ) : selected ? (
        <PlateDetails plate={selected} />
      ) : (
        <div className="flex flex-col gap-2">
          <div className="text-[13px] font-semibold text-ink">Edit plates</div>
          <p className="leading-relaxed text-ink-muted">
            {isBlank
              ? "One plate of ocean floor covers this world, and it does not move. Split it or add more plates, give them land, and choose where they are heading. Mountains, trenches, and islands form where plates meet."
              : "Arrows show where each plate is heading. Where plates meet, mountains, trenches, and islands form. Click a line to see which."}
          </p>
          <p className="leading-relaxed text-ink-muted">
            The map shows bare continents. Mountains and rivers appear once you build the terrain.
          </p>
        </div>
      )}
    </aside>
  );
});
