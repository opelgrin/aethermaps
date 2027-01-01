import { useState } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { Crown, Loader2, RefreshCw, SlidersHorizontal, X } from "lucide-react";

import type { RegionRealmsView } from "../../bridge";
import type { RegionMap } from "../../hooks/useRegionMap";
import type { RealmsPick, RegionalPick } from "../../lib/realmSelection";
import { REALMS_PANEL_WIDTH_PX } from "../realms/RealmsPanel";
import { PRIMARY_BUTTON, SECONDARY_BUTTON } from "../ui/controlStyles";
import { SeedField } from "../ui/SeedField";
import { StudioSlider } from "../ui/StudioSlider";
import { RegionSelectionFacts } from "./RegionSelectionFacts";

const TAB_TRIGGER =
  "inline-flex flex-1 items-center justify-center gap-1 rounded-xs px-2 py-1 text-[11px] font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs";

interface RegionRealmsPanelProps {
  map: RegionMap;
  onLocate: (pick: RegionalPick) => void;
  onEditOnWorldMap: (pick: RealmsPick) => void;
}

/** Edit Settlements task panel, with the workflow of Edit Realms on the world map. */
export function RegionRealmsPanel({ map, onLocate, onEditOnWorldMap }: RegionRealmsPanelProps) {
  const { regionRealms: realms, guide, selection, realmsBusy: busy } = map;
  const hasGenerated = realms?.has_generated ?? false;
  const [tab, setTab] = useState<"overview" | "generate">("overview");
  const notices = (
    <>
      {busy && (
        <div
          role="status"
          data-testid="region-realms-busy"
          className="flex items-center gap-2 rounded-sm border border-line bg-sunken/80 px-2.5 py-1.5 text-[11px] text-ink-muted"
        >
          <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-brass" />
          Updating settlements…
        </div>
      )}
      {realms?.outdated && <OutdatedNotice busy={busy} onUpdate={map.updateRealms} />}
    </>
  );
  const settings = <GenerateSettings map={map} onDone={() => setTab("overview")} />;
  return (
    <aside
      aria-label="Regional settlements editor"
      data-testid="region-realms-panel"
      style={{ width: REALMS_PANEL_WIDTH_PX }}
      className="pointer-events-auto absolute top-3 right-3 z-20 flex max-h-[calc(100%-24px)] flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 text-xs shadow-atlas backdrop-blur-md"
    >
      <div className="flex shrink-0 items-center gap-1.5 border-b border-line px-3 py-1.5">
        <h2 className="text-[13px] font-semibold text-ink">
          {hasGenerated ? "Edit Settlements" : "Generate Settlements"}
        </h2>
        <button
          type="button"
          title="Done (K / Esc)"
          aria-label="Close settlements"
          disabled={busy}
          onClick={map.leaveEditRealms}
          className="ml-auto rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink disabled:opacity-40"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto px-3 py-2">
        {guide && realms && selection ? (
          <>
            {notices}
            <RegionSelectionFacts
              key={`${selection.kind}/${selection.id}`}
              map={map}
              guide={guide}
              realms={realms}
              selection={selection}
              onLocate={onLocate}
              onEditOnWorldMap={onEditOnWorldMap}
            />
          </>
        ) : realms && hasGenerated ? (
          <Tabs.Root
            value={tab}
            onValueChange={(value) => setTab(value === "generate" ? "generate" : "overview")}
            className="flex flex-col gap-2.5"
          >
            <Tabs.List className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5">
              <Tabs.Trigger value="overview" className={TAB_TRIGGER}>
                <Crown className="h-3 w-3" />
                Overview
              </Tabs.Trigger>
              <Tabs.Trigger
                value="generate"
                data-testid="region-realms-tab-generate"
                className={TAB_TRIGGER}
              >
                <SlidersHorizontal className="h-3 w-3" />
                Generate
              </Tabs.Trigger>
            </Tabs.List>
            {notices}
            <Tabs.Content value="overview" className="flex flex-col gap-2.5 focus:outline-none">
              <Overview realms={realms} />
            </Tabs.Content>
            <Tabs.Content value="generate" className="flex flex-col gap-3 focus:outline-none">
              {settings}
            </Tabs.Content>
          </Tabs.Root>
        ) : (
          <>
            {notices}
            <p className="leading-relaxed text-ink-muted">
              Cities, borders, and main roads come from the world. Generate the towns, villages,
              and roads between them from the people of each province.
            </p>
            {settings}
          </>
        )}
      </div>
    </aside>
  );
}

function OutdatedNotice({ busy, onUpdate }: { busy: boolean; onUpdate: () => void }) {
  return (
    <div
      data-testid="region-realms-outdated"
      className="flex flex-col gap-1.5 rounded-sm border border-brass-line bg-brass-soft/65 px-2 py-1.5"
    >
      <p className="leading-relaxed text-ink">
        The realms of the world changed since these settlements were made. An update keeps the
        same towns and villages.
      </p>
      <button
        type="button"
        data-testid="region-realms-update"
        disabled={busy}
        onClick={onUpdate}
        className={SECONDARY_BUTTON}
      >
        <RefreshCw className="h-3.5 w-3.5 text-brass" />
        Update settlements
      </button>
    </div>
  );
}

function Overview({ realms: { projected, settlements } }: { realms: RegionRealmsView }) {
  const towns = settlements.filter(({ tier }) => tier === "town").length;
  const counts = [
    ["Cities", projected.cities.length],
    ["Towns", towns],
    ["Villages", settlements.length - towns],
  ] as const;
  return (
    <div data-testid="region-realms-overview" className="flex flex-col gap-2">
      <dl className="grid grid-cols-3 gap-2 rounded-sm border border-line bg-sunken/75 px-2 py-1.5">
        {counts.map(([label, count]) => (
          <div key={label}>
            <dt className="text-[10px] text-ink-subtle">{label}</dt>
            <dd className="font-mono text-ink tabular-nums">{count.toLocaleString()}</dd>
          </div>
        ))}
      </dl>
      <p className="leading-relaxed text-ink-muted">
        Click a city, town, or village to edit it, or pick a tool on the left.
      </p>
    </div>
  );
}

function GenerateSettings({ map, onDone }: { map: RegionMap; onDone: () => void }) {
  const { regionRealms, realmsBusy: busy } = map;
  const saved = regionRealms?.settings;
  const hasGenerated = regionRealms?.has_generated ?? false;
  const [townDensity, setTownDensity] = useState(saved?.town_density ?? 1);
  const [villageDensity, setVillageDensity] = useState(saved?.village_density ?? 1);
  const [seed, setSeed] = useState(String(saved?.seed ?? 1));
  const handleGenerate = () => {
    const parsedSeed = Number.parseInt(seed, 10);
    map.generateRealms({
      town_density: townDensity,
      village_density: villageDensity,
      seed: Number.isFinite(parsedSeed) && parsedSeed >= 0 ? parsedSeed : 1,
    });
    onDone();
  };
  return (
    <>
      <StudioSlider
        label="Town density"
        value={townDensity}
        min={0.5}
        max={2.0}
        step={0.1}
        unit="×"
        disabled={busy}
        onChange={setTownDensity}
      />
      <StudioSlider
        label="Village density"
        value={villageDensity}
        min={0.5}
        max={2.0}
        step={0.1}
        unit="×"
        disabled={busy}
        onChange={setVillageDensity}
      />
      <SeedField id="region-realms-seed" text={seed} disabled={busy} onChange={setSeed} />
      <button
        type="button"
        data-testid={hasGenerated ? "region-realms-regenerate" : "region-realms-generate"}
        disabled={busy}
        onClick={handleGenerate}
        className={PRIMARY_BUTTON}
      >
        <Crown className="h-3.5 w-3.5 text-brass" />
        {hasGenerated ? "Generate again" : "Generate settlements"}
      </button>
    </>
  );
}
