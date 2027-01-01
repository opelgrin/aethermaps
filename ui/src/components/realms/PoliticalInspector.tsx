import type { ReactNode } from "react";
import { Map as MapIcon } from "lucide-react";

import type { CellClimateReport, RegionFocus } from "../../bridge";
import {
  cityRoleIn,
  SITE_NAMES,
  type PlaceFacts,
  type PoliticalGuide,
  type RealmsPick,
} from "../../lib/realmSelection";
import { InspectorHeading, PickFacts, PlaceReason } from "./PickFacts";
import { PlaceClimate } from "./PlaceClimate";
import { CityDot, KeptMark, RealmSwatch, SubHeading, type SelectPick } from "./PoliticalDetails";

interface PoliticalInspectorProps {
  guide: PoliticalGuide;
  selection: RealmsPick;
  climate: CellClimateReport | null;
  selectedMonth: number | null;
  onSelectMonth: (month: number | null) => void;
  onSelect: SelectPick;
  onLocate?: (pick: RealmsPick) => void;
  editTitle?: string;
  onEditRealms: () => void;
  onCreateRegion?: (focus: RegionFocus, label: string) => void;
  /** On a regional map: what it knows about a picked city, or `null` if that lies beyond it. */
  regional?: { place: PlaceFacts | null; routes: ReactNode };
}

/** Read-only city, province, or realm view inside the normal Inspector. Climate shows only for cities. */
export function PoliticalInspector({
  guide,
  selection,
  climate,
  selectedMonth,
  onSelectMonth,
  onSelect,
  onLocate,
  editTitle = "Edit realms (K)",
  onEditRealms,
  onCreateRegion,
  regional,
}: PoliticalInspectorProps) {
  const { kind, id } = selection;
  const city = kind === "city" ? guide.cities.get(id) : undefined;
  const realm = kind === "realm" ? guide.realms.get(id) : undefined;
  const item = city ?? realm ?? (kind === "province" ? guide.provinces.get(id) : undefined);
  if (!item) return null;
  const isBeyondMap = city !== undefined && regional?.place === null;
  const elevationM = climate?.elevation_m ?? null;
  const place: PlaceFacts | undefined = city && {
    ...(regional?.place ?? { at: { lat: city.lat_deg, lon: city.lon_deg }, isPrecise: false }),
    ...(isBeyondMap ? {} : { elevationM }),
  };
  return (
    <div
      key={`${kind}/${id}`}
      data-testid="realms-selection"
      data-kind={kind}
      className="flex flex-col gap-2.5 text-xs"
    >
      <InspectorHeading
        leading={
          realm ? (
            <RealmSwatch realm={realm} />
          ) : (
            city && <CityDot role={cityRoleIn(guide, city)} isFlooded={city.is_flooded} />
          )
        }
        name={item.name}
        mark={<KeptMark guide={guide} selection={selection} />}
        onLocate={onLocate && !isBeyondMap ? () => onLocate(selection) : undefined}
        editTitle={editTitle}
        onEdit={onEditRealms}
      >
        <SubHeading selection={selection} guide={guide} onSelect={onSelect} />
      </InspectorHeading>
      {isBeyondMap && <p className="text-[11px] text-ink-muted">Beyond the edges of this map.</p>}

      <PickFacts
        guide={guide}
        pick={selection}
        onSelect={onSelect}
        place={place}
        routes={regional?.routes}
      >
        {city && (
          <PlaceReason
            site={SITE_NAMES[city.site]}
            people={city.population}
            tradePopulation={city.trade_population}
            peopleNearby={city.people_nearby}
            partnerName={guide.neighboursOf(city.id)[0]?.city.name}
          />
        )}
        {!city && onCreateRegion && (
          <button
            type="button"
            data-testid={`inspector-create-region-${kind}`}
            onClick={() =>
              onCreateRegion({ kind: realm ? "realm" : "province", id }, item.name)
            }
            className="inline-flex items-center justify-center gap-1.5 rounded-sm border border-verdigris-line bg-verdigris-soft px-2 py-1 text-[11px] font-medium text-ink transition hover:brightness-105"
          >
            <MapIcon className="h-3.5 w-3.5 text-verdigris" />
            Create Regional Map
          </button>
        )}
      </PickFacts>

      {city && !isBeyondMap && (
        <div className="border-t border-line pt-2">
          <PlaceClimate
            climate={climate}
            selectedMonth={selectedMonth}
            onSelectMonth={onSelectMonth}
          />
        </div>
      )}
    </div>
  );
}
