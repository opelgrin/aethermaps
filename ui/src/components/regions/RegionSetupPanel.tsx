import { useId, useState, type ReactNode } from "react";
import { ArrowRight, LoaderCircle, Map as MapIcon, Play, X } from "lucide-react";

import { REGION_BOUNDS, type RegionFrame } from "../../bridge";
import type { RegionMode } from "../../hooks/useRegionMode";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { DEFAULT_REGION } from "../../lib/engine.generated";
import { regionCellM } from "../../lib/regions";
import { formatCellSize, formatFrameSize, kmToMi, type UnitSystem } from "../../lib/units";
import { SeedField } from "../new-world/SeedField";
import { ProgressBar } from "../ui/ProgressBar";
import { StudioSlider } from "../ui/StudioSlider";

export const REGION_PANEL_WIDTH_PX = 272;

const FIELD =
  "w-full min-w-0 rounded-sm border border-line-strong bg-sunken px-2 py-1.5 text-ink placeholder:text-ink-subtle focus:border-brass focus:outline-none disabled:opacity-60 aria-invalid:border-danger";
const SECONDARY_BUTTON =
  "inline-flex items-center justify-center gap-1.5 rounded-sm border border-line-strong bg-panel-raised px-2.5 py-1.5 font-medium text-ink transition hover:bg-hover disabled:cursor-not-allowed disabled:opacity-50";
const PRIMARY_BUTTON =
  "inline-flex items-center justify-center gap-1.5 rounded-sm bg-ink px-2.5 py-1.5 font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50";

type Side = "width_km" | "height_km";

function sideText(km: number, units: UnitSystem): string {
  return String(Math.round(units === "imperial" ? kmToMi(km) : km));
}

/** Length of one side. Takes effect when the user leaves the field, so that they can type freely. */
function SideField({
  side,
  label,
  frame,
  disabled,
  onChange,
}: {
  side: Side;
  label: string;
  frame: RegionFrame;
  disabled: boolean;
  onChange: (frame: RegionFrame) => void;
}) {
  const id = useId();
  const units = useUnitSystem();
  const shown = sideText(frame[side], units);
  const [typed, setTyped] = useState<string | null>(null);
  const commit = () => {
    setTyped(null);
    const value = Number(typed);
    if (typed === null || typed.trim() === "" || !Number.isFinite(value) || typed === shown) return;
    const km = units === "imperial" ? value / kmToMi(1) : value;
    const { min, max } = REGION_BOUNDS[side];
    onChange({ ...frame, [side]: Math.round(Math.max(min, Math.min(max, km))) });
  };
  return (
    <div className="min-w-0 flex-1">
      <label htmlFor={id} className="mb-1 block text-[11px] text-ink-muted">
        {label} ({units === "imperial" ? "mi" : "km"})
      </label>
      <input
        id={id}
        type="text"
        inputMode="numeric"
        data-testid={`region-${side}`}
        value={typed ?? shown}
        disabled={disabled}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Escape") setTyped(null);
          // Leaving the field gives the keyboard back to the map.
          if (e.key === "Enter") e.currentTarget.blur();
        }}
        className={`${FIELD} font-mono`}
      />
    </div>
  );
}

/** Progress of the map being made, in place of the button that started it. */
function BuildProgress({ fraction, onCancel }: { fraction: number; onCancel: () => void }) {
  const [cancelling, setCancelling] = useState(false);
  const percent = Math.round(100 * fraction);
  return (
    <div data-testid="region-progress" className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin text-brass" />
        <span role="status" className="flex-1 font-medium text-ink">
          {cancelling ? "Cancelling…" : "Making the map"}
        </span>
        <span className="font-mono text-[10px] text-ink-muted tabular-nums">{percent}%</span>
      </div>
      <ProgressBar label="Regional map progress" percent={percent} />
      <button
        type="button"
        data-testid="region-cancel-build"
        disabled={cancelling}
        onClick={() => {
          setCancelling(true);
          onCancel();
        }}
        className={SECONDARY_BUTTON}
      >
        Cancel
      </button>
    </div>
  );
}

interface SimulationState {
  has: boolean;
  stale: boolean;
  running: boolean;
  /** Whether something else keeps the simulation from starting. */
  blocked: boolean;
  onRun: () => void;
}

/** Starts the map, or the simulation it needs first. */
function CreateButton({ mode, simulation }: { mode: RegionMode; simulation: SimulationState }) {
  if (simulation.has && !simulation.stale) {
    return (
      <button
        type="button"
        data-testid="region-create"
        disabled={!mode.canCreate || simulation.running || simulation.blocked}
        onClick={() => void mode.create()}
        className={PRIMARY_BUTTON}
      >
        <MapIcon className="h-3.5 w-3.5 text-brass" />
        Create map
      </button>
    );
  }
  return (
    <div data-testid="region-needs-simulation" className="flex flex-col gap-2">
      <p className="leading-relaxed text-ink-muted">
        {simulation.has
          ? "The world has changed since its last simulation. Run it again, so that the map gets the climate and rivers of the world as it is now."
          : "A regional map takes its climate and rivers from the world. Run the simulation first."}
      </p>
      <button
        type="button"
        data-testid="region-simulate"
        disabled={simulation.running || simulation.blocked}
        onClick={simulation.onRun}
        className={PRIMARY_BUTTON}
      >
        <Play className="h-3 w-3 fill-brass text-brass" />
        {simulation.running ? "Simulating…" : "Run simulation"}
      </button>
    </div>
  );
}

/** Settings of the map to be made in the drawn frame. */
function FrameSettings({
  mode,
  frame,
  onShowFrame,
}: {
  mode: RegionMode;
  frame: RegionFrame;
  onShowFrame: (frame: RegionFrame) => void;
}) {
  const nameId = useId();
  const units = useUnitSystem();
  const { draft, changeDraft, setFrame } = mode;
  const locked = mode.build !== null;
  return (
    <>
      <div>
        <label htmlFor={nameId} className="mb-1 block text-[11px] text-ink-muted">
          Name
        </label>
        <input
          id={nameId}
          type="text"
          data-testid="region-name"
          maxLength={80}
          placeholder={mode.defaultName}
          value={draft.name}
          disabled={locked}
          onChange={(e) => changeDraft({ name: e.target.value })}
          className={FIELD}
        />
      </div>
      <div>
        <div className="flex gap-2">
          <SideField side="width_km" label="Width" frame={frame} disabled={locked} onChange={setFrame} />
          <SideField side="height_km" label="Height" frame={frame} disabled={locked} onChange={setFrame} />
        </div>
        <div className="mt-1.5 flex items-center justify-between gap-2 text-[11px] text-ink-muted">
          <span title="Larger maps have larger cells">
            Cells of {formatCellSize(regionCellM(frame), units)}
          </span>
          <span className="flex gap-3">
            <button
              type="button"
              data-testid="region-zoom-to-frame"
              onClick={() => onShowFrame(frame)}
              className="font-medium text-brass hover:underline"
            >
              Zoom to frame
            </button>
            <button
              type="button"
              data-testid="region-draw-again"
              disabled={locked}
              onClick={() => setFrame(null)}
              className="font-medium text-brass hover:underline disabled:opacity-50"
            >
              Draw again
            </button>
          </span>
        </div>
      </div>
      <StudioSlider
        label="Ruggedness"
        value={draft.ruggedness}
        min={REGION_BOUNDS.ruggedness.min}
        max={REGION_BOUNDS.ruggedness.max}
        step={REGION_BOUNDS.ruggedness.step}
        unit="×"
        disabled={locked}
        onChange={(ruggedness) => changeDraft({ ruggedness })}
      />
      <SeedField
        id="region-variation"
        label="Variation"
        text={draft.variation}
        disabled={locked}
        onChange={(variation) => changeDraft({ variation })}
      />
    </>
  );
}

interface RegionSetupPanelProps {
  mode: RegionMode;
  simulation: SimulationState;
  onShowFrame: (frame: RegionFrame) => void;
}

function PanelNote({ children }: { children: ReactNode }) {
  return <p className="leading-relaxed text-ink-muted">{children}</p>;
}

/** Guides the user from drawing a frame to the finished regional map. */
export function RegionSetupPanel({ mode, simulation, onShowFrame }: RegionSetupPanelProps) {
  const units = useUnitSystem();
  const { frame, existing, build } = mode;
  return (
    <aside
      aria-label="New regional map"
      data-testid="region-setup-panel"
      style={{ width: REGION_PANEL_WIDTH_PX }}
      className="pointer-events-auto absolute top-3 right-3 z-20 flex max-h-[calc(100%-24px)] flex-col gap-3 overflow-y-auto rounded-md border border-line-strong/80 bg-panel/92 px-3 py-2.5 text-xs shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center justify-between">
        <h2 className="text-[13px] font-semibold text-ink">New regional map</h2>
        <button
          type="button"
          title="Close (R)"
          disabled={build !== null}
          onClick={mode.leave}
          className="rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink disabled:opacity-40"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      {frame ? (
        <>
          <FrameSettings mode={mode} frame={frame} onShowFrame={onShowFrame} />
          {build ? (
            <BuildProgress fraction={build.fraction} onCancel={mode.cancelBuild} />
          ) : (
            <CreateButton mode={mode} simulation={simulation} />
          )}
        </>
      ) : (
        <PanelNote>
          Drag a frame over the part of the world you want in detail, or click to place one of{" "}
          {formatFrameSize(DEFAULT_REGION.width_km, DEFAULT_REGION.height_km, units)}. Hold Space to move the map.
        </PanelNote>
      )}

      <div className="flex flex-col gap-2 border-t border-line pt-2.5">
        {existing && (
          <button
            type="button"
            data-testid="region-open"
            disabled={build !== null}
            onClick={mode.open}
            className={SECONDARY_BUTTON}
          >
            <span className="min-w-0 truncate">Open {existing.name}</span>
            <ArrowRight className="h-3.5 w-3.5 shrink-0" />
          </button>
        )}
        <p data-testid="region-not-saved" className="text-[11px] leading-relaxed text-ink-subtle">
          {existing && frame
            ? `The new map takes the place of ${existing.name}. Regional maps are not saved with the project yet.`
            : "Regional maps are not saved with the project yet. One is kept until you close it."}
        </p>
      </div>
    </aside>
  );
}
