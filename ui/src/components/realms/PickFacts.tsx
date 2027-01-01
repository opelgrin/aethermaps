import type { ReactNode } from "react";
import { Crosshair, Pencil } from "lucide-react";

import type { City, Province, Realm } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import {
  cityRoleIn,
  routeLabel,
  type PlaceFacts,
  type PoliticalGuide,
  type RealmsPick,
} from "../../lib/realmSelection";
import { realmStats } from "../../lib/realmTools";
import { formatArea, formatDays, formatElevation, formatLatLon, formatPeople } from "../../lib/units";
import {
  CityDot,
  CityLink,
  CityList,
  Fact,
  Facts,
  FloodedWarning,
  LandFacts,
  LinkList,
  PickLink,
  RealmLink,
  RealmMembers,
  type SelectPick,
} from "./PoliticalDetails";

/** Facts that every city and settlement has, whatever the map. */
export function PlaceRows({
  people,
  place,
  role,
  isPort,
}: {
  people: number;
  place: PlaceFacts;
  role: string | null;
  isPort: boolean;
}) {
  const units = useUnitSystem();
  const { at, isPrecise, elevationM, areaKm2 } = place;
  return (
    <>
      <Fact label="People">{formatPeople(people)}</Fact>
      <Fact label="Coordinates">
        <span data-testid="realms-city-coords" className="font-mono text-[11px] tabular-nums">
          {formatLatLon(at.lat, at.lon, isPrecise)}
        </span>
      </Fact>
      {elevationM !== undefined && (
        <Fact label="Elevation">
          <span data-testid="realms-city-elevation" className="tabular-nums">
            {elevationM === null ? "—" : formatElevation(elevationM, units)}
          </span>
        </Fact>
      )}
      {areaKm2 != null && (
        <Fact label="Built-up area">
          <span className="tabular-nums">{formatArea(areaKm2, units)}</span>
        </Fact>
      )}
      {(role || isPort) && (
        <Fact label="Role">
          {role && <span>{role}</span>}
          {isPort && (
            <span className="rounded-xs border border-line-strong bg-panel-raised px-1.5 py-px text-[10px] font-medium text-ink">
              Port
            </span>
          )}
        </Fact>
      )}
    </>
  );
}

/** Links to the province and realm of a place. */
export function LandRows({
  province,
  guide,
  onSelect,
}: {
  province: number | null;
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  const land = province === null ? undefined : guide.provinces.get(province);
  return (
    <>
      <Fact label="Province">
        {land ? (
          <PickLink
            pick={{ kind: "province", id: land.id }}
            name={land.name}
            onSelect={onSelect}
          />
        ) : (
          "—"
        )}
      </Fact>
      <Fact label="Realm">
        <RealmLink id={land?.realm ?? null} guide={guide} onSelect={onSelect} />
      </Fact>
    </>
  );
}

const ROLE_FACTS = {
  capital: "Capital of the realm",
  seat: "Seat of the province",
  city: null,
} as const;

interface PickFactsProps {
  guide: PoliticalGuide;
  pick: RealmsPick;
  onSelect: SelectPick;
  /** What the map knows about a picked city, if it is not the world map. */
  place?: PlaceFacts;
  /** Routes of a picked city, if the map has more of them than the world. */
  routes?: ReactNode;
  /** Goes below the facts and above the lists. */
  children?: ReactNode;
}

/** Facts about a city, province, or realm, and links to what belongs to it. */
export function PickFacts({ guide, pick, onSelect, place, routes, children }: PickFactsProps) {
  const city = pick.kind === "city" ? guide.cities.get(pick.id) : undefined;
  const province = pick.kind === "province" ? guide.provinces.get(pick.id) : undefined;
  const realm = pick.kind === "realm" ? guide.realms.get(pick.id) : undefined;
  const shared = { guide, onSelect };
  return (
    <>
      {city && (
        <CityFacts city={city} place={place} {...shared}>
          {children}
          {routes ?? <WorldRoutes city={city} {...shared} />}
        </CityFacts>
      )}
      {province && (
        <ProvinceFacts province={province} {...shared}>
          {children}
        </ProvinceFacts>
      )}
      {realm && (
        <RealmFacts realm={realm} {...shared}>
          {children}
        </RealmFacts>
      )}
    </>
  );
}

interface SharedProps {
  guide: PoliticalGuide;
  onSelect: SelectPick;
  children?: ReactNode;
}

function CityFacts({
  city,
  place,
  guide,
  onSelect,
  children,
}: SharedProps & { city: City; place: PlaceFacts | undefined }) {
  return (
    <>
      {city.is_flooded && <p className="text-[11px] text-danger">Water covers this city now.</p>}
      <Facts>
        <PlaceRows
          people={city.population}
          place={place ?? { at: { lat: city.lat_deg, lon: city.lon_deg }, isPrecise: false }}
          role={ROLE_FACTS[cityRoleIn(guide, city)]}
          isPort={city.is_port}
        />
        <LandRows province={city.province} guide={guide} onSelect={onSelect} />
      </Facts>
      {children}
    </>
  );
}

function WorldRoutes({ city, guide, onSelect }: SharedProps & { city: City }) {
  return (
    <LinkList
      title="Routes"
      rows={guide.neighboursOf(city.id).map(({ city: other, way, level, water_spans, days }) => ({
        pick: { kind: "city" as const, id: other.id },
        name: other.name,
        leading: <CityDot role={cityRoleIn(guide, other)} isFlooded={other.is_flooded} />,
        detail: `${formatDays(days)} · ${routeLabel({ way, level, water_spans })}`,
      }))}
      onSelect={onSelect}
    />
  );
}

function ProvinceFacts({
  province,
  guide,
  onSelect,
  children,
}: SharedProps & { province: Province }) {
  const cities = guide.citiesOf(province.id);
  return (
    <>
      <FloodedWarning count={cities.filter((c) => c.is_flooded).length} />
      <Facts>
        <Fact label="Realm">
          <RealmLink id={province.realm} guide={guide} onSelect={onSelect} />
        </Fact>
        <Fact label="Seat">
          <CityLink id={province.capital} guide={guide} onSelect={onSelect} />
        </Fact>
        <LandFacts people={province.population} km2={province.area_km2} />
      </Facts>
      {children}
      <CityList
        title={`Cities (${cities.length})`}
        cities={cities}
        guide={guide}
        onSelect={onSelect}
      />
    </>
  );
}

function RealmFacts({ realm, guide, onSelect, children }: SharedProps & { realm: Realm }) {
  const stats = realmStats(guide, realm);
  return (
    <>
      <FloodedWarning count={stats.flooded} />
      <Facts>
        <Fact label="Capital">
          <CityLink id={realm.capital} guide={guide} onSelect={onSelect} />
        </Fact>
        {realm.overlord !== null && (
          <Fact label="Vassal of">
            <RealmLink id={realm.overlord} guide={guide} onSelect={onSelect} />
          </Fact>
        )}
        {stats.vassals.length > 0 && (
          <Fact label="Vassals">
            {stats.vassals.map(({ id }) => (
              <RealmLink key={id} id={id} guide={guide} onSelect={onSelect} />
            ))}
          </Fact>
        )}
        <LandFacts
          people={stats.people}
          km2={stats.km2}
          vassalPeople={stats.vassalPeople}
          vassalKm2={stats.vassalKm2}
        />
      </Facts>
      {children}
      <RealmMembers
        provinces={stats.provinces}
        cities={stats.cities}
        guide={guide}
        onSelect={onSelect}
      />
    </>
  );
}

/** Brings the selection into view. */
export function LocateButton({ name, onLocate }: { name: string; onLocate: () => void }) {
  return (
    <button
      type="button"
      data-testid="realms-locate"
      title="Center on map"
      aria-label={`Center ${name} on map`}
      onClick={onLocate}
      className="shrink-0 rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
    >
      <Crosshair className="h-3.5 w-3.5" />
    </button>
  );
}

/** Name of the selection in the inspector, with what can be done about it. */
export function InspectorHeading({
  leading,
  name,
  mark,
  onLocate,
  editTitle,
  onEdit,
  children,
}: {
  leading: ReactNode;
  name: string;
  mark?: ReactNode;
  onLocate?: () => void;
  editTitle: string;
  onEdit: () => void;
  /** Its kind, and what it belongs to. */
  children: ReactNode;
}) {
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex items-center gap-1.5">
        {leading}
        <h3 className="min-w-0 truncate text-sm font-semibold text-ink">
          <span data-testid="realms-selection-name">{name}</span>
        </h3>
        {mark}
        <div className="ml-auto flex shrink-0 items-center gap-1">
          {onLocate && <LocateButton name={name} onLocate={onLocate} />}
          <button
            type="button"
            data-testid="inspector-edit-realms"
            title={editTitle}
            onClick={onEdit}
            className="inline-flex items-center gap-1 rounded-sm border border-line-strong bg-panel-raised px-1.5 py-0.5 text-[10px] font-medium text-ink transition hover:bg-hover"
          >
            <Pencil className="h-2.5 w-2.5 text-brass" />
            Edit
          </button>
        </div>
      </div>
      {children}
    </div>
  );
}

/** Why a city or settlement stands where it does, including local sustenance vs trade. */
export function PlaceReason({
  site,
  people,
  tradePopulation = 0,
  peopleNearby,
  partnerName,
}: {
  site: string;
  people?: number;
  tradePopulation?: number;
  peopleNearby: number;
  partnerName?: string;
}) {
  const total = people ?? 0;
  const local = Math.max(0, total - tradePopulation);
  const tradeShare = total > 0 ? tradePopulation / total : 0;
  const via = partnerName ? ` via ${partnerName}` : "";
  let sustenance: string;
  if (tradePopulation >= 1 && (tradeShare >= 0.65 || local < 1)) {
    sustenance = `mostly trade (~${formatPeople(tradePopulation)}${via})`;
  } else if (tradePopulation >= 1) {
    sustenance = `farmland (~${formatPeople(local)}) & trade (~${formatPeople(tradePopulation)}${via})`;
  } else if (peopleNearby > 0) {
    sustenance = `food from about ${formatPeople(peopleNearby)} people nearby`;
  } else {
    sustenance = "";
  }
  return (
    <section data-testid="realms-city-reason">
      <h3 className="mb-0.5 text-[11px] font-medium text-ink-muted">Why it is here</h3>
      <p
        title="Sustenance from local rural carrying capacity and trade passing through this place."
        className="text-xs leading-relaxed text-ink"
      >
        {site}
        {sustenance ? ` · ${sustenance}.` : "."}
      </p>
    </section>
  );
}
