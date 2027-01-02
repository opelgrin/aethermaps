import { describe, expect, it } from "vitest";

import type { City, PoliticalMap } from "../bridge";
import {
  flatLayoutProjection,
  layoutLabels,
  namedPlaces,
  type LabelProjection,
  type MapLabels,
} from "./mapLabels";

/** Forty cities along a coast that crosses the date line, one realm for every ten. */
const CITIES: City[] = Array.from({ length: 40 }, (_, i) => ({
  id: i,
  lat_deg: 10 + 3 * Math.sin(i),
  lon_deg: ((160 + i + 180) % 360) - 180,
  name: `City${i}`,
  population: 1000 * (40 - i),
  trade_population: 0,
  province: Math.floor(i / 5),
  site: "coast",
  people_nearby: 1,
  is_port: true,
  is_fixed: false,
  is_flooded: i === 3,
}));
const anchorOf = (i: number, radius_km: number) => ({
  lat_deg: 4,
  lon_deg: CITIES[i]?.lon_deg ?? 0,
  radius_km,
});
const MAP: PoliticalMap = {
  revision: 1,
  cities: CITIES,
  provinces: Array.from({ length: 8 }, (_, id) => ({
    id,
    capital: 5 * id,
    name: `Province${id}`,
    realm: Math.floor(id / 2),
    area_km2: 1,
    population: 1,
    anchor: anchorOf(5 * id + 2, 200),
  })),
  realms: Array.from({ length: 4 }, (_, id) => ({
    id,
    capital: 10 * id,
    name: `Realm${id}`,
    overlord: null,
    color: id,
    anchor: anchorOf(10 * id + 5, 450),
  })),
  borders: [],
  routes: [],
  kept: { provinces: [], realms: [], locked: [] },
};
const PLACES = namedPlaces(MAP);
const measure = (text: string) => 0.55 * text.length;
const ALL = { cities: true, labels: true };

function boxes({ labels }: MapLabels, { project }: LabelProjection) {
  return labels.flatMap(({ at, text, sizePx, offset }) => {
    const px = project(at);
    if (!px) return [];
    const [x, y] = [px.x + offset.x, px.y + offset.y];
    const [halfWidth, halfHeight] = [0.5 * sizePx * measure(text), 0.5 * sizePx];
    return [{ left: x - halfWidth, right: x + halfWidth, top: y - halfHeight, bottom: y + halfHeight }];
  });
}

describe("the selected city", () => {
  const FAR = flatLayoutProjection(40);

  it("shows with its name where it would be left out, and never twice", () => {
    const before = layoutLabels(PLACES, FAR, measure, ALL);
    const hidden = PLACES.cities.find(
      ({ id }) => !before.cities.some(({ place }) => place.id === id),
    );
    if (!hidden) throw new Error("every city fits, so the test shows nothing");
    const after = layoutLabels(PLACES, FAR, measure, ALL, hidden.id);
    expect(after.cities.filter(({ place }) => place.id === hidden.id)).toHaveLength(1);
    expect(after.labels.filter(({ text }) => text === hidden.name)).toHaveLength(1);
  });

  it("shows while cities and names are switched off", () => {
    const { cities, labels } = layoutLabels(PLACES, FAR, measure, { cities: false, labels: false }, 0);
    expect(cities.map(({ place }) => place.id)).toEqual([0]);
    expect(labels.map(({ text }) => text)).toEqual(["City0"]);
  });
});

describe("layoutLabels", () => {
  it.each([38, 20, 8, 2])("keeps names apart at %d km/px, also across the date line", (kmPerPx) => {
    const layout = flatLayoutProjection(kmPerPx);
    const period = layout.periodPx ?? 0;
    const all = boxes(layoutLabels(PLACES, layout, measure, ALL), layout);
    expect(all.length).toBeGreaterThan(0);
    // What fits on the coarser grid of the layout also fits at the true scale.
    all.forEach((a, i) => {
      for (const b of all.slice(i + 1)) {
        for (const shift of [-period, 0, period]) {
          const isApart =
            a.right <= b.left + shift ||
            b.right + shift <= a.left ||
            a.bottom <= b.top ||
            b.bottom <= a.top;
          expect(isApart).toBe(true);
        }
      }
    });
  });

  it("shows more in closer views, and capitals before other cities", () => {
    const at = (kmPerPx: number) =>
      layoutLabels(PLACES, flatLayoutProjection(kmPerPx), measure, ALL);
    const [far, near] = [at(38), at(2)];
    expect(near.cities.length).toBe(CITIES.length);
    expect(far.cities.length).toBeLessThan(near.cities.length);
    expect(near.labels.length).toBeGreaterThan(far.labels.length);
    expect(far.cities.filter(({ place }) => place.role === "capital")).toHaveLength(4);
  });

  it("does not change through small steps of the zoom, and never packs tighter than the map", () => {
    const { kmPerPx } = flatLayoutProjection(10);
    expect(flatLayoutProjection(10.2).kmPerPx).toBe(kmPerPx);
    for (const scale of [1.3, 7, 10, 38]) {
      expect(flatLayoutProjection(scale).kmPerPx).toBeGreaterThanOrEqual(scale * (1 - 1e-6));
    }
  });

  it("leaves out what is switched off or out of sight", () => {
    const flat = flatLayoutProjection(5);
    const noNames = layoutLabels(PLACES, flat, measure, { cities: true, labels: false });
    expect(noNames.labels).toHaveLength(0);
    expect(noNames.cities.length).toBeGreaterThan(0);
    const noCities = layoutLabels(PLACES, flat, measure, { cities: false, labels: true });
    expect(noCities.cities).toHaveLength(0);
    expect(noCities.labels.every(({ style }) => style === "realm" || style === "province")).toBe(true);
    const hidden = { project: () => null, kmPerPx: 5, periodPx: null };
    expect(layoutLabels(PLACES, hidden, measure, ALL)).toEqual({ cities: [], labels: [] });
  });

  it("handles empty maps and polar coordinates safely", () => {
    const flat = flatLayoutProjection(10);
    const empty = namedPlaces({ ...MAP, cities: [], provinces: [], realms: [] });
    expect(layoutLabels(empty, flat, measure, ALL)).toEqual({ cities: [], labels: [] });
    const base: City = {
      id: 1,
      lat_deg: 90,
      lon_deg: 0,
      name: "North",
      population: 40_000,
      trade_population: 0,
      province: 0,
      site: "coast",
      people_nearby: 1,
      is_port: false,
      is_fixed: false,
      is_flooded: false,
    };
    const polarCities: City[] = [base, { ...base, id: 2, name: "South", lat_deg: -90, lon_deg: 180 }];
    const polar = namedPlaces({ ...MAP, cities: polarCities, provinces: [], realms: [] });
    const laid = layoutLabels(polar, flat, measure, ALL);
    for (const item of laid.cities) {
      const px = flat.project(item.place.at);
      expect(px).not.toBeNull();
      expect(Number.isFinite(px?.x) && Number.isFinite(px?.y)).toBe(true);
    }
    for (const item of laid.labels) {
      const px = flat.project(item.at);
      expect(px).not.toBeNull();
      expect(Number.isFinite(px?.x) && Number.isFinite(px?.y)).toBe(true);
    }
  });
});
