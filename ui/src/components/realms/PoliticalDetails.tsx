import { useState, type ReactNode } from "react";
import { ChevronRight, Lock, Pin } from "lucide-react";

import type { City, Province, Realm } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { cssRgb } from "../../lib/colorscales";
import {
  CAPITAL_RGB,
  CITY_OUTLINE_RGB,
  CITY_RGB,
  RIVER_ROUTE_RGB,
  SEAT_RGB,
  type Rgb,
} from "../../lib/palette.generated";
import { realmRgb } from "../../lib/politicalMap";
import {
  CITY_ROLE_NAMES,
  cityRoleIn,
  type PoliticalGuide,
  type RealmsPick,
  type RegionalPick,
} from "../../lib/realmSelection";
import { formatArea, formatDensity, formatPeople } from "../../lib/units";
import type { CityRole } from "../../webgl/mapLabels";

/** Entries of a list that show before the user asks for all of them. */
const SHORT_LIST = 4;
/** Symbols as on the map: those of villages are dark with a light edge. */
const SYMBOLS: Record<CityRole, { rgb: Rgb; edge: Rgb; size: string }> = {
  capital: { rgb: CAPITAL_RGB, edge: CITY_OUTLINE_RGB, size: "h-2 w-2" },
  seat: { rgb: SEAT_RGB, edge: CITY_OUTLINE_RGB, size: "h-1.5 w-1.5" },
  city: { rgb: CITY_RGB, edge: CITY_OUTLINE_RGB, size: "h-1.5 w-1.5" },
  town: { rgb: CITY_RGB, edge: CITY_OUTLINE_RGB, size: "h-[5px] w-[5px]" },
  village: { rgb: CITY_OUTLINE_RGB, edge: CITY_RGB, size: "h-[5px] w-[5px]" },
  hamlet: { rgb: CITY_OUTLINE_RGB, edge: CITY_RGB, size: "h-1 w-1" },
};

export type SelectPick = (pick: RealmsPick | null) => void;

export function CityDot({ role, isFlooded }: { role: CityRole; isFlooded: boolean }) {
  if (isFlooded) {
    return (
      <span
        aria-hidden="true"
        className="inline-block h-2 w-2 shrink-0 rounded-full border-[1.5px]"
        style={{ borderColor: cssRgb(RIVER_ROUTE_RGB) }}
      />
    );
  }
  const { rgb, edge, size } = SYMBOLS[role];
  return (
    <span
      aria-hidden="true"
      className={`inline-block ${size} shrink-0 rounded-full`}
      style={{
        backgroundColor: cssRgb(rgb),
        boxShadow: `0 0 0 1px ${cssRgb(edge)}`,
      }}
    />
  );
}

export function PickLink<P extends RegionalPick>({
  pick,
  name,
  leading,
  onSelect,
}: {
  pick: P;
  name: string;
  leading?: ReactNode;
  onSelect: (pick: P) => void;
}) {
  return (
    <button
      type="button"
      data-testid={`realms-link-${pick.kind}`}
      onClick={() => onSelect(pick)}
      className="inline-flex min-w-0 items-center gap-1.5 text-left font-medium text-brass hover:underline"
    >
      {leading}
      <span className="truncate">{name}</span>
    </button>
  );
}

export function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-[11px] text-ink-subtle">{label}</dt>
      <dd className="flex min-w-0 flex-wrap items-baseline gap-x-1.5 text-ink">{children}</dd>
    </>
  );
}

export function Facts({ children }: { children: ReactNode }) {
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 rounded-sm border border-line bg-sunken/75 px-2.5 py-2">
      {children}
    </dl>
  );
}

export interface LinkRow<P extends RegionalPick = RealmsPick> {
  pick: P;
  name: string;
  detail: string;
  leading?: ReactNode;
}

/** Links to parts of the map; avoids hiding a single extra row behind a toggle. */
export function LinkList<P extends RegionalPick = RealmsPick>({
  title,
  rows,
  onSelect,
}: {
  title?: string;
  rows: readonly LinkRow<P>[];
  onSelect: (pick: P) => void;
}) {
  const [showsAll, setShowsAll] = useState(false);
  if (rows.length === 0) return null;
  const collapse = rows.length > SHORT_LIST + 1;
  const shown = !collapse || showsAll ? rows : rows.slice(0, SHORT_LIST);
  return (
    <section>
      {title && <h3 className="mb-1 text-[11px] font-medium text-ink-muted">{title}</h3>}
      <ul className="flex flex-col gap-0.5">
        {shown.map(({ pick, name, detail, leading }, i) => (
          <li key={`${pick.id}/${i}`} className="flex items-center justify-between gap-2">
            <PickLink pick={pick} name={name} leading={leading} onSelect={onSelect} />
            <span className="shrink-0 text-[11px] text-ink-muted tabular-nums">{detail}</span>
          </li>
        ))}
      </ul>
      {collapse && !showsAll && (
        <button
          type="button"
          onClick={() => setShowsAll(true)}
          className="mt-1 text-[11px] text-ink-muted hover:text-ink hover:underline"
        >
          Show all {rows.length}
        </button>
      )}
    </section>
  );
}

function cityRow(guide: PoliticalGuide, city: City): LinkRow {
  return {
    pick: { kind: "city", id: city.id },
    name: city.name,
    detail: formatPeople(city.population),
    leading: <CityDot role={cityRoleIn(guide, city)} isFlooded={city.is_flooded} />,
  };
}

export function CityList({
  title,
  cities,
  guide,
  onSelect,
}: {
  title: string;
  cities: readonly City[];
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  return (
    <LinkList
      title={title}
      rows={cities.map((c) => cityRow(guide, c))}
      onSelect={onSelect}
    />
  );
}

export function RealmSwatch({ realm }: { realm: Realm }) {
  return (
    <span
      aria-hidden="true"
      style={{ backgroundColor: cssRgb(realmRgb(realm)) }}
      className="inline-block h-2.5 w-2.5 shrink-0 rounded-[2px] border border-line-strong"
    />
  );
}

export function RealmLink({
  id,
  guide,
  onSelect,
}: {
  id: number | null;
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  const realm = id === null ? undefined : guide.realms.get(id);
  return realm ? (
    <PickLink
      pick={{ kind: "realm", id: realm.id }}
      name={realm.name}
      leading={<RealmSwatch realm={realm} />}
      onSelect={onSelect}
    />
  ) : (
    <span className="text-ink-muted">Unclaimed</span>
  );
}

export function CityLink({
  id,
  guide,
  onSelect,
}: {
  id: number;
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  const city = guide.cities.get(id);
  return city ? (
    <PickLink
      pick={{ kind: "city", id }}
      name={city.name}
      leading={<CityDot role={cityRoleIn(guide, city)} isFlooded={city.is_flooded} />}
      onSelect={onSelect}
    />
  ) : (
    "—"
  );
}

export function FloodedWarning({ count }: { count: number }) {
  if (count === 0) return null;
  return (
    <p className="text-[11px] text-danger">
      {count === 1 ? "Water covers 1 city here now." : `Water covers ${count} cities here now.`}
    </p>
  );
}

export function LandFacts({
  people,
  km2,
  vassalPeople = 0,
  vassalKm2 = 0,
}: {
  people: number;
  km2: number;
  vassalPeople?: number;
  vassalKm2?: number;
}) {
  const units = useUnitSystem();
  return (
    <>
      <Fact label="People">
        <span>{formatPeople(people)}</span>
        {vassalPeople > 0 && (
          <span className="text-[10px] text-ink-muted">
            (+{formatPeople(vassalPeople)} vassals)
          </span>
        )}
      </Fact>
      <Fact label="Area">
        <span>{formatArea(km2, units)}</span>
        {vassalKm2 > 0 && (
          <span className="text-[10px] text-ink-muted">
            (+{formatArea(vassalKm2, units)})
          </span>
        )}
      </Fact>
      <Fact label="Density">{formatDensity(people, km2, units)}</Fact>
    </>
  );
}

export function RealmMembers({
  provinces,
  cities,
  guide,
  onSelect,
}: {
  provinces: readonly Province[];
  cities: readonly City[];
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  const [group, setGroup] = useState<"provinces" | "cities">("provinces");
  const provinceRows: LinkRow[] = provinces.map(({ id, name, population }) => ({
    pick: { kind: "province", id },
    name,
    detail: formatPeople(population),
  }));
  const cityRows: LinkRow[] = cities.map((c) => cityRow(guide, c));
  const toggleBtn = (value: "provinces" | "cities", label: string) => (
    <button
      type="button"
      data-testid={`realms-list-tab-${value}`}
      aria-pressed={group === value}
      onClick={() => setGroup(value)}
      className={`flex-1 rounded-xs px-2 py-0.5 text-[11px] font-medium transition ${
        group === value
          ? "bg-panel-raised text-ink shadow-xs"
          : "text-ink-muted hover:text-ink"
      }`}
    >
      {label}
    </button>
  );
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5">
        {toggleBtn("provinces", `Provinces (${provinces.length})`)}
        {toggleBtn("cities", `Cities (${cities.length})`)}
      </div>
      <LinkList
        key={group}
        rows={group === "provinces" ? provinceRows : cityRows}
        onSelect={onSelect}
      />
    </div>
  );
}

/** Kind label and ancestor trail beneath the selected heading. */
export function SubHeading({
  selection: { kind, id },
  guide,
  onSelect,
}: {
  selection: RealmsPick;
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  const shared = { guide, onSelect };
  if (kind === "city") {
    const city = guide.cities.get(id);
    const label = CITY_ROLE_NAMES[city ? cityRoleIn(guide, city) : "city"];
    return <Trail label={label} province={city?.province ?? null} {...shared} />;
  }
  return kind === "province" ? (
    <Trail label="Province" realm={guide.provinces.get(id)?.realm ?? null} {...shared} />
  ) : (
    <Trail label="Realm" {...shared} />
  );
}

/** What something is, and the realm and province that it belongs to. */
export function Trail({
  label,
  province = null,
  realm,
  guide,
  onSelect,
}: {
  label: string;
  province?: number | null;
  /** The realm, if it is not that of the province. */
  realm?: number | null;
  guide: PoliticalGuide;
  onSelect: SelectPick;
}) {
  const land = province === null ? undefined : guide.provinces.get(province);
  const ruler = guide.realms.get(realm ?? land?.realm ?? -1);
  const crumbs: { pick: RealmsPick; name: string }[] = [];
  if (ruler) crumbs.push({ pick: { kind: "realm", id: ruler.id }, name: ruler.name });
  if (land) crumbs.push({ pick: { kind: "province", id: land.id }, name: land.name });
  return (
    <nav
      aria-label="Hierarchy"
      className="flex flex-wrap items-center gap-0.5 text-[10px] text-ink-subtle"
    >
      <span data-testid="realms-selection-kind">{label}</span>
      {crumbs.map(({ pick, name }) => (
        <span key={`${pick.kind}/${pick.id}`} className="inline-flex min-w-0 items-center gap-0.5">
          <ChevronRight className="h-2.5 w-2.5 shrink-0" />
          <button
            type="button"
            onClick={() => onSelect(pick)}
            className="truncate hover:text-brass hover:underline"
          >
            {name}
          </button>
        </span>
      ))}
    </nav>
  );
}

/** Whether the next generated map keeps something, and why. */
export function KeptMark({
  guide,
  selection: { kind, id },
}: {
  guide: PoliticalGuide;
  selection: RealmsPick;
}) {
  const { kept } = guide.map;
  if (kind === "realm" && kept.locked.includes(id)) {
    return (
      <span data-testid="realms-locked-mark" title="Locked: new maps keep all of it">
        <Lock aria-hidden="true" className="h-3 w-3 text-brass" />
      </span>
    );
  }
  const isKept =
    kind === "city"
      ? guide.cities.get(id)?.is_fixed
      : (kind === "province" ? kept.provinces : kept.realms).includes(id);
  return isKept ? (
    <span data-testid="realms-kept-mark" title="Generate again keeps this">
      <Pin aria-hidden="true" className="h-3 w-3 text-brass" />
    </span>
  ) : null;
}
