import type { Border, LatLonLine, PoliticalMap, Province, Realm } from "../bridge";
import { REALM_CLASS_COLORS, type Rgb } from "./palette.generated";
import { wrapLonDeg } from "../webgl/camera";
import type { LatLon } from "./globe";

/** Lookups by id that drawing and reading a political map need. */
export interface PoliticalIndex {
  provinces: ReadonlyMap<number, Province>;
  realms: ReadonlyMap<number, Realm>;
  /** Realm at the top of the chain of overlords above a realm, or the realm itself. */
  sovereignOf: (realm: number) => number;
}

export function indexPoliticalMap(map: PoliticalMap): PoliticalIndex {
  const provinces = new Map(map.provinces.map((province) => [province.id, province]));
  const realms = new Map(map.realms.map((realm) => [realm.id, realm]));
  const sovereignOf = (realm: number) => {
    let top = realm;
    // Overlords never form a cycle, but a damaged project must not hang the app.
    for (let step = 0; step < map.realms.length; step++) {
      const overlord = realms.get(top)?.overlord ?? null;
      if (overlord === null) break;
      top = overlord;
    }
    return top;
  };
  return { provinces, realms, sovereignOf };
}

/** Colour of a realm on the map: the classes for sea and unclaimed land come before all realms, and
 * those for vassals after them. */
export function realmRgb({ color, overlord }: Pick<Realm, "color" | "overlord">): Rgb {
  const count = (REALM_CLASS_COLORS.length - 2) / 2;
  return REALM_CLASS_COLORS[2 + (color % count) + (overlord === null ? 0 : count)] ?? [0, 0, 0];
}

/** What a border separates, from the weakest to the strongest. */
export type BorderRank = "province" | "realm" | "sovereign";

export function borderRank({ provinces }: Pick<Border, "provinces">, index: PoliticalIndex): BorderRank {
  const [left, right] = provinces.map((id) =>
    id === null ? null : (index.provinces.get(id)?.realm ?? null),
  ) as [number | null, number | null];
  if (left === right) return "province";
  if (left === null || right === null) return "sovereign";
  return index.sovereignOf(left) === index.sovereignOf(right) ? "realm" : "sovereign";
}

/** Returns what to call a place on a political map, such as `Varn · Toren province`. */
export function createPlaceNamer(
  map: PoliticalMap,
  provinceOf: (point: LatLon) => number | null = (point) => provinceAt(map, point),
): (point: LatLon) => string | null {
  const index = indexPoliticalMap(map);
  return (point) => {
    const id = provinceOf(point);
    const province = id === null ? undefined : index.provinces.get(id);
    if (!province) return null;
    const realm = province.realm === null ? undefined : index.realms.get(province.realm);
    return `${realm?.name ?? "unclaimed"} · ${province.name} province`;
  };
}

/** Calls `visit` with the ends of every piece of a line; the second longitude may pass 180°. */
function forEachPiece(
  line: LatLonLine,
  visit: (fromLat: number, fromLon: number, toLat: number, toLon: number) => void,
): void {
  for (let i = 0; i + 3 < line.length; i += 2) {
    const lon = line[i + 1] ?? 0;
    visit(line[i] ?? 0, lon, line[i + 2] ?? 0, lon + wrapLonDeg((line[i + 3] ?? 0) - lon));
  }
}

/**
 * Id of the province at a place, or `null` where nobody rules. Like the engine's `ProvinceFinder`,
 * it takes the province beside the closest border along the parallel, so that it changes exactly
 * at the lines on the map.
 */
export function provinceAt(map: PoliticalMap, { lat, lon }: LatLon): number | null {
  let closestDeg = Infinity;
  let province: number | null = null;
  for (const { line, provinces } of map.borders) {
    forEachPiece(line, (fromLat, fromLon, toLat, toLon) => {
      // An end on the parallel counts as south of it, so that a line is crossed once there.
      const [fromNorth, toNorth] = [fromLat > lat, toLat > lat];
      if (fromNorth === toNorth) return;
      const crossing = fromLon + ((toLon - fromLon) * (lat - fromLat)) / (toLat - fromLat);
      // Way west to the crossing, all around the globe if need be.
      const westDeg = (((lon - crossing) % 360) + 360) % 360;
      if (westDeg >= closestDeg) return;
      closestDeg = westDeg;
      // East of a line that runs north lies its right side.
      province = provinces[toNorth ? 1 : 0];
    });
  }
  return closestDeg < Infinity ? province : provinceOnMeridian(map, { lat, lon });
}

/** Province at a place whose parallel no border crosses, from the closest border along the meridian. */
function provinceOnMeridian(map: PoliticalMap, { lat, lon }: LatLon): number | null {
  let closestDeg = Infinity;
  let province: number | null = null;
  for (const { line, provinces } of map.borders) {
    forEachPiece(line, (fromLat, fromLon, toLat, toLon) => {
      const west = wrapLonDeg(fromLon - lon);
      const east = west + toLon - fromLon;
      if (west > 0 === east > 0) return;
      const crossing = fromLat - ((toLat - fromLat) * west) / (east - west);
      const distanceDeg = Math.abs(crossing - lat);
      if (distanceDeg >= closestDeg) return;
      closestDeg = distanceDeg;
      // North of a line that runs east lies its left side.
      const isNorthOfLine = lat >= crossing;
      province = provinces[isNorthOfLine === toLon > fromLon ? 0 : 1];
    });
  }
  return province;
}
