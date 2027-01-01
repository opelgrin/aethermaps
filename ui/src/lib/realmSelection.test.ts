import { describe, expect, it } from "vitest";

import type { City, PoliticalMap, Province, Realm } from "../bridge";
import {
  cityRoleIn,
  createPoliticalGuide,
  hasPick,
  locatePick,
  pickAt,
  pickedProvinces,
  seatOf,
  type RealmsPick,
} from "./realmSelection";

const city = (id: number, province: number, population: number): City => ({
  id,
  lat_deg: 5,
  lon_deg: 10 * province + id / 10,
  name: `C${id}`,
  population,
  trade_population: 0,
  province,
  site: "river_mouth",
  people_nearby: 1_200_000,
  is_port: false,
  is_fixed: false,
  is_flooded: false,
});
const province = (id: number, realm: number | null, capital: number, population: number): Province => ({
  id,
  capital,
  name: `P${id}`,
  realm,
  area_km2: 100,
  population,
  anchor: null,
});
const realm = (id: number, capital: number, overlord: number | null): Realm => ({
  id,
  capital,
  name: `R${id}`,
  overlord,
  color: id,
  anchor: null,
});

/** Provinces 1 to 4 lie side by side, 10° wide each from 10° east; 4 is unclaimed. */
const MAP: PoliticalMap = {
  kept: { provinces: [], realms: [], locked: [] },
  revision: 1,
  cities: [city(1, 1, 50), city(2, 1, 90), city(3, 2, 70), city(4, 3, 20), city(5, 4, 5)],
  provinces: [province(1, 1, 1, 100), province(2, 1, 3, 300), province(3, 2, 4, 50), province(4, null, 5, 9)],
  realms: [realm(1, 1, null), realm(2, 4, 1)],
  borders: [1, 2, 3, 4, 5].map((i) => ({
    // Northwards, so that the province to the east is on the right.
    provinces: [i > 1 ? i - 1 : null, i < 5 ? i : null],
    line: new Float32Array([0, 10 * i, 10, 10 * i]),
  })),
  routes: [
    { cities: [1, 3], way: "road", level: "common", days: 9, line: new Float32Array() },
    { cities: [2, 1], way: "boat", level: "common", days: 4, line: new Float32Array() },
    { cities: [3, 4], way: "road", level: "common", days: 1, line: new Float32Array() },
  ],
};
const GUIDE = createPoliticalGuide(MAP);
const inProvince = (id: number) => ({ lat: 5, lon: 10 * id + 5 });

describe("createPoliticalGuide", () => {
  it("lists the largest first and routes from either end, the closest first", () => {
    expect(GUIDE.citiesOf(1).map(({ id }) => id)).toEqual([2, 1]);
    expect(GUIDE.provincesOf(1).map(({ id }) => id)).toEqual([2, 1]);
    expect(GUIDE.vassalsOf(1).map(({ id }) => id)).toEqual([2]);
    expect(GUIDE.neighboursOf(1).map(({ city: { id }, days }) => [id, days])).toEqual([
      [2, 4],
      [3, 9],
    ]);
    expect(GUIDE.neighboursOf(5)).toEqual([]);
  });
});

describe("pickAt", () => {
  const click = (current: RealmsPick | null, provinceId: number, cityId: number | null = null) => {
    const picked = pickAt(GUIDE, current, inProvince(provinceId), cityId);
    return picked && [picked.kind, picked.id];
  };

  it("picks the realm first, then provinces inside it, and the realm again", () => {
    expect(click(null, 1)).toEqual(["realm", 1]);
    expect(click({ kind: "realm", id: 1 }, 1)).toEqual(["province", 1]);
    expect(click({ kind: "province", id: 1 }, 2)).toEqual(["province", 2]);
    expect(click({ kind: "province", id: 2 }, 2)).toEqual(["realm", 1]);
  });

  it("starts over with the realm of land elsewhere", () => {
    expect(click({ kind: "realm", id: 1 }, 3)).toEqual(["realm", 2]);
    expect(click({ kind: "province", id: 1 }, 3)).toEqual(["realm", 2]);
    expect(click({ kind: "city", id: 1 }, 1)).toEqual(["realm", 1]);
  });

  it("picks unclaimed provinces at once and lets go of them on another click", () => {
    expect(click(null, 4)).toEqual(["province", 4]);
    expect(click({ kind: "province", id: 4 }, 4)).toBeNull();
  });

  it("prefers the city under the pointer and finds nothing outside", () => {
    expect(click({ kind: "realm", id: 1 }, 3, 4)).toEqual(["city", 4]);
    expect(pickAt(GUIDE, null, { lat: 5, lon: -100 }, null)).toBeNull();
  });
});

describe("a pick", () => {
  it("covers the provinces of its land and leads to the city that governs it", () => {
    expect(pickedProvinces(GUIDE, { kind: "realm", id: 1 })).toEqual([2, 1]);
    expect(pickedProvinces(GUIDE, { kind: "province", id: 4 })).toEqual([4]);
    expect(pickedProvinces(GUIDE, { kind: "city", id: 1 })).toEqual([]);
    expect(seatOf(GUIDE, { kind: "realm", id: 2 })?.id).toBe(4);
    expect(seatOf(GUIDE, { kind: "city", id: 2 })?.id).toBe(2);
  });

  it("ends when a new map no longer has it", () => {
    expect(hasPick(GUIDE, { kind: "realm", id: 2 })).toBe(true);
    expect(hasPick(GUIDE, { kind: "realm", id: 5 })).toBe(false);
  });

  it("identifies capital, seat, and ordinary cities", () => {
    const roleOf = (id: number) => {
      const target = GUIDE.cities.get(id);
      if (!target) throw new Error(`missing city ${id}`);
      return cityRoleIn(GUIDE, target);
    };
    expect(roleOf(1)).toBe("capital");
    expect(roleOf(3)).toBe("seat");
    expect(roleOf(2)).toBe("city");
    expect(roleOf(4)).toBe("capital");
    expect(roleOf(5)).toBe("seat");
  });

  it("frames cities, provinces, and realms, including across the date line", () => {
    expect(locatePick(GUIDE, { kind: "city", id: 2 })).toMatchObject({
      center_lat_deg: 5,
      center_lon_deg: 10.2,
    });
    const realmTarget = locatePick(GUIDE, { kind: "realm", id: 1 });
    expect(realmTarget).not.toBeNull();
    expect(realmTarget?.center_lat_deg).toBeCloseTo(5, 3);
    expect(realmTarget?.center_lon_deg).toBeCloseTo(20, 3);

    const wrappedMap: PoliticalMap = {
      revision: 1,
      kept: { provinces: [], realms: [], locked: [] },
      cities: [{ ...city(1, 1, 50), lat_deg: 10, lon_deg: 179 }],
      provinces: [province(1, 1, 1, 100)],
      realms: [realm(1, 1, null)],
      borders: [
        { provinces: [null, 1], line: new Float32Array([0, 175, 20, 175]) },
        { provinces: [1, null], line: new Float32Array([0, -175, 20, -175]) },
      ],
      routes: [],
    };
    const wrappedTarget = locatePick(createPoliticalGuide(wrappedMap), { kind: "realm", id: 1 });
    expect(wrappedTarget?.center_lat_deg).toBeCloseTo(10, 3);
    expect(Math.abs(wrappedTarget?.center_lon_deg ?? 0)).toBeCloseTo(180, 3);
    expect(wrappedTarget?.zoom).toBeGreaterThan(2);
  });
});
