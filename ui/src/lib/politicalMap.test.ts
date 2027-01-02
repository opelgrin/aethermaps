import { describe, expect, it } from "vitest";

import type { Border, City, PoliticalMap, Province, Realm } from "../bridge";
import { REALM_CLASS_COLORS } from "./palette.generated";
import { borderRank, createPlaceNamer, indexPoliticalMap, provinceAt, realmRgb } from "./politicalMap";

const province = (id: number, realm: number | null): Province => ({
  id,
  capital: id,
  name: `P${id}`,
  realm,
  area_km2: 1,
  population: 1,
  anchor: null,
});
const realm = (id: number, overlord: number | null): Realm => ({
  id,
  capital: id,
  name: `R${id}`,
  overlord,
  color: 0,
  anchor: null,
});
const border = (left: number | null, right: number | null, ...points: number[]): Border => ({
  provinces: [left, right],
  line: new Float32Array(points),
});

/** Province 1 is a square across the date line, split from 2 by the parallel of 10°. */
const MAP: PoliticalMap = {
  revision: 1,
  cities: [] as City[],
  provinces: [province(1, 1), province(2, 2), province(3, 3), province(4, null)],
  realms: [realm(1, null), realm(2, 1), realm(3, null)],
  borders: [
    // Counter-clockwise around both, so that they lie to the left.
    border(1, null, 10, 170, 0, 170, 0, -170, 10, -170),
    border(2, null, 10, -170, 20, -170, 20, 170, 10, 170),
    border(2, 1, 10, 170, 10, -170),
  ],
  routes: [],
  kept: { provinces: [], realms: [], locked: [] },
};

describe("realmRgb", () => {
  it("gives vassals a distinct tint from sovereigns, wraps safely, and avoids sea/unclaimed colours", () => {
    const reserved = new Set(REALM_CLASS_COLORS.slice(0, 2));
    const palette = new Set(REALM_CLASS_COLORS);
    for (let color = 0; color < REALM_CLASS_COLORS.length; color++) {
      const s = realmRgb({ color, overlord: null });
      const v = realmRgb({ color, overlord: 9 });
      expect(palette.has(s)).toBe(true);
      expect(palette.has(v)).toBe(true);
      expect(reserved.has(s)).toBe(false);
      expect(reserved.has(v)).toBe(false);
      expect(v).not.toBe(s);
    }
    // Sovereign colours cycle cleanly once the palette is exhausted.
    const count = (REALM_CLASS_COLORS.length - 2) / 2;
    expect(realmRgb({ color: count + 1, overlord: null })).toBe(realmRgb({ color: 1, overlord: null }));
    expect(realmRgb({ color: count + 1, overlord: 9 })).toBe(realmRgb({ color: 1, overlord: 9 }));
  });
});

describe("provinceAt", () => {
  it("finds provinces on both sides of the date line and none outside", () => {
    expect(provinceAt(MAP, { lat: 5, lon: 179 })).toBe(1);
    expect(provinceAt(MAP, { lat: 5, lon: -171 })).toBe(1);
    expect(provinceAt(MAP, { lat: 15, lon: 172 })).toBe(2);
    expect(provinceAt(MAP, { lat: 15, lon: -179 })).toBe(2);
    for (const lon of [169, -169, 0]) {
      expect(provinceAt(MAP, { lat: 5, lon })).toBeNull();
    }
  });

  it("uses the closest border to the north or south where none crosses the parallel", () => {
    expect(provinceAt(MAP, { lat: 60, lon: 175 })).toBeNull();
    expect(provinceAt(MAP, { lat: -60, lon: -175 })).toBeNull();
    // A single border all around the globe parts the north from the south.
    const belt = border(3, 4, 0, -180, 0, -90, 0, 0, 0, 90, 0, 180);
    const halves = { ...MAP, borders: [belt] };
    expect(provinceAt(halves, { lat: 30, lon: 45 })).toBe(3);
    expect(provinceAt(halves, { lat: -30, lon: -100 })).toBe(4);
  });

  it("names places by realm and province", () => {
    const nameAt = createPlaceNamer(MAP);
    expect(nameAt({ lat: 5, lon: 179 })).toBe("R1 · P1 province");
    expect(nameAt({ lat: 5, lon: 0 })).toBeNull();
  });

  it("handles empty borders and polar latitudes safely", () => {
    const empty = { ...MAP, borders: [] };
    expect(provinceAt(empty, { lat: 0, lon: 0 })).toBeNull();
    expect(provinceAt(empty, { lat: 90, lon: 0 })).toBeNull();
    expect(provinceAt(empty, { lat: -90, lon: 0 })).toBeNull();
    expect(provinceAt(MAP, { lat: 90, lon: 175 })).toBeNull();
    expect(provinceAt(MAP, { lat: -90, lon: -175 })).toBeNull();
  });
});

describe("borderRank", () => {
  it("tells provinces, vassals, and sovereign realms apart", () => {
    const index = indexPoliticalMap(MAP);
    const rank = (left: number | null, right: number | null) =>
      borderRank(border(left, right), index);
    expect(rank(1, 1)).toBe("province");
    expect(rank(1, 2)).toBe("realm");
    expect(rank(1, 3)).toBe("sovereign");
    expect(rank(1, 4)).toBe("sovereign");
    expect(rank(4, null)).toBe("province");
  });

  it("does not hang on overlords that form a circle", () => {
    const index = indexPoliticalMap({ ...MAP, realms: [realm(1, 2), realm(2, 1)] });
    expect([1, 2]).toContain(index.sovereignOf(1));
  });
});
