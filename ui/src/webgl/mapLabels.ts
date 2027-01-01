import type { PoliticalMap } from "../bridge";
import { KM_PER_DEG, type LatLon } from "../lib/globe";
import { closeness, detail } from "./politicalLines";
import type { ScreenPoint } from "./mapView";

/** What the names on a map stand for; each has its own look. */
export type LabelStyle = "realm" | "province" | CityRole;
/** A city that governs a realm, one that governs a province, or any other; and the smaller
 * settlements, which only regional maps have. */
export type CityRole = "capital" | "seat" | "city" | "town" | "village" | "hamlet";
/** Id of a city of the world, or of a settlement that belongs to a regional map. */
export type PlaceId = number | `region:${number}`;

export interface CityPlace {
  id: PlaceId;
  at: LatLon;
  role: CityRole;
  isFlooded: boolean;
  name: string;
}

export interface LandPlace {
  at: LatLon;
  name: string;
  /** Distance from the place of the name to the closest edge of the land. */
  radiusKm: number;
}

/** Everything on a political map that has a name, the most important of each kind first. */
export interface NamedPlaces {
  realms: LandPlace[];
  provinces: LandPlace[];
  cities: CityPlace[];
}

/** How a map shows places, so that names fit any projection. */
export interface LabelProjection {
  /** Position of a place, or `null` where it cannot be seen. */
  project: (place: LatLon) => ScreenPoint | null;
  /** Kilometres for each pixel in the middle of the view. */
  kmPerPx: number;
  /** Width after which the map repeats sideways; `null` if it does not. */
  periodPx: number | null;
  /** Edges of the map, if nothing may reach beyond them. */
  bounds?: Box;
}

export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface PlacedCity {
  place: CityPlace;
  radiusPx: number;
}

export interface PlacedLabel {
  at: LatLon;
  text: string;
  style: LabelStyle;
  /** Size of the font. */
  sizePx: number;
  /** Middle of the text, from the position of its place. */
  offset: ScreenPoint;
}

export interface MapLabels {
  cities: PlacedCity[];
  labels: PlacedLabel[];
}

/** Measures the width of a text in its style, relative to the size of the font. */
export type MeasureText = (text: string, style: LabelStyle) => number;

const byImportance: Record<CityRole, number> = {
  capital: 0,
  seat: 1,
  city: 2,
  town: 3,
  village: 4,
  hamlet: 5,
};

/** Tells what a city of the world governs. */
export function cityRoles(map: PoliticalMap): (id: number) => CityRole {
  const capitals = new Set(map.realms.map((realm) => realm.capital));
  const seats = new Set(map.provinces.map((province) => province.capital));
  return (id) => (capitals.has(id) ? "capital" : seats.has(id) ? "seat" : "city");
}

export function namedPlaces(map: PoliticalMap): NamedPlaces {
  const role = cityRoles(map);
  const lands = (list: readonly (PoliticalMap["realms"][number] | PoliticalMap["provinces"][number])[]) =>
    list
      .flatMap(({ name, anchor }) =>
        anchor
          ? [{ name, at: { lat: anchor.lat_deg, lon: anchor.lon_deg }, radiusKm: anchor.radius_km }]
          : [],
      )
      .sort((a, b) => b.radiusKm - a.radiusKm);
  return {
    realms: lands(map.realms),
    provinces: lands(map.provinces),
    cities: [...map.cities]
      .sort((a, b) => b.population - a.population)
      .map((city) => ({
        id: city.id,
        at: { lat: city.lat_deg, lon: city.lon_deg },
        role: role(city.id),
        isFlooded: city.is_flooded,
        name: city.name,
      }))
      .sort((a, b) => byImportance[a.role] - byImportance[b.role]),
  };
}

/** Sizes of a symbol on a map of the world, of a country, and of a town with its surroundings. */
const CITY_RADIUS_PX: Record<CityRole, readonly [far: number, near: number, close: number]> = {
  capital: [3.2, 5, 6.5],
  seat: [2, 3.6, 5.5],
  city: [1.4, 2.8, 5.5],
  town: [1.2, 1.9, 3.3],
  village: [1, 1.5, 2.4],
  hamlet: [0.8, 1, 1.7],
};
/** Usual distance between two symbols of each kind, which keeps a map of the world readable. */
const CITY_SPACING_PX: Record<CityRole, number> = {
  capital: 12,
  seat: 22,
  city: 28,
  town: 12,
  village: 7,
  hamlet: 6,
};
const LABEL_SPACING_PX = 2;
/** Distance from the edge of the symbol of the selected city to the outside of its ring. */
export const SELECTED_RING_PX = 5;
/** Distance between a symbol and its name. */
const SYMBOL_GAP_PX = 3;
/** Size of a name on maps down to that of a country, and on one of a town. */
const CITY_NAME_SIZE_PX: Record<CityRole, readonly [near: number, close: number]> = {
  capital: [12, 15],
  seat: [11, 14],
  city: [10, 13],
  town: [9.5, 11.5],
  village: [9, 10.5],
  hamlet: [9, 9.5],
};
/** Closeness of the view from which on cities have names. */
const CITY_NAMES_FROM: Record<"capital" | "seat" | "city", number> = {
  capital: 0,
  seat: 0.08,
  city: 0.4,
};
/** Largest scales (`km` for each pixel) that show small settlements and their names. */
const SETTLEMENTS_TO_KM_PER_PX = {
  town: { symbol: 5, name: 2 },
  village: { symbol: 1.7, name: 0.85 },
  hamlet: { symbol: 0.95, name: 0.45 },
};
/** Height of a line of text, relative to the size of its font. */
const LINE_HEIGHT = 1.15;
/** Names of lands grow with the radius of the circle that fits around their place, and are left
 * out where they would be much wider than it. */
const LAND_NAMES = {
  realm: { sizePerRadius: 0.24, minPx: 10, maxPx: 20, widthPerRadius: 5 },
  province: { sizePerRadius: 0.22, minPx: 10, maxPx: 13, widthPerRadius: 2.4 },
};
/** Sides that the name of a city may be on, best first: the middle of the text relative to the
 * symbol, in halves of the width and height of both. */
const SIDES = [
  [1, 0],
  [-1, 0],
  [0, -1],
  [0, 1],
] as const;
/** Heights at which the name of a realm may be, in lines from its place, best first. */
const LINES = [0, -1.2, 1.2, -2.2, 2.2];

/** Boxes that are taken, in tiles to find the close ones. */
class TakenSpace {
  private static readonly TILE_PX = 64;
  private readonly tiles = new Map<string, Box[]>();
  private readonly periodPx: number | null;

  constructor(periodPx: number | null) {
    this.periodPx = periodPx;
  }

  /** Takes the space of a box unless some of it is gone already. */
  claim(box: Box): boolean {
    if (!this.isFree(box)) return false;
    for (const copy of this.copies(box)) {
      this.forTiles(copy, (key) => {
        const tile = this.tiles.get(key);
        if (tile) tile.push(copy);
        else this.tiles.set(key, [copy]);
      });
    }
    return true;
  }

  isFree(box: Box): boolean {
    return !this.copies(box).some((copy) => this.isTaken(copy));
  }

  /** A box beside the edge of the map also covers space on the other side. */
  private copies(box: Box): Box[] {
    const period = this.periodPx;
    if (period === null) return [box];
    return [-period, 0, period].map((shift) => ({
      ...box,
      left: box.left + shift,
      right: box.right + shift,
    }));
  }

  private isTaken(box: Box): boolean {
    let taken = false;
    this.forTiles(box, (key) => {
      taken ||= (this.tiles.get(key) ?? []).some(
        (other) =>
          box.left < other.right &&
          other.left < box.right &&
          box.top < other.bottom &&
          other.top < box.bottom,
      );
    });
    return taken;
  }

  private forTiles(box: Box, visit: (key: string) => void): void {
    const tile = (px: number) => Math.floor(px / TakenSpace.TILE_PX);
    for (let y = tile(box.top); y <= tile(box.bottom); y++) {
      for (let x = tile(box.left); x <= tile(box.right); x++) visit(`${x},${y}`);
    }
  }
}

function boxAround({ x, y }: ScreenPoint, halfWidth: number, halfHeight: number): Box {
  return { left: x - halfWidth, right: x + halfWidth, top: y - halfHeight, bottom: y + halfHeight };
}

function isSmall(role: CityRole): role is keyof typeof SETTLEMENTS_TO_KM_PER_PX {
  return role in SETTLEMENTS_TO_KM_PER_PX;
}

/**
 * Chooses the cities and names that fit on a map: the most important ones first, and never on top
 * of each other. Closer views have room for more. The city `selected` always has its symbol and name.
 */
export function layoutLabels(
  places: NamedPlaces,
  projection: LabelProjection,
  measure: MeasureText,
  show: { cities: boolean; labels: boolean },
  selected: PlaceId | null = null,
): MapLabels {
  const taken = new TakenSpace(projection.periodPx);
  const { bounds, kmPerPx } = projection;
  const isOnMap = ({ x, y }: ScreenPoint) =>
    !bounds || (x >= bounds.left && x <= bounds.right && y >= bounds.top && y <= bounds.bottom);
  /** Takes the space of a name if it is free and on the map. */
  const claimName = (box: Box) =>
    isOnMap({ x: box.left, y: box.top }) &&
    isOnMap({ x: box.right, y: box.bottom }) &&
    taken.claim(box);
  // Symbols keep a distance from each other, but not from names.
  const aroundSymbols = new TakenSpace(projection.periodPx);
  const [near, close] = [closeness(kmPerPx), detail(kmPerPx)];
  const labels: PlacedLabel[] = [];
  const cities: (PlacedCity & { px: ScreenPoint })[] = [];

  const symbolRadiusPx = (role: CityRole) => {
    const [farPx, nearPx, closePx] = CITY_RADIUS_PX[role];
    return farPx + (nearPx - farPx) * near + (closePx - nearPx) * close;
  };
  const placeCities = (role: CityRole) => {
    if (!show.cities) return;
    if (isSmall(role) && kmPerPx > SETTLEMENTS_TO_KM_PER_PX[role].symbol) return;
    const radiusPx = symbolRadiusPx(role);
    const reachPx = 0.5 * CITY_SPACING_PX[role];
    for (const place of places.cities) {
      if (place.role !== role || place.id === selected) continue;
      const px = projection.project(place.at);
      if (!px || !isOnMap(px)) continue;
      const symbol = boxAround(px, radiusPx + 1, radiusPx + 1);
      if (taken.isFree(symbol) && aroundSymbols.claim(boxAround(px, reachPx, reachPx))) {
        taken.claim(symbol);
        cities.push({ place, radiusPx, px });
      }
    }
  };
  const nameCity = ({ place, radiusPx, px }: (typeof cities)[number]) => {
    const [nearPx, closePx] = CITY_NAME_SIZE_PX[place.role];
    const sizePx = nearPx + (closePx - nearPx) * close;
    const heightPx = LINE_HEIGHT * sizePx;
    const widthPx = sizePx * measure(place.name, place.role);
    const reachPx = radiusPx + SYMBOL_GAP_PX;
    for (const [right, down] of SIDES) {
      const offset = {
        x: right * (0.5 * widthPx + reachPx),
        y: down * (0.5 * heightPx + reachPx),
      };
      const middle = { x: px.x + offset.x, y: px.y + offset.y };
      const box = boxAround(middle, 0.5 * widthPx, 0.5 * heightPx);
      if (claimName(box)) {
        labels.push({ at: place.at, text: place.name, style: place.role, sizePx, offset });
        break;
      }
    }
  };
  const nameCities = (role: CityRole) => {
    const isNamed = isSmall(role)
      ? kmPerPx <= SETTLEMENTS_TO_KM_PER_PX[role].name
      : near >= CITY_NAMES_FROM[role];
    if (!show.labels || !isNamed) return;
    for (const city of cities) {
      if (city.place.role === role && city.place.id !== selected) nameCity(city);
    }
  };
  const placeSelected = () => {
    const place = places.cities.find(({ id }) => id === selected);
    const px = place && projection.project(place.at);
    if (!place || !px) return;
    // Room for the ring around it.
    const radiusPx = symbolRadiusPx(place.role) + SELECTED_RING_PX;
    taken.claim(boxAround(px, radiusPx, radiusPx));
    nameCity({ place, radiusPx, px });
    cities.push({ place, radiusPx: radiusPx - SELECTED_RING_PX, px });
  };
  const nameLands = (style: "realm" | "province") => {
    if (!show.labels) return;
    for (const { at, name, radiusKm } of places[style === "realm" ? "realms" : "provinces"]) {
      const radiusPx = radiusKm / kmPerPx;
      const { sizePerRadius, minPx, maxPx, widthPerRadius } = LAND_NAMES[style];
      const sizePx = Math.max(minPx, Math.min(maxPx, sizePerRadius * radiusPx));
      const [widthPx, heightPx] = [sizePx * measure(name, style), sizePx * LINE_HEIGHT];
      if (widthPx > widthPerRadius * radiusPx) continue;
      const px = projection.project(at);
      if (!px) continue;
      for (const line of LINES) {
        const offset = { x: 0, y: line * heightPx };
        if (Math.abs(offset.y) > radiusPx) continue;
        const middle = { x: px.x, y: px.y + offset.y };
        const box = boxAround(middle, 0.5 * widthPx + LABEL_SPACING_PX, 0.5 * heightPx);
        if (claimName(box)) {
          labels.push({ at, text: name, style, sizePx, offset });
          break;
        }
      }
    }
  };

  placeSelected();
  // Names of realms move aside for their capitals, and everything else for both.
  placeCities("capital");
  nameLands("realm");
  nameCities("capital");
  placeCities("seat");
  nameCities("seat");
  placeCities("city");
  nameCities("city");
  nameLands("province");
  for (const role of ["town", "village", "hamlet"] as const) {
    placeCities(role);
    nameCities(role);
  }
  return { cities: cities.map(({ place, radiusPx }) => ({ place, radiusPx })), labels };
}

/** Steps for each doubling of the zoom at which names of a flat map are chosen again. */
const LAYOUTS_PER_DOUBLING = 4;

/**
 * The scale at which to lay out names on a flat map at `kmPerPx`. It changes in steps while the map
 * zooms, and is never smaller than the true scale, so what does not overlap on it does not overlap
 * on the map either.
 */
export function layoutScale(kmPerPx: number): number {
  const steps = Math.ceil(LAYOUTS_PER_DOUBLING * Math.log2(kmPerPx) - 1e-9);
  return 2 ** (steps / LAYOUTS_PER_DOUBLING);
}

/**
 * The projection on which to lay out a flat, wrapped map at `kmPerPx`. It covers the whole world,
 * so names stay the same while the map moves.
 */
export function flatLayoutProjection(kmPerPx: number): LabelProjection {
  const layoutKmPerPx = layoutScale(kmPerPx);
  const pxPerDeg = KM_PER_DEG / layoutKmPerPx;
  return {
    project: ({ lat, lon }) => ({ x: lon * pxPerDeg, y: -lat * pxPerDeg }),
    kmPerPx: layoutKmPerPx,
    periodPx: 360 * pxPerDeg,
  };
}
