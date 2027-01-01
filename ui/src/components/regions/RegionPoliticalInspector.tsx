import type { CellClimateReport, RegionalSettlementView, RegionRealmsView } from "../../bridge";
import { SITE_NAMES, type PoliticalGuide, type RealmsPick, type RegionalPick } from "../../lib/realmSelection";
import {
  regionalNeighboursOf,
  regionalPlaceFacts,
  SETTLEMENT_NAMES,
  settlementRole,
} from "../../lib/regionalPolitical";
import { formatDays } from "../../lib/units";
import { InspectorHeading, LandRows, PlaceReason, PlaceRows } from "../realms/PickFacts";
import { PlaceClimate } from "../realms/PlaceClimate";
import { CityDot, Facts, LinkList, Trail } from "../realms/PoliticalDetails";
import { PoliticalInspector } from "../realms/PoliticalInspector";

type SelectRegional = (pick: RegionalPick | null) => void;

/** Links along the routes of a city or settlement, those of the region included. */
export function RegionalRoutes({
  realms,
  guide,
  pick,
  onSelect,
}: {
  realms: RegionRealmsView;
  guide: PoliticalGuide;
  pick: RegionalPick;
  onSelect: SelectRegional;
}) {
  return (
    <LinkList
      title="Routes"
      rows={regionalNeighboursOf(realms, guide, pick).map(
        ({ pick: to, name, role, isFlooded, routeName, days }) => ({
          pick: to,
          name,
          leading: <CityDot role={role} isFlooded={isFlooded} />,
          detail: `${formatDays(days)} · ${routeName}`,
        }),
      )}
      onSelect={onSelect}
    />
  );
}

interface RegionPoliticalInspectorProps {
  guide: PoliticalGuide;
  realms: RegionRealmsView;
  selection: RegionalPick;
  climate: CellClimateReport | null;
  selectedMonth: number | null;
  onSelectMonth: (month: number | null) => void;
  onSelect: SelectRegional;
  onLocate: (pick: RegionalPick) => void;
  onEditSettlements: () => void;
  /** Goes to the world map, where land and its borders are edited. */
  onEditOnWorldMap: (pick: RealmsPick) => void;
}

/** The inspector of the world map, with what the regional map adds to it. */
export function RegionPoliticalInspector({
  guide,
  realms,
  selection,
  onEditSettlements,
  onEditOnWorldMap,
  ...shared
}: RegionPoliticalInspectorProps) {
  if (selection.kind === "settlement") {
    const settlement = realms.settlements.find(({ id }) => id === selection.id);
    return (
      settlement && (
        <SettlementInspector
          guide={guide}
          realms={realms}
          settlement={settlement}
          onEdit={onEditSettlements}
          {...shared}
        />
      )
    );
  }
  const place = regionalPlaceFacts(realms, selection);
  return (
    <PoliticalInspector
      guide={guide}
      selection={selection}
      editTitle={place ? "Edit settlements (K)" : "Edit on the world map"}
      onEditRealms={place ? onEditSettlements : () => onEditOnWorldMap(selection)}
      regional={{
        place,
        routes: (
          <RegionalRoutes
            realms={realms}
            guide={guide}
            pick={selection}
            onSelect={shared.onSelect}
          />
        ),
      }}
      {...shared}
    />
  );
}

function SettlementInspector({
  guide,
  realms,
  settlement,
  climate,
  selectedMonth,
  onSelectMonth,
  onSelect,
  onLocate,
  onEdit,
}: Omit<
  RegionPoliticalInspectorProps,
  "selection" | "onEditSettlements" | "onEditOnWorldMap"
> & { settlement: RegionalSettlementView; onEdit: () => void }) {
  const pick = { kind: "settlement", id: settlement.id } as const;
  const role = settlementRole(settlement);
  const place = regionalPlaceFacts(realms, pick);
  return (
    <div
      key={`settlement/${settlement.id}`}
      data-testid="realms-selection"
      data-kind="settlement"
      className="flex flex-col gap-2.5 text-xs"
    >
      <InspectorHeading
        leading={<CityDot role={role} isFlooded={false} />}
        name={settlement.name}
        onLocate={() => onLocate(pick)}
        editTitle="Edit settlements (K)"
        onEdit={onEdit}
      >
        <Trail
          label={SETTLEMENT_NAMES[role]}
          province={settlement.province}
          guide={guide}
          onSelect={onSelect}
        />
      </InspectorHeading>
      <Facts>
        {place && (
          <PlaceRows
            people={settlement.population}
            place={{ ...place, elevationM: climate?.elevation_m ?? null }}
            role={null}
            isPort={settlement.is_port}
          />
        )}
        <LandRows province={settlement.province} guide={guide} onSelect={onSelect} />
      </Facts>
      <PlaceReason
        site={SITE_NAMES[settlement.site]}
        people={settlement.population}
        tradePopulation={settlement.trade_population}
        peopleNearby={settlement.people_nearby}
        partnerName={regionalNeighboursOf(realms, guide, pick)[0]?.name}
      />
      <RegionalRoutes realms={realms} guide={guide} pick={pick} onSelect={onSelect} />
      <div className="border-t border-line pt-2">
        <PlaceClimate
          climate={climate}
          selectedMonth={selectedMonth}
          onSelectMonth={onSelectMonth}
        />
      </div>
    </div>
  );
}
