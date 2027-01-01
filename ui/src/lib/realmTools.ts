import type { City, Province, Realm } from "../bridge";
import type { RealmTool } from "./hotkeys";
import type { PoliticalGuide, RealmsPick } from "./realmSelection";

/** Whether a tool moves land, which has to be worked out again from the simulation. */
export const MOVES_LAND: Record<RealmTool, boolean> = {
  select: false,
  add: true,
  move: true,
  hand_over: false,
  join: true,
};

/** Realm that a pick belongs to, or `null` where nobody rules. */
export function realmOf(guide: PoliticalGuide, { kind, id }: RealmsPick): number | null {
  if (kind === "realm") return id;
  const province = provinceOf(guide, { kind, id });
  return province === null ? null : (guide.provinces.get(province)?.realm ?? null);
}

/** Province that a pick belongs to; `null` for realms, which have many. */
export function provinceOf(guide: PoliticalGuide, { kind, id }: RealmsPick): number | null {
  if (kind === "realm") return null;
  return kind === "province" ? id : (guide.cities.get(id)?.province ?? null);
}

/** What stays selected when a tool is taken up: the part of the pick that the tool works on. */
export function pickForTool(
  guide: PoliticalGuide,
  tool: RealmTool,
  pick: RealmsPick | null,
): RealmsPick | null {
  if (!pick || tool === "select" || tool === "add") return pick;
  if (tool === "move") return pick.kind === "city" ? pick : null;
  const kind = tool === "join" ? "province" : "realm";
  const id = tool === "join" ? provinceOf(guide, pick) : realmOf(guide, pick);
  return id === null ? null : { kind, id };
}

/** What to do next with a tool in hand. */
export function toolHint(
  guide: PoliticalGuide | null,
  tool: Exclude<RealmTool, "select">,
  pick: RealmsPick | null,
): string {
  const city = pick?.kind === "city" ? guide?.cities.get(pick.id) : undefined;
  const province = pick?.kind === "province" ? guide?.provinces.get(pick.id) : undefined;
  const realm = pick?.kind === "realm" ? guide?.realms.get(pick.id) : undefined;
  switch (tool) {
    case "add":
      return "Click land to found a city";
    case "move":
      return city ? `Click where ${city.name} should be` : "Click the city to move";
    case "hand_over":
      return realm
        ? `Click provinces to assign to ${realm.name}, or its own to release`
        : "Click the realm that receives provinces";
    case "join":
      return province
        ? `Click a province to join it to ${province.name}`
        : "Click the province to keep";
  }
}

/** Concise footer status hint while editing realms. */
export function shortToolHint(tool: RealmTool): string {
  switch (tool) {
    case "select":
      return "Editing realms · A add city · M move · H assign · J join · L layers · Esc done";
    case "add":
      return "Click land to found a city · Esc put down tool";
    case "move":
      return "Click a city, then its new location · Esc put down tool";
    case "hand_over":
      return "Click provinces to assign or release · Esc put down tool";
    case "join":
      return "Click provinces to join together · Esc put down tool";
  }
}

export interface NamedId {
  id: number;
  name: string;
}

const byName = (a: NamedId, b: NamedId) => a.name.localeCompare(b.name);

/** Realms beside some provinces first, then all others, both by name. */
export function realmsByNearness(
  guide: PoliticalGuide,
  provinces: readonly number[],
): { near: Realm[]; far: Realm[] } {
  const own = new Set(provinces);
  const near = new Set<number>();
  for (const { provinces: sides } of guide.map.borders) {
    const other = own.has(sides[0] ?? -1) ? sides[1] : own.has(sides[1] ?? -1) ? sides[0] : null;
    const realm = other === null ? null : guide.provinces.get(other)?.realm;
    if (realm != null) near.add(realm);
  }
  const sorted = [...guide.map.realms].sort(byName);
  return {
    near: sorted.filter(({ id }) => near.has(id)),
    far: sorted.filter(({ id }) => !near.has(id)),
  };
}

/** Whether a realm stands above another one, directly or not, or is the same. */
export function rulesOver(guide: PoliticalGuide, above: number, below: number): boolean {
  let current: number | null = below;
  for (let steps = 0; current !== null && steps <= guide.realms.size; steps++) {
    if (current === above) return true;
    current = guide.realms.get(current)?.overlord ?? null;
  }
  return false;
}

/** What the next generated map keeps of this one; `null` if nothing. */
export function keptText(cities: number, realms: number): string | null {
  const count = (n: number, one: string, many: string) =>
    n === 0 ? [] : [`${n.toLocaleString()} ${n === 1 ? one : many}`];
  const parts = [...count(cities, "city", "cities"), ...count(realms, "realm", "realms")];
  return parts.length === 0 ? null : `Keeps ${parts.join(" and ")}`;
}

/** Whether a city governs its province or its realm. */
export function offices(guide: PoliticalGuide, city: City): { isSeat: boolean; isCapital: boolean } {
  const province = guide.provinces.get(city.province);
  const realm = province?.realm == null ? undefined : guide.realms.get(province.realm);
  return { isSeat: province?.capital === city.id, isCapital: realm?.capital === city.id };
}

/** Aggregate counts and totals for a realm (excluding vassals from direct totals). */
export function realmStats(guide: PoliticalGuide, realm: Realm) {
  const provinces = guide.provincesOf(realm.id);
  const vassals = guide.vassalsOf(realm.id);
  const sum = (list: readonly Province[], value: (province: Province) => number) =>
    list.reduce((total, province) => total + value(province), 0);
  const vassalProvinces = vassals.flatMap(({ id }) => guide.provincesOf(id));
  const cities = provinces
    .flatMap(({ id }) => guide.citiesOf(id))
    .sort((a, b) => b.population - a.population);
  const flooded = cities.filter((c) => c.is_flooded).length;
  return {
    provinces,
    vassals,
    cities,
    flooded,
    people: sum(provinces, (p) => p.population),
    km2: sum(provinces, (p) => p.area_km2),
    vassalPeople: sum(vassalProvinces, (p) => p.population),
    vassalKm2: sum(vassalProvinces, (p) => p.area_km2),
  };
}
