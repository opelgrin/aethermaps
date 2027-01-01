import type { ReactNode } from "react";
import { ArrowDown, ArrowLeft, ArrowUp, Globe2, Move, Trash2 } from "lucide-react";

import type { RegionalSettlementView, RegionRealmsView } from "../../bridge";
import type { RegionMap } from "../../hooks/useRegionMap";
import {
  cityRoleIn,
  type PoliticalGuide,
  type RealmsPick,
  type RegionalPick,
} from "../../lib/realmSelection";
import { regionalPlaceFacts, SETTLEMENT_NAMES, settlementRole } from "../../lib/regionalPolitical";
import { EditableName } from "../realms/EditableName";
import { LandRows, LocateButton, PickFacts, PlaceRows } from "../realms/PickFacts";
import { CityDot, Facts, RealmSwatch, SubHeading, Trail } from "../realms/PoliticalDetails";
import { SECONDARY_BUTTON } from "../ui/controlStyles";
import { RegionalRoutes } from "./RegionPoliticalInspector";

const EDIT_BUTTON =
  "inline-flex items-center gap-1 rounded-xs border px-2 py-1 text-[11px] font-medium transition disabled:opacity-40";
const PLAIN_EDIT = `${EDIT_BUTTON} border-line bg-panel-raised text-ink-muted hover:bg-hover hover:text-ink`;

interface RegionSelectionFactsProps {
  map: RegionMap;
  guide: PoliticalGuide;
  realms: RegionRealmsView;
  selection: RegionalPick;
  onLocate: (pick: RegionalPick) => void;
  onEditOnWorldMap: (pick: RealmsPick) => void;
}

/** The selection inside the Edit Settlements panel, like `SelectionFacts` on the world map. Only
 * settlements change here, and the names of cities. */
export function RegionSelectionFacts({
  map,
  guide,
  realms,
  selection,
  onLocate,
  onEditOnWorldMap,
}: RegionSelectionFactsProps) {
  const { select, realmsBusy: busy } = map;
  const routes = <RegionalRoutes realms={realms} guide={guide} pick={selection} onSelect={select} />;
  const place = regionalPlaceFacts(realms, selection);
  const locate =
    selection.kind === "city" && !place ? undefined : () => onLocate(selection);

  if (selection.kind === "settlement") {
    const settlement = realms.settlements.find(({ id }) => id === selection.id);
    if (!settlement || !place) return null;
    const role = settlementRole(settlement);
    return (
      <Card
        kind="settlement"
        leading={<CityDot role={role} isFlooded={false} />}
        name={settlement.name}
        busy={busy}
        onRename={(name) => map.editRealms({ kind: "rename", settlement: settlement.id, name })}
        onBack={() => select(null)}
        onLocate={locate}
        trail={
          <Trail
            label={SETTLEMENT_NAMES[role]}
            province={settlement.province}
            guide={guide}
            onSelect={select}
          />
        }
      >
        <Facts>
          <PlaceRows
            people={settlement.population}
            place={place}
            role={null}
            isPort={settlement.is_port}
          />
          <LandRows province={settlement.province} guide={guide} onSelect={select} />
        </Facts>
        <SettlementEdits map={map} settlement={settlement} />
        {routes}
      </Card>
    );
  }

  const { kind, id } = selection;
  const city = kind === "city" ? guide.cities.get(id) : undefined;
  const realm = kind === "realm" ? guide.realms.get(id) : undefined;
  const item = city ?? realm ?? guide.provinces.get(id);
  if (!item) return null;
  return (
    <Card
      kind={kind}
      leading={
        realm ? (
          <RealmSwatch realm={realm} />
        ) : (
          city && <CityDot role={cityRoleIn(guide, city)} isFlooded={city.is_flooded} />
        )
      }
      name={item.name}
      busy={busy}
      onRename={city && ((name) => map.renameWorldCity(id, name))}
      onBack={() => select(null)}
      onLocate={locate}
      trail={<SubHeading selection={selection} guide={guide} onSelect={select} />}
    >
      <PickFacts
        guide={guide}
        pick={selection}
        onSelect={select}
        place={place ?? undefined}
        routes={routes}
      >
        <button
          type="button"
          data-testid="region-edit-on-world"
          title={`Opens Edit Realms on the world map with ${item.name} selected`}
          disabled={busy}
          onClick={() => onEditOnWorldMap(selection)}
          className={SECONDARY_BUTTON}
        >
          <Globe2 className="h-3.5 w-3.5 text-brass" />
          Edit on the world map
        </button>
      </PickFacts>
    </Card>
  );
}

function Card({
  kind,
  leading,
  name,
  busy,
  onRename,
  onBack,
  onLocate,
  trail,
  children,
}: {
  kind: RegionalPick["kind"];
  leading: ReactNode;
  name: string;
  busy: boolean;
  /** Left out for names that belong to the world. */
  onRename?: (name: string) => void;
  onBack: () => void;
  onLocate?: () => void;
  trail: ReactNode;
  children: ReactNode;
}) {
  return (
    <div data-testid="realms-selection" data-kind={kind} className="flex flex-col gap-2.5">
      <div className="flex flex-col gap-0.5">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            data-testid="realms-back"
            title="Back to settlements overview (Esc)"
            aria-label="Back to settlements overview"
            onClick={onBack}
            className="shrink-0 rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
          </button>
          {leading}
          {onRename ? (
            <EditableName name={name} disabled={busy} onRename={onRename} />
          ) : (
            <h3
              data-testid="realms-selection-name"
              className="min-w-0 truncate text-sm font-semibold text-ink"
            >
              {name}
            </h3>
          )}
          {onLocate && (
            <span className="ml-auto flex">
              <LocateButton name={name} onLocate={onLocate} />
            </span>
          )}
        </div>
        <div className="pl-5">{trail}</div>
      </div>
      {children}
    </div>
  );
}

function SettlementEdits({
  map: { tool, setTool, editRealms, realmsBusy: busy },
  settlement: { id, tier },
}: {
  map: RegionMap;
  settlement: RegionalSettlementView;
}) {
  const isTown = tier === "town";
  const TierIcon = isTown ? ArrowDown : ArrowUp;
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <button
        type="button"
        data-testid="region-settlement-move"
        disabled={busy}
        aria-pressed={tool === "move"}
        onClick={() => setTool(tool === "move" ? "inspect" : "move")}
        className={
          tool === "move"
            ? `${EDIT_BUTTON} border-verdigris-line bg-verdigris-soft text-ink`
            : PLAIN_EDIT
        }
      >
        <Move className="h-3 w-3" />
        Move
      </button>
      <button
        type="button"
        data-testid="region-settlement-toggle-tier"
        disabled={busy}
        onClick={() =>
          editRealms({ kind: "set_tier", settlement: id, tier: isTown ? "village" : "town" })
        }
        className={PLAIN_EDIT}
      >
        <TierIcon className="h-3 w-3" />
        {isTown ? "Demote" : "Promote"}
      </button>
      <button
        type="button"
        data-testid="region-settlement-remove"
        disabled={busy}
        onClick={() => editRealms({ kind: "remove", settlement: id })}
        className={`${EDIT_BUTTON} ml-auto border-danger/40 bg-danger/10 text-danger hover:bg-danger/20`}
      >
        <Trash2 className="h-3 w-3" />
        Remove
      </button>
    </div>
  );
}
