import type {
  PoliticalMap,
  ProjectedName,
  ProjectedWorldPolitical,
  RegionalEndpoint,
  RegionalSettlement,
  RegionMeta,
  RegionRealmsView,
  UrbanFootprint,
} from "../bridge";
import {
  cityRoles,
  type CityPlace,
  type CityRole,
  type LabelProjection,
  type LandPlace,
  type NamedPlaces,
  type PlaceId,
} from "../webgl/mapLabels";
import type { ScreenPoint } from "../webgl/mapView";
import {
  clampRegionCamera,
  kmPerPx,
  mapPointAt,
  regionSizeKm,
  type RegionCamera,
  type RegionMapView,
} from "../webgl/regionCamera";
import type { LatLon } from "./globe";
import {
  cityRoleIn,
  hasPick,
  routeLabel,
  type PlaceFacts,
  type PoliticalGuide,
  type RegionalPick,
} from "./realmSelection";
import { frameCenter, RegionProjection, type MapPoint } from "./regions";

/** Villages below this population are displayed as Hamlets. */
export const HAMLET_MAX_POPULATION = 250;
/** Width below which the built-up area of a settlement is left out for its symbol. */
const MIN_FOOTPRINT_PX = 3;

export type RegionalTool = "inspect" | "add_town" | "add_village" | "move";

/** A place at the other end of a route, as in the inspector. */
export interface RegionalNeighbour {
  pick: RegionalPick;
  name: string;
  role: CityRole;
  isFlooded: boolean;
  routeName: string;
  days: number;
}

export const SETTLEMENT_NAMES = { town: "Town", village: "Village", hamlet: "Hamlet" } as const;

export function settlementRole(settlement: RegionalSettlement): "town" | "village" | "hamlet" {
  if (settlement.tier === "town") return "town";
  return settlement.population < HAMLET_MAX_POPULATION ? "hamlet" : "village";
}

/** What a place on the map stands for. */
export function pickOfPlace(id: PlaceId): RegionalPick {
  return typeof id === "number"
    ? { kind: "city", id }
    : { kind: "settlement", id: Number(id.slice("region:".length)) };
}

/** The symbol of a pick on the map; `null` for land. */
export function placeOfPick({ kind, id }: RegionalPick): PlaceId | null {
  if (kind === "city") return id;
  return kind === "settlement" ? `region:${id}` : null;
}

/** Everything on a regional map that has a name, the most important of each kind first. */
export function regionalPlaces(
  { projected, settlements }: Pick<RegionRealmsView, "projected" | "settlements">,
  world: PoliticalMap,
): NamedPlaces {
  const worldCities = new Map(world.cities.map((city) => [city.id, city]));
  const role = cityRoles(world);
  const cities = projected.cities.flatMap(({ city_id, snapped_lat_deg, snapped_lon_deg }) => {
    const city = worldCities.get(city_id);
    if (!city) return [];
    const at = { lat: snapped_lat_deg, lon: snapped_lon_deg };
    const place = { id: city_id, at, role: role(city_id), name: city.name, isFlooded: false };
    return [{ place, population: city.population }];
  });
  const regional = settlements.map((settlement) => {
    const { id, name, population, lat_deg, lon_deg } = settlement;
    const place: CityPlace = {
      id: `region:${id}`,
      at: { lat: lat_deg, lon: lon_deg },
      role: settlementRole(settlement),
      name,
      isFlooded: false,
    };
    return { place, population };
  });
  const lands = (
    names: readonly ProjectedName[],
    lands: readonly { id: number; name: string }[],
  ): LandPlace[] => {
    const nameOf = new Map(lands.map(({ id, name }) => [id, name]));
    return names
      .flatMap(({ id, anchor }) => {
        const name = nameOf.get(id);
        if (name === undefined) return [];
        return [{ name, at: { lat: anchor.lat_deg, lon: anchor.lon_deg }, radiusKm: anchor.radius_km }];
      })
      .sort((a, b) => b.radiusKm - a.radiusKm);
  };
  return {
    realms: lands(projected.realm_names, world.realms),
    provinces: lands(projected.province_names, world.provinces),
    cities: [...cities, ...regional]
      .sort((a, b) => b.population - a.population)
      .map(({ place }) => place),
  };
}

/** Returns the projection on which to lay out the names of a regional map at each scale. */
export function regionalLayout(region: RegionMeta): (kmPerPx: number) => LabelProjection {
  const projection = new RegionProjection(frameCenter(region));
  const { widthKm, heightKm } = regionSizeKm(region);
  return (kmPerPx) => {
    const [right, bottom] = [widthKm / 2 / kmPerPx, heightKm / 2 / kmPerPx];
    return {
      project: (place) => {
        const { eastKm, northKm } = projection.toMap(place);
        return { x: eastKm / kmPerPx, y: -northKm / kmPerPx };
      },
      kmPerPx,
      periodPx: null,
      bounds: { left: -right, right, top: -bottom, bottom },
    };
  };
}

/** Whether a map at `scale` (`km` for each pixel) has room for the shape of a built-up area. */
export function showsFootprint(
  footprint: UrbanFootprint | null,
  scale: number,
): footprint is UrbanFootprint {
  return footprint !== null && Math.sqrt(footprint.area_km2) >= MIN_FOOTPRINT_PX * scale;
}

/** Ray-casting point-in-polygon check against smoothed urban footprint rings (`[east_m, north_m]`). */
export function pointInFootprint(
  eastM: number,
  northM: number,
  footprint: UrbanFootprint | null,
): boolean {
  if (!footprint || footprint.rings_m.length === 0) return false;
  for (const ring of footprint.rings_m) {
    if (ring.length < 3) continue;
    let inside = false;
    for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
      const pi = ring[i];
      const pj = ring[j];
      if (!pi || !pj) continue;
      const [xi, yi] = pi;
      const [xj, yj] = pj;
      const intersects =
        yi > northM !== yj > northM &&
        eastM < ((xj - xi) * (northM - yi)) / (yj - yi || 1e-9) + xi;
      if (intersects) inside = !inside;
    }
    if (inside) return true;
  }
  return false;
}

/** The settlement whose built-up area the map shows at a point on the screen. */
export function footprintAt(
  view: RegionMapView,
  { projected, settlements }: Pick<RegionRealmsView, "projected" | "settlements">,
  pointer: ScreenPoint,
): RegionalPick | null {
  const { eastKm, northKm } = mapPointAt(view, pointer);
  const scale = kmPerPx(view);
  const covers = ({ footprint }: { footprint: UrbanFootprint | null }) =>
    showsFootprint(footprint, scale) &&
    pointInFootprint(eastKm * 1000, northKm * 1000, footprint);
  const city = projected.cities.find(covers);
  if (city) return { kind: "city", id: city.city_id };
  const settlement = settlements.find(covers);
  return settlement ? { kind: "settlement", id: settlement.id } : null;
}

/** Whether the map still has what was picked on it. Cities beyond its edges count, as links lead
 * to them. */
export function hasRegionalPick(
  guide: PoliticalGuide,
  { settlements }: Pick<RegionRealmsView, "settlements">,
  pick: RegionalPick,
): boolean {
  return pick.kind === "settlement"
    ? settlements.some(({ id }) => id === pick.id)
    : hasPick(guide, pick);
}

/** Where a regional map shows a city or settlement; `null` for land and for cities beyond it. */
export function placeOnMap(
  { projected, settlements }: Pick<RegionRealmsView, "projected" | "settlements">,
  { kind, id }: RegionalPick,
): (LatLon & MapPoint & { footprint: UrbanFootprint | null }) | null {
  if (kind === "city") {
    const city = projected.cities.find(({ city_id }) => city_id === id);
    return city
      ? {
          lat: city.snapped_lat_deg,
          lon: city.snapped_lon_deg,
          eastKm: city.east_m / 1000,
          northKm: city.north_m / 1000,
          footprint: city.footprint,
        }
      : null;
  }
  const settlement =
    kind === "settlement" ? settlements.find((item) => item.id === id) : undefined;
  return settlement
    ? {
        lat: settlement.lat_deg,
        lon: settlement.lon_deg,
        eastKm: settlement.east_m / 1000,
        northKm: settlement.north_m / 1000,
        footprint: settlement.footprint,
      }
    : null;
}

/** What a regional map knows about a city or settlement on it. */
export function regionalPlaceFacts(
  realms: Pick<RegionRealmsView, "projected" | "settlements">,
  pick: RegionalPick,
): PlaceFacts | null {
  const place = placeOnMap(realms, pick);
  return place && { at: place, isPrecise: true, areaKm2: place.footprint?.area_km2 ?? null };
}

/**
 * Returns the province at a place of a regional map (`km`), or `null` where nobody rules: the one
 * on that side of the closest border. Like the names and colours of the map, it follows the
 * borders as drawn, which bend with the terrain. A map without borders lies within one province.
 */
export function provinceFinder({
  borders,
  province_names,
}: Pick<ProjectedWorldPolitical, "borders" | "province_names">): (at: MapPoint) => number | null {
  const only = province_names[0]?.id ?? null;
  return ({ eastKm, northKm }) => {
    const [x, y] = [eastKm * 1000, northKm * 1000];
    let closestSq = Infinity;
    let straightness = 0;
    let province = only;
    for (const { provinces, line_m } of borders) {
      for (let i = 1; i < line_m.length; i++) {
        const [from, to] = [line_m[i - 1], line_m[i]];
        if (!from || !to) continue;
        const [dx, dy] = [to[0] - from[0], to[1] - from[1]];
        const lengthSq = dx * dx + dy * dy;
        if (lengthSq === 0) continue;
        const [px, py] = [x - from[0], y - from[1]];
        const t = Math.max(0, Math.min(1, (px * dx + py * dy) / lengthSq));
        const [ax, ay] = [px - t * dx, py - t * dy];
        const distanceSq = ax * ax + ay * ay;
        if (distanceSq > closestSq * (1 + 1e-9)) continue;
        // Where the closest point is a corner, only the piece that is seen most from the side
        // tells on which side the place lies.
        const cross = dx * py - dy * px;
        const seen = Math.abs(cross) / Math.sqrt(lengthSq);
        const isCloser = distanceSq < closestSq * (1 - 1e-9);
        if (!isCloser && seen <= straightness) continue;
        closestSq = Math.min(closestSq, distanceSq);
        straightness = seen;
        province = provinces[cross > 0 ? 0 : 1];
      }
    }
    return province;
  };
}

/** Scale at which the map shows a city or settlement with the villages around it. */
const LOCATE_KM_PER_PX = 0.35;
/** Share of the view that a province or realm fills when it is located. */
const LAND_LOCATE_SHARE = 0.8;

/** The camera that shows a pick, or `null` if the map has nothing of it. */
export function locateOnMap(
  view: RegionMapView,
  realms: Pick<RegionRealmsView, "projected" | "settlements">,
  pick: RegionalPick,
  provinces: readonly number[],
): RegionCamera | null {
  const zoomTo = (scale: number) => (view.camera.zoom * kmPerPx(view)) / scale;
  const place = placeOnMap(realms, pick);
  if (place) {
    const zoom = Math.max(view.camera.zoom, zoomTo(LOCATE_KM_PER_PX));
    return clampRegionCamera(view.region, view, { ...place, zoom });
  }
  const box = landBox(view.region, realms.projected, new Set(provinces));
  if (!box) return null;
  const { west, east, south, north } = box;
  const scale =
    Math.max((east - west) / view.widthPx, (north - south) / view.heightPx, 1e-3) /
    LAND_LOCATE_SHARE;
  return clampRegionCamera(view.region, view, {
    eastKm: (west + east) / 2,
    northKm: (south + north) / 2,
    zoom: Math.max(1, zoomTo(scale)),
  });
}

/** Extent (`km`) of the part of some provinces that a map shows, from their borders and, where
 * the edges of the map cut them off, its corners. */
function landBox(
  region: RegionMeta,
  projected: ProjectedWorldPolitical,
  provinces: ReadonlySet<number>,
) {
  const isInside = (id: number | null) => id !== null && provinces.has(id);
  const points: (readonly [number, number])[] = projected.borders
    .filter(({ provinces: sides }) => sides.some(isInside))
    .flatMap(({ line_m }) => line_m.map(([east, north]) => [east / 1000, north / 1000] as const));
  const { widthKm, heightKm } = regionSizeKm(region);
  const provinceAt = provinceFinder(projected);
  for (const east of [-widthKm / 2, widthKm / 2]) {
    for (const north of [-heightKm / 2, heightKm / 2]) {
      const inset = { eastKm: 0.999 * east, northKm: 0.999 * north };
      if (isInside(provinceAt(inset))) points.push([east, north]);
    }
  }
  if (points.length === 0) return null;
  const box = { west: Infinity, east: -Infinity, south: Infinity, north: -Infinity };
  for (const [east, north] of points) {
    box.west = Math.min(box.west, east);
    box.east = Math.max(box.east, east);
    box.south = Math.min(box.south, north);
    box.north = Math.max(box.north, north);
  }
  return box;
}

/** Places at the other ends of the routes of a city or settlement, the closest first. Cities of
 * the world may lie beyond the map. */
export function regionalNeighboursOf(
  { routes, settlements }: Pick<RegionRealmsView, "routes" | "settlements">,
  guide: PoliticalGuide,
  pick: RegionalPick,
): RegionalNeighbour[] {
  const isPick = (end: RegionalEndpoint) =>
    end.kind === (pick.kind === "city" ? "world_city" : "regional") && end.id === pick.id;
  const cityAt = (id: number, routeName: string, days: number): RegionalNeighbour[] => {
    const city = guide.cities.get(id);
    if (!city) return [];
    const role = cityRoleIn(guide, city);
    const { name, is_flooded: isFlooded } = city;
    return [{ pick: { kind: "city", id }, name, role, isFlooded, routeName, days }];
  };
  const found = routes.flatMap(({ endpoints: [a, b], way, level, water_spans, days }): RegionalNeighbour[] => {
    const other = isPick(a) ? b : isPick(b) ? a : null;
    if (!other) return [];
    const routeName = routeLabel({ way, level, water_spans });
    if (other.kind === "world_city") return cityAt(other.id, routeName, days);
    const settlement = settlements.find(({ id }) => id === other.id);
    if (!settlement) return [];
    const { id, name } = settlement;
    const role = settlementRole(settlement);
    return [{ pick: { kind: "settlement", id }, name, role, isFlooded: false, routeName, days }];
  });
  if (pick.kind === "city") {
    for (const { city, way, level, water_spans, days } of guide.neighboursOf(pick.id)) {
      found.push(...cityAt(city.id, routeLabel({ way, level, water_spans }), days));
    }
  }
  const seen = new Set<PlaceId | null>();
  return found
    .sort((a, b) => a.days - b.days)
    .filter((neighbour) => {
      const place = placeOfPick(neighbour.pick);
      if (seen.has(place)) return false;
      seen.add(place);
      return true;
    });
}

/** Human-readable status hint for the active regional settlement editing tool. */
export function regionalToolHint(
  tool: RegionalTool,
  selection: RegionalPick | null,
  realms: RegionRealmsView | null,
): string {
  switch (tool) {
    case "inspect":
      return "Click a settlement to edit it, or pick a tool on the left";
    case "add_town":
      return "Click buildable land to place a new town";
    case "add_village":
      return "Click buildable land to place a new village";
    case "move": {
      if (selection?.kind === "settlement") {
        const s = realms?.settlements.find((item) => item.id === selection.id);
        return s ? `Click buildable land to move ${s.name}` : "Click buildable land to move";
      }
      return "Click a town or village first, then click where to move it";
    }
  }
}
