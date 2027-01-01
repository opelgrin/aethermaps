import { useId, useState } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { Crown, Loader2, Pin, RefreshCw, SlidersHorizontal, X } from "lucide-react";

import { REALMS_BOUNDS } from "../../bridge";
import type { SimulationIssue } from "../../hooks/useRegionMode";
import type { RealmsMode } from "../../hooks/useRealmsMode";
import { MAX_REALMS } from "../../lib/engine.generated";
import type { PoliticalGuide, RealmsPick } from "../../lib/realmSelection";
import { keptText } from "../../lib/realmTools";
import { shortcutLabel } from "../../lib/shortcuts";
import { formatDays, formatPeople } from "../../lib/units";
import { BuildProgress } from "../ui/BuildProgress";
import { FIELD, PRIMARY_BUTTON, SECONDARY_BUTTON } from "../ui/controlStyles";
import { SeedField } from "../ui/SeedField";
import { StudioSlider } from "../ui/StudioSlider";
import { SelectionFacts } from "./SelectionFacts";

export const REALMS_PANEL_WIDTH_PX = 288;

const SIMULATION_NOTES: Record<NonNullable<SimulationIssue>, string> = {
  running: "Wait for the simulation to finish before making realms.",
  outdated: `The world has changed since its last simulation. Run Simulate (${shortcutLabel("world.simulate")}) in the top bar first.`,
  missing: `Realms grow from climate and rivers. Run Simulate (${shortcutLabel("world.simulate")}) in the top bar first.`,
};

const JOB_LABELS: Record<NonNullable<RealmsMode["job"]>["kind"], string> = {
  generate: "Making the realms",
  update: "Updating the realms",
  edit: "Working out the change",
};

const TAB_TRIGGER =
  "inline-flex flex-1 items-center justify-center gap-1 rounded-xs px-2 py-1 text-[11px] font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs";

/** Settings of the next political map. */
function Settings({ mode }: { mode: RealmsMode }) {
  const realmsId = useId();
  const { draft, changeDraft, busy: locked } = mode;
  return (
    <>
      <StudioSlider
        label="Population"
        value={draft.population}
        {...REALMS_BOUNDS.population}
        unit="×"
        disabled={locked}
        onChange={(population) => changeDraft({ population })}
      />
      <StudioSlider
        label="Travel between cities"
        value={draft.city_spacing_days}
        {...REALMS_BOUNDS.city_spacing_days}
        valueText={formatDays(draft.city_spacing_days)}
        disabled={locked}
        onChange={(city_spacing_days) => changeDraft({ city_spacing_days })}
      />
      <StudioSlider
        label="Wilderness"
        value={draft.wilderness}
        {...REALMS_BOUNDS.wilderness}
        valueText={`${Math.round(100 * draft.wilderness)}% of the land`}
        disabled={locked}
        onChange={(wilderness) => changeDraft({ wilderness })}
      />
      <div>
        <div className="mb-1 flex items-baseline justify-between gap-2">
          <label htmlFor={realmsId} className="text-[11px] text-ink-muted">
            Number of realms
          </label>
          <span className="text-[10px] text-ink-subtle">1–{MAX_REALMS}, blank = 1 per 8 prov.</span>
        </div>
        <input
          id={realmsId}
          type="text"
          inputMode="numeric"
          data-testid="realms-count"
          placeholder="Automatic"
          title={`1 to ${MAX_REALMS}, or empty for one per eight provinces`}
          value={draft.realms}
          disabled={locked}
          aria-invalid={!mode.hasValidCount}
          onChange={(e) => changeDraft({ realms: e.target.value })}
          className={`${FIELD} font-mono placeholder:font-sans`}
        />
        {!mode.hasValidCount && (
          <p className="mt-1 text-[10px] text-danger">
            Enter 1 to {MAX_REALMS}, or leave it empty.
          </p>
        )}
      </div>
      <SeedField
        id="realms-seed"
        text={draft.seed}
        disabled={locked}
        onChange={(seed) => changeDraft({ seed })}
      />
    </>
  );
}

/** Offers to bring the saved map up to date with the world. */
function OutdatedNotice({ mode }: { mode: RealmsMode }) {
  const { simulationIssue, canUpdate, update } = mode;
  return (
    <div
      data-testid="realms-panel-outdated"
      className="flex flex-col gap-1.5 rounded-sm border border-brass-line bg-brass-soft/65 px-2 py-1.5"
    >
      <p className="leading-relaxed text-ink">
        The world changed since these realms were made. An update keeps the same cities and realms.
      </p>
      {simulationIssue ? (
        <p data-testid="realms-needs-simulation" className="leading-relaxed text-ink-muted">
          {simulationIssue === "running"
            ? "Wait for the simulation to finish."
            : `Run Simulate (${shortcutLabel("world.simulate")}) in the top bar first.`}
        </p>
      ) : (
        <button
          type="button"
          data-testid="realms-update"
          disabled={!canUpdate}
          onClick={() => void update()}
          className={SECONDARY_BUTTON}
        >
          <RefreshCw className="h-3.5 w-3.5 text-brass" />
          Update realms
        </button>
      )}
    </div>
  );
}

/** Shows what the next generated map preserves. */
function KeptSummary({ saved }: { saved: NonNullable<RealmsMode["saved"]> }) {
  const kept = keptText(saved.fixed_city_count, saved.fixed_realm_count);
  if (!kept) return null;
  return (
    <p
      data-testid="realms-kept"
      title="What you named, moved, or changed, and everything in locked realms"
      className="flex items-center gap-1.5 text-ink-muted"
    >
      <Pin aria-hidden="true" className="h-3 w-3 shrink-0 text-brass" />
      {kept}
    </p>
  );
}

/** Starts a new map, or explains why it cannot. */
function GenerateButton({ mode }: { mode: RealmsMode }) {
  const { saved, simulationIssue, isOutdated, isSameMap } = mode;
  return (
    <div className="flex flex-col gap-2">
      {/* The notice about an outdated map says so already. */}
      {simulationIssue && !(saved && isOutdated) && (
        <p data-testid="realms-needs-simulation" className="leading-relaxed text-ink-muted">
          {SIMULATION_NOTES[simulationIssue]}
        </p>
      )}
      {isSameMap && (
        <p data-testid="realms-same-settings" className="leading-relaxed text-ink-muted">
          This world already has realms with these settings. Change one, or the seed, for others.
        </p>
      )}
      {saved && <KeptSummary saved={saved} />}
      <button
        type="button"
        data-testid="realms-generate"
        disabled={!mode.canGenerate}
        title={saved ? "Replaces all cities and realms that you did not change" : undefined}
        onClick={() => void mode.generate()}
        className={PRIMARY_BUTTON}
      >
        <Crown className="h-3.5 w-3.5 text-brass" />
        {saved ? "Generate again" : "Generate realms"}
      </button>
    </div>
  );
}

/** What the saved map holds. */
function Overview({
  saved,
  guide,
  showsHint,
}: {
  saved: NonNullable<RealmsMode["saved"]>;
  guide: PoliticalGuide | null;
  /** Whether to tell how to select something. */
  showsHint: boolean;
}) {
  const counts = [
    ["Realms", saved.realm_count],
    ["Provinces", saved.province_count],
    ["Cities", saved.city_count],
  ] as const;
  const totalPeople = guide
    ? guide.map.provinces.reduce((sum, province) => sum + province.population, 0)
    : null;
  const unclaimedCount = guide
    ? guide.map.provinces.filter((province) => province.realm === null).length
    : 0;
  return (
    <div data-testid="realms-overview" className="flex flex-col gap-2">
      <div className="rounded-sm border border-line bg-sunken/75 px-2 py-1.5">
        <dl className="grid grid-cols-3 gap-2">
          {counts.map(([label, count]) => (
            <div key={label}>
              <dt className="text-[10px] text-ink-subtle">{label}</dt>
              <dd className="font-mono text-ink tabular-nums">{count.toLocaleString()}</dd>
            </div>
          ))}
        </dl>
        {totalPeople !== null && (
          <p className="mt-1 border-t border-line/70 pt-1 text-[10px] text-ink-muted tabular-nums">
            {formatPeople(totalPeople)} people
            {unclaimedCount > 0 && ` · ${unclaimedCount.toLocaleString()} unclaimed provinces`}
          </p>
        )}
      </div>
      <KeptSummary saved={saved} />
      {saved.flooded_city_count > 0 && (
        <p className="leading-relaxed text-danger">
          {saved.flooded_city_count === 1
            ? "Water covers 1 city now."
            : `Water covers ${saved.flooded_city_count.toLocaleString()} cities now.`}
        </p>
      )}
      {showsHint && (
        <p className="leading-relaxed text-ink-muted">
          Click a realm, province, or city to edit it, or pick a tool on the left.
        </p>
      )}
    </div>
  );
}

/** Busy status line shown even before an edit emits a progress fraction. */
function JobStatus({ mode }: { mode: RealmsMode }) {
  const { job } = mode;
  if (!job) return null;
  if (job.fraction != null) {
    return (
      <BuildProgress
        testId="realms"
        fraction={job.fraction}
        label={JOB_LABELS[job.kind]}
        onCancel={mode.cancel}
      />
    );
  }
  return (
    <div
      role="status"
      data-testid="realms-progress"
      className="flex items-center gap-2 rounded-sm border border-line bg-sunken/80 px-2.5 py-1.5 text-[11px] text-ink-muted"
    >
      <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-brass" />
      <span>{JOB_LABELS[job.kind]}…</span>
    </div>
  );
}

interface RealmsPanelProps {
  mode: RealmsMode;
  onLocate?: (pick: RealmsPick) => void;
}

/** Edit Realms task panel (same workflow as Edit Plates). */
export function RealmsPanel({ mode, onLocate }: RealmsPanelProps) {
  const { guide, selection, saved, job } = mode;
  const [overviewTab, setOverviewTab] = useState<"overview" | "generate">("overview");
  const progress = <JobStatus mode={mode} />;
  return (
    <aside
      aria-label="Edit realms"
      data-testid="realms-panel"
      style={{ width: REALMS_PANEL_WIDTH_PX }}
      className="pointer-events-auto absolute top-3 right-3 z-20 flex max-h-[calc(100%-24px)] flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 text-xs shadow-atlas backdrop-blur-md"
    >
      <div className="flex shrink-0 items-center gap-1.5 border-b border-line px-3 py-1.5">
        <h2 className="text-[13px] font-semibold text-ink">
          {saved ? "Edit Realms" : "Generate Realms"}
        </h2>
        <button
          type="button"
          title="Done (K / Esc)"
          aria-label="Close realms"
          disabled={mode.busy}
          onClick={mode.leave}
          className="ml-auto rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink disabled:opacity-40"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto px-3 py-2">
        {guide && selection ? (
          <>
            {progress}
            <SelectionFacts
              guide={guide}
              selection={selection}
              onSelect={mode.select}
              onLocate={onLocate}
              editor={mode.editor}
              busy={mode.busy}
            />
          </>
        ) : saved ? (
          <Tabs.Root
            value={overviewTab}
            onValueChange={(value) =>
              setOverviewTab(value === "generate" ? "generate" : "overview")
            }
            className="flex flex-col gap-2.5"
          >
            <Tabs.List className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5">
              <Tabs.Trigger
                value="overview"
                data-testid="realms-tab-overview"
                className={TAB_TRIGGER}
              >
                <Crown className="h-3 w-3" />
                Overview
              </Tabs.Trigger>
              <Tabs.Trigger
                value="generate"
                data-testid="realms-tab-generate"
                className={TAB_TRIGGER}
              >
                <SlidersHorizontal className="h-3 w-3" />
                Generate
              </Tabs.Trigger>
            </Tabs.List>
            <Tabs.Content value="overview" className="flex flex-col gap-2.5 focus:outline-none">
              <Overview saved={saved} guide={guide} showsHint={!mode.isOutdated} />
              {mode.isOutdated && !job && <OutdatedNotice mode={mode} />}
              {progress}
            </Tabs.Content>
            <Tabs.Content value="generate" className="flex flex-col gap-2 focus:outline-none">
              <Settings mode={mode} />
              {job ? progress : <GenerateButton mode={mode} />}
            </Tabs.Content>
          </Tabs.Root>
        ) : (
          <div className="flex flex-col gap-2">
            <Settings mode={mode} />
            {job ? progress : <GenerateButton mode={mode} />}
          </div>
        )}
      </div>
    </aside>
  );
}
