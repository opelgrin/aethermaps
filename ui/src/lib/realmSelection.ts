import type {
  City,
  PoliticalMap,
  Province,
  Realm,
  RouteLevel,
  RouteWay,
  SiteKind,
  WaterSpan,
} from "../bridge";
import { wrapLonDeg } from "../webgl/camera";
import type { LatLon } from "./globe";
import { indexPoliticalMap, provinceAt, type PoliticalIndex } from "./politicalMap";

/** Camera target for focusing a city, province, or realm on the map. */
export interface PickCameraTarget {
  center_lat_deg: number;
  center_lon_deg: number;
  zoom: number;
}

/** A part of the political map that the user picked. */
export interface RealmsPick {
  kind: "city" | "province" | "realm";
  id: number;
}

/** What only the map on show knows about a city or settlement. */
export interface PlaceFacts {
  at: LatLon;
  /** Whether the map is detailed enough for exact coordinates. */
  isPrecise: boolean;
  /** `null` while it loads; left out where nothing asks for it. */
  elevationM?: number | null;
  /** Built-up area, where the map has one. */
  areaKm2?: number | null;
}

/** What can be picked on a regional map, which adds settlements of its own. */
export type RegionalPick = RealmsPick | { kind: "settlement"; id: number };

export interface RealmsSelection extends RealmsPick {
  /** Where the user clicked; `null` if a link led here. */
  clickedAt: LatLon | null;
}

export interface RouteDescriptor {
  way: RouteWay;
  level: RouteLevel;
  water_spans?: WaterSpan[];
}

interface Neighbour extends RouteDescriptor {
  city: City;
  days: number;
}

/** Everything that the inspector looks up in a political map. */
export interface PoliticalGuide extends PoliticalIndex {
  map: PoliticalMap;
  cities: ReadonlyMap<number, City>;
  /** Cities of a province, the largest first. */
  citiesOf: (province: number) => readonly City[];
  /** Provinces of a realm, the most populous first. */
  provincesOf: (realm: number) => readonly Province[];
  vassalsOf: (realm: number) => readonly Realm[];
  /** Cities at the other end of the routes of a city, the closest first. */
  neighboursOf: (city: number) => readonly Neighbour[];
}

function groupBy<T>(items: readonly T[], key: (item: T) => number | null): Map<number, T[]> {
  const groups = new Map<number, T[]>();
  for (const item of items) {
    const id = key(item);
    if (id === null) continue;
    const group = groups.get(id);
    if (group) group.push(item);
    else groups.set(id, [item]);
  }
  return groups;
}

export function createPoliticalGuide(map: PoliticalMap): PoliticalGuide {
  const cities = new Map(map.cities.map((city) => [city.id, city]));
  const byPeople = (a: { population: number }, b: { population: number }) =>
    b.population - a.population;
  const cityGroups = groupBy([...map.cities].sort(byPeople), (city) => city.province);
  const provinceGroups = groupBy([...map.provinces].sort(byPeople), (province) => province.realm);
  const vassalGroups = groupBy(map.realms, (realm) => realm.overlord);
  const neighboursOf = (id: number) =>
    map.routes
      .flatMap(({ cities: [a, b], way, level, water_spans, days }) => {
        const city = a === id ? cities.get(b) : b === id ? cities.get(a) : undefined;
        return city ? [{ city, way, level, water_spans, days }] : [];
      })
      .sort((a, b) => a.days - b.days);
  return {
    ...indexPoliticalMap(map),
    map,
    cities,
    citiesOf: (province) => cityGroups.get(province) ?? [],
    provincesOf: (realm) => provinceGroups.get(realm) ?? [],
    vassalsOf: (realm) => vassalGroups.get(realm) ?? [],
    neighboursOf,
  };
}

/** Whether a map still has what was picked on an earlier one. */
export function hasPick(guide: PoliticalGuide, { kind, id }: RealmsPick): boolean {
  const lists = { city: guide.cities, province: guide.provinces, realm: guide.realms };
  return lists[kind].has(id);
}

/** What a click on the map picks: the city under the pointer, or else that land. */
export function pickAt(
  guide: PoliticalGuide,
  current: RealmsPick | null,
  clickedAt: LatLon,
  city: number | null,
): RealmsSelection | null {
  const pick: RealmsPick | null =
    city !== null
      ? { kind: "city", id: city }
      : pickLand(guide, current, provinceAt(guide.map, clickedAt));
  return pick && { ...pick, clickedAt };
}

/**
 * What a click on the land of a province picks: its realm. Once a realm is picked, clicks inside
 * it pick its provinces, and another click on the same province goes back to the realm.
 */
export function pickLand(
  guide: PoliticalGuide,
  current: RegionalPick | null,
  clicked: number | null,
): RealmsPick | null {
  const province = clicked === null ? undefined : guide.provinces.get(clicked);
  if (!province) return null;
  const { id, realm } = province;
  const isSame = current?.kind === "province" && current.id === id;
  if (realm === null) return isSame ? null : { kind: "province", id };
  const currentRealm =
    current?.kind === "realm"
      ? current.id
      : current?.kind === "province"
        ? (guide.provinces.get(current.id)?.realm ?? null)
        : null;
  return currentRealm === realm && !isSame
    ? { kind: "province", id }
    : { kind: "realm", id: realm };
}

/** Ids of the provinces that make up what was picked; none for a city. */
export function pickedProvinces(guide: PoliticalGuide, { kind, id }: RealmsPick): readonly number[] {
  if (kind === "city") return [];
  return kind === "province" ? [id] : guide.provincesOf(id).map((province) => province.id);
}

/** City that a pick is governed from, or the picked city itself. */
export function seatOf(guide: PoliticalGuide, { kind, id }: RealmsPick): City | undefined {
  if (kind === "city") return guide.cities.get(id);
  const land = kind === "province" ? guide.provinces.get(id) : guide.realms.get(id);
  return land && guide.cities.get(land.capital);
}

export type CityBadgeRole = "capital" | "seat" | "city";

/** Whether a city is a realm capital, provincial seat, or ordinary city. */
export function cityRoleIn(guide: PoliticalGuide, city: City): CityBadgeRole {
  const province = guide.provinces.get(city.province);
  const realm = province?.realm == null ? undefined : guide.realms.get(province.realm);
  if (realm?.capital === city.id) return "capital";
  if (province?.capital === city.id) return "seat";
  return "city";
}

/** Zoom used when locating a single city on the map. */
const CITY_LOCATE_ZOOM = 5.5;
/** Share of the view filled when locating a province or realm. */
const LAND_LOCATE_SHARE = 0.55;

/** Camera target that frames a city, province, or realm, handling the date line. */
export function locatePick(guide: PoliticalGuide, pick: RealmsPick): PickCameraTarget | null {
  if (pick.kind === "city") {
    const city = guide.cities.get(pick.id);
    return city
      ? { center_lat_deg: city.lat_deg, center_lon_deg: city.lon_deg, zoom: CITY_LOCATE_ZOOM }
      : null;
  }
  const provinceIds = new Set(pickedProvinces(guide, pick));
  if (provinceIds.size === 0) return null;
  const seat = seatOf(guide, pick);
  let refLon = seat?.lon_deg ?? 0;
  let minLat = Infinity;
  let maxLat = -Infinity;
  let minLon = Infinity;
  let maxLon = -Infinity;
  let foundRef = seat !== undefined;

  const include = (lat: number, lon: number) => {
    if (!foundRef) {
      refLon = lon;
      foundRef = true;
    }
    const relLon = wrapLonDeg(lon - refLon);
    if (lat < minLat) minLat = lat;
    if (lat > maxLat) maxLat = lat;
    if (relLon < minLon) minLon = relLon;
    if (relLon > maxLon) maxLon = relLon;
  };

  for (const border of guide.map.borders) {
    const [left, right] = border.provinces;
    if (
      (left !== null && provinceIds.has(left)) ||
      (right !== null && provinceIds.has(right))
    ) {
      const { line } = border;
      for (let i = 0; i + 1 < line.length; i += 2) {
        include(line[i] ?? 0, line[i + 1] ?? 0);
      }
    }
  }
  if (!Number.isFinite(minLat)) {
    return seat
      ? { center_lat_deg: seat.lat_deg, center_lon_deg: seat.lon_deg, zoom: CITY_LOCATE_ZOOM }
      : null;
  }
  const latSpan = Math.max(2, maxLat - minLat);
  const lonSpan = Math.max(2, maxLon - minLon);
  const zoom = Math.min(8, Math.max(1.2, LAND_LOCATE_SHARE * Math.min(360 / lonSpan, 180 / latSpan)));
  return {
    center_lat_deg: (minLat + maxLat) / 2,
    center_lon_deg: wrapLonDeg(refLon + (minLon + maxLon) / 2),
    zoom,
  };
}

export const SITE_NAMES: Record<SiteKind, string> = {
  plain: "Open country",
  pass: "Mountain pass",
  coast: "Coast",
  sheltered_coast: "Sheltered coast",
  lake_shore: "Lake shore",
  river: "River that carries boats",
  head_of_navigation: "Highest place boats reach on a river",
  confluence: "Meeting of two rivers",
  river_mouth: "River mouth",
  river_crossing: "River crossing",
  crossroads: "Crossroads",
  border_crossing: "Border crossing",
  waystation: "Main-road waystation",
  roadside: "Roadside",
  lake_outlet: "Lake outlet",
  fishing_cove: "Sheltered fishing cove",
  oasis: "Watered valley oasis",
  marsh_edge: "Marsh edge",
  valley_mouth: "Mountain valley mouth",
  pasture: "Highland pasture",
};

/** What to call a city by its rank. */
export const CITY_ROLE_NAMES: Record<CityBadgeRole, string> = {
  capital: "Capital",
  seat: "Provincial seat",
  city: "City",
};

/** Human-readable name for a route given its mode, hierarchy level, and waterway spans. */
export function routeLabel({ way, level, water_spans }: RouteDescriptor): string {
  if (way === "road") {
    return level === "main" ? "main road" : level === "common" ? "road" : "track";
  }
  const hasOpen = water_spans?.some((s) => s.kind === "open_water") ?? true;
  const hasRiver = water_spans?.some((s) => s.kind === "river") ?? false;
  if (hasRiver && !hasOpen) {
    return level === "main" ? "main river route" : level === "common" ? "river route" : "local river";
  }
  if (hasRiver && hasOpen) {
    return level === "main" ? "river & sea lane" : "river & boat";
  }
  return level === "main" ? "shipping lane" : level === "common" ? "boat route" : "local boat";
}
