import { useId, useState } from "react";
import { ArrowRight, LoaderCircle, Map as MapIcon, Pencil, RefreshCw, Trash2, X } from "lucide-react";

import { REGION_BOUNDS, type RegionDetail, type RegionFrame, type RegionMeta } from "../../bridge";
import type { RegionMode, SimulationIssue } from "../../hooks/useRegionMode";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { DEFAULT_REGION, REGION_DETAIL_TIERS } from "../../lib/engine.generated";
import { clampSide, regionCells } from "../../lib/regions";
import { shortcutLabel } from "../../lib/shortcuts";
import {
  distanceFromDisplay,
  distanceToDisplay,
  distanceUnit,
  formatCellSize,
  formatFrameSize,
} from "../../lib/units";
import { SeedField } from "../ui/SeedField";
import { ProgressBar } from "../ui/ProgressBar";
import { StudioSlider } from "../ui/StudioSlider";

export const REGION_PANEL_WIDTH_PX = 272;

const FIELD =
  "w-full min-w-0 rounded-sm border border-line-strong bg-sunken px-2 py-1.5 text-ink placeholder:text-ink-subtle focus:border-brass focus:outline-none disabled:opacity-60 aria-invalid:border-danger";
const SECONDARY_BUTTON =
  "inline-flex items-center justify-center gap-1.5 rounded-sm border border-line-strong bg-panel-raised px-2.5 py-1.5 font-medium text-ink transition hover:bg-hover disabled:cursor-not-allowed disabled:opacity-50";
const PRIMARY_BUTTON =
  "inline-flex items-center justify-center gap-1.5 rounded-sm bg-ink px-2.5 py-1.5 font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50";

const DETAILS = Object.keys(REGION_DETAIL_TIERS) as RegionDetail[];

type Side = "width_km" | "height_km";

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
  const shown = String(Math.round(distanceToDisplay(frame[side], units)));
  const [typed, setTyped] = useState<string | null>(null);
  const commit = () => {
    setTyped(null);
    const value = Number(typed);
    if (typed === null || typed.trim() === "" || !Number.isFinite(value) || typed === shown) return;
    onChange({ ...frame, [side]: Math.round(clampSide(distanceFromDisplay(value, units), side)) });
  };
  return (
    <div className="min-w-0 flex-1">
      <label htmlFor={id} className="mb-1 block text-[11px] text-ink-muted">
        {label} ({distanceUnit(units)})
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

/** Progress of a map being made or updated. */
function BuildProgress({
  fraction,
  label = "Making the map",
  onCancel,
}: {
  fraction: number;
  label?: string;
  onCancel: () => void;
}) {
  const [cancelling, setCancelling] = useState(false);
  const percent = Math.round(100 * fraction);
  return (
    <div data-testid="region-progress" className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin text-brass" />
        <span role="status" className="flex-1 font-medium text-ink">
          {cancelling ? "Cancelling…" : label}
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

const SIMULATION_NOTES: Record<NonNullable<SimulationIssue>, string> = {
  running: "Wait for the simulation to finish before making the map.",
  outdated: `The world has changed since its last simulation. Run Simulate (${shortcutLabel("world.simulate")}) in the top bar first.`,
  missing: `A regional map takes its climate and rivers from the world. Run Simulate (${shortcutLabel("world.simulate")}) in the top bar first.`,
};

/** Starts the map, or explains why the world must be simulated first. */
function CreateButton({ mode }: { mode: RegionMode }) {
  return (
    <div className="flex flex-col gap-2">
      {mode.simulationIssue && (
        <p data-testid="region-needs-simulation" className="leading-relaxed text-ink-muted">
          {SIMULATION_NOTES[mode.simulationIssue]}
        </p>
      )}
      <button
        type="button"
        data-testid="region-create"
        disabled={!mode.canCreate}
        onClick={() => void mode.create()}
        className={PRIMARY_BUTTON}
      >
        <MapIcon className="h-3.5 w-3.5 text-brass" />
        Create map
      </button>
    </div>
  );
}

/** Settings of the map to be made in the drawn frame. */
function FrameSettings({
  mode,
  frame,
  cellM,
  onShowFrame,
}: {
  mode: RegionMode;
  frame: RegionFrame;
  cellM: number;
  onShowFrame: (frame: RegionFrame) => void;
}) {
  const nameId = useId();
  const units = useUnitSystem();
  const { draft, changeDraft, setFrame } = mode;
  const locked = mode.busy;
  const [cols, rows] = regionCells(frame, cellM);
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
        <div className="mt-1.5 flex items-center justify-end gap-3 text-[11px]">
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
        </div>
      </div>
      <div>
        <span className="mb-1 block text-[11px] text-ink-muted">Detail</span>
        <div
          role="radiogroup"
          aria-label="Region detail"
          className="grid grid-cols-3 gap-0.5 rounded-sm border border-line-strong bg-sunken p-0.5"
        >
          {DETAILS.map((detail) => {
            const active = draft.detail === detail;
            return (
              <button
                key={detail}
                type="button"
                role="radio"
                aria-checked={active}
                data-testid={`region-detail-${detail}`}
                disabled={locked}
                onClick={() => changeDraft({ detail })}
                className={`rounded-xs px-1.5 py-1 text-[11px] font-medium transition disabled:opacity-50 ${
                  active
                    ? "bg-panel-raised text-ink shadow-xs"
                    : "text-ink-muted hover:text-ink"
                }`}
              >
                {REGION_DETAIL_TIERS[detail].label}
              </button>
            );
          })}
        </div>
        <p
          data-testid="region-grid-summary"
          title="Cell size is chosen to fit the frame and its hidden border inside the detail budget"
          className="mt-1 font-mono text-[11px] text-ink-muted tabular-nums"
        >
          {cols} × {rows} · {formatCellSize(cellM, units)} cells
        </p>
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

const ICON_BUTTON =
  "rounded-xs p-1 text-ink-muted transition hover:bg-hover hover:text-ink disabled:cursor-not-allowed disabled:opacity-40";

interface SavedRegionProps {
  region: RegionMeta;
  mode: RegionMode;
  disabled: boolean;
}

/** Field that renames a saved region when the user leaves it. */
function RenameField({
  region,
  mode,
  onDone,
}: Omit<SavedRegionProps, "disabled"> & { onDone: () => void }) {
  const [name, setName] = useState(region.name);
  const commit = () => {
    const next = name.trim();
    onDone();
    if (next && next !== region.name) void mode.rename(region.id, next);
  };
  return (
    <input
      type="text"
      autoFocus
      data-testid="region-rename-input"
      maxLength={80}
      value={name}
      onChange={(e) => setName(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Escape") onDone();
        if (e.key === "Enter") e.currentTarget.blur();
      }}
      className="min-w-0 flex-1 rounded-xs border border-brass-line bg-panel px-1.5 py-0.5 text-xs text-ink focus:outline-none"
    />
  );
}

/** Buttons that rename, update, and delete a saved region. */
function RegionActions({
  region,
  mode,
  disabled,
  onRename,
}: SavedRegionProps & { onRename: () => void }) {
  const [confirmDelete, setConfirmDelete] = useState(false);
  if (confirmDelete) {
    return (
      <>
        <button
          type="button"
          data-testid="region-delete-confirm"
          disabled={disabled}
          onClick={() => {
            setConfirmDelete(false);
            void mode.remove(region.id);
          }}
          className="rounded-xs bg-danger-soft px-1.5 py-0.5 text-[10px] font-medium text-danger hover:bg-danger/20"
        >
          Delete
        </button>
        <button
          type="button"
          onClick={() => setConfirmDelete(false)}
          className="rounded-xs px-1 py-0.5 text-[10px] text-ink-muted hover:text-ink"
        >
          Cancel
        </button>
      </>
    );
  }
  return (
    <>
      <button
        type="button"
        data-testid="region-rename"
        title="Rename region"
        aria-label={`Rename ${region.name}`}
        disabled={disabled}
        onClick={onRename}
        className={ICON_BUTTON}
      >
        <Pencil className="h-3 w-3" />
      </button>
      <button
        type="button"
        data-testid="region-update"
        title={
          mode.canUpdate
            ? "Update region from the current world"
            : "Run Simulate first to update this region"
        }
        aria-label={`Update ${region.name}`}
        disabled={disabled || !mode.canUpdate}
        onClick={() => void mode.update(region.id)}
        className={`${ICON_BUTTON} ${region.outdated && mode.canUpdate ? "text-brass hover:text-brass" : ""}`}
      >
        <RefreshCw className="h-3 w-3" />
      </button>
      <button
        type="button"
        data-testid="region-delete"
        title="Delete region"
        aria-label={`Delete ${region.name}`}
        disabled={disabled}
        onClick={() => setConfirmDelete(true)}
        className={`${ICON_BUTTON} hover:text-danger`}
      >
        <Trash2 className="h-3 w-3" />
      </button>
    </>
  );
}

function SavedRegionRow({ region, mode, disabled }: SavedRegionProps) {
  const units = useUnitSystem();
  const [editing, setEditing] = useState(false);
  const opening = mode.opening === region.id;
  if (mode.updating?.id === region.id) {
    return (
      <div
        data-testid="region-row"
        data-region-id={region.id}
        className="rounded-sm border border-line-strong bg-sunken px-2 py-2"
      >
        <BuildProgress
          fraction={mode.updating.fraction}
          label={`Updating ${region.name}`}
          onCancel={mode.cancelBuild}
        />
      </div>
    );
  }
  return (
    <div
      data-testid="region-row"
      data-region-id={region.id}
      className="flex flex-col gap-1 rounded-sm border border-line bg-sunken/70 px-2 py-1.5"
    >
      <div className="flex items-center gap-1.5">
        {editing ? (
          <RenameField region={region} mode={mode} onDone={() => setEditing(false)} />
        ) : (
          <button
            type="button"
            data-testid="region-open"
            disabled={disabled}
            onClick={() => void mode.open(region.id)}
            className="flex min-w-0 flex-1 items-center gap-1.5 text-left hover:text-brass disabled:opacity-50"
          >
            <span className="truncate font-medium text-ink">{region.name}</span>
            {opening ? (
              <LoaderCircle aria-hidden="true" className="h-3 w-3 shrink-0 animate-spin text-brass" />
            ) : (
              <ArrowRight className="h-3 w-3 shrink-0 text-ink-subtle" />
            )}
          </button>
        )}
        {region.outdated && (
          <span
            data-testid="region-row-outdated"
            className="shrink-0 rounded-xs border border-brass-line bg-brass-soft px-1 py-0.5 text-[10px] font-medium text-brass"
          >
            Outdated
          </span>
        )}
      </div>
      <div className="flex items-center justify-between gap-1">
        {opening ? (
          <span role="status" data-testid="region-opening" className="text-[10px] text-ink-muted">
            Opening the map…
          </span>
        ) : (
          <span className="truncate font-mono text-[10px] text-ink-muted tabular-nums">
            {formatFrameSize(region.width_km, region.height_km, units)} · {formatCellSize(region.cell_m, units)}
          </span>
        )}
        <div className="flex shrink-0 items-center gap-0.5">
          <RegionActions
            region={region}
            mode={mode}
            disabled={disabled}
            onRename={() => setEditing(true)}
          />
        </div>
      </div>
    </div>
  );
}

interface RegionSetupPanelProps {
  mode: RegionMode;
  onShowFrame: (frame: RegionFrame) => void;
}

/** Guides the user from drawing a frame to the finished regional map, and lists saved ones. */
export function RegionSetupPanel({ mode, onShowFrame }: RegionSetupPanelProps) {
  const units = useUnitSystem();
  const { frame, cellM, savedRegions, build, busy: locked } = mode;
  return (
    <aside
      aria-label="New regional map"
      data-testid="region-setup-panel"
      style={{ width: REGION_PANEL_WIDTH_PX }}
      className="pointer-events-auto absolute top-3 right-3 z-20 flex max-h-[calc(100%-24px)] flex-col gap-3 overflow-y-auto rounded-md border border-line-strong/80 bg-panel/92 px-3 py-2.5 text-xs shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center justify-between">
        <h2 className="text-[13px] font-semibold text-ink">Regional maps</h2>
        <button
          type="button"
          title="Close (R)"
          disabled={locked}
          onClick={mode.leave}
          className="rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink disabled:opacity-40"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      {frame && cellM !== null ? (
        <>
          <FrameSettings mode={mode} frame={frame} cellM={cellM} onShowFrame={onShowFrame} />
          {build ? (
            <BuildProgress fraction={build.fraction} onCancel={mode.cancelBuild} />
          ) : (
            <CreateButton mode={mode} />
          )}
        </>
      ) : (
        <p className="leading-relaxed text-ink-muted">
          Drag a frame over the part of the world you want in detail, or click to place one of{" "}
          {formatFrameSize(DEFAULT_REGION.width_km, DEFAULT_REGION.height_km, units)}. Hold Space to move the map.
        </p>
      )}

      {savedRegions.length > 0 && (
        <div
          data-testid="region-list"
          className="flex flex-col gap-1.5 border-t border-line pt-2.5"
        >
          <h3 className="text-[11px] font-medium text-ink-muted">Saved regions</h3>
          {savedRegions.map((region) => (
            <SavedRegionRow key={region.id} region={region} mode={mode} disabled={locked} />
          ))}
        </div>
      )}
    </aside>
  );
}
