import { describe, expect, it } from "vitest";

import type { PoliticalMap, RouteLevel, RouteWay } from "../bridge";
import { KM_PER_DEG } from "../lib/globe";
import {
  buildPoliticalLines,
  buildRegionalLines,
  buildRegionalOutline,
  buildSelectionOutline,
  POLITICAL_LINE_STRIDE,
} from "./politicalLines";
import { dashLengthKm, LINE_KINDS, lineStyles, lineUniforms } from "./politicalLineStyles";

function routesOf(...lines: [RouteWay, RouteLevel, number[]][]) {
  const map: PoliticalMap = {
    revision: 1,
    kept: { provinces: [], realms: [], locked: [] },
    cities: [],
    provinces: [],
    realms: [],
    borders: [],
    routes: lines.map(([way, level, points]) => ({
      cities: [1, 2],
      way,
      level,
      days: 1,
      line: new Float32Array(points),
    })),
  };
  const { vertices, indices } = buildPoliticalLines(map).routes;
  const points = [];
  for (let i = 0; i < vertices.length; i += 2 * POLITICAL_LINE_STRIDE) {
    const [lon, lat, east, north, km, kind] = vertices.slice(i, i + POLITICAL_LINE_STRIDE);
    points.push({ lon, lat, east, north, km, kind } as Record<string, number>);
  }
  return { points, indices };
}

describe("buildPoliticalLines", () => {
  it("goes on across the date line instead of around the globe", () => {
    const { points } = routesOf(["boat", "common", [0, 179, 0, -179]]);
    expect(points.map((p) => p.lon)).toEqual([179, 181]);
    expect(points[1]?.km).toBeCloseTo(2 * KM_PER_DEG, 0);
  });

  it("splits long pieces and skips repeated points", () => {
    const { points, indices } = routesOf(["road", "common", [10, 0, 10, 0, 10, 9]]);
    const lons = points.map((p) => p.lon ?? NaN);
    expect(lons[0]).toBe(0);
    expect(lons.at(-1)).toBe(9);
    expect(lons.length).toBeGreaterThan(2);
    for (let i = 1; i < lons.length; i++) {
      expect(lons[i] ?? 0).toBeGreaterThan(lons[i - 1] ?? 0);
      expect((lons[i] ?? 0) - (lons[i - 1] ?? 0)).toBeLessThan(9);
    }
    expect(indices).toHaveLength((points.length - 1) * 6);
    for (const p of points) expect([p.east, p.north].every(Number.isFinite)).toBe(true);
  });

  it("leaves out lines without length and joins the rest", () => {
    const { points, indices } = routesOf(
      ["road", "common", [5, 5, 5, 5]],
      ["road", "common", [0, 0, 1, 0]],
    );
    expect(points).toHaveLength(2);
    expect(Math.max(...indices)).toBe(3);
  });

  it("draws strong lines after weak ones", () => {
    const { points } = routesOf(
      ["road", "main", [0, 0, 1, 0]],
      ["boat", "common", [0, 0, 1, 1]],
    );
    expect(points.map((p) => LINE_KINDS[p.kind ?? -1])).toEqual([
      "sea",
      "sea",
      "main_road",
      "main_road",
    ]);
  });

  it("deduplicates identical segments keeping the highest level", () => {
    const { points } = routesOf(
      ["road", "main", [0, 0, 1, 0]],
      ["road", "minor", [0, 0, 1, 0]],
    );
    expect(points.map((p) => LINE_KINDS[p.kind ?? -1])).toEqual(["main_road", "main_road"]);
  });

  it("closes loops without a gap", () => {
    const { points } = routesOf(["road", "common", [0, 0, 0, 1, 1, 1, 0, 0]]);
    const [first, last] = [points[0], points.at(-1)];
    expect([last?.east, last?.north]).toEqual([first?.east, first?.north]);
  });

  it("keeps polar segments finite without NaN or Inf", () => {
    const { points, indices } = routesOf(["road", "common", [90, 0, 89, 90, -90, -180]]);
    expect(indices.length).toBeGreaterThan(0);
    for (const p of points) {
      expect(Object.values(p).every(Number.isFinite)).toBe(true);
    }
  });

  it("orders borders from province to realm to sovereign", () => {
    const province = (id: number, realm: number | null) => ({
      id,
      capital: id,
      name: `P${id}`,
      realm,
      area_km2: 1,
      population: 1,
      anchor: null,
    });
    const realm = (id: number, overlord: number | null) => ({
      id,
      capital: id,
      name: `R${id}`,
      overlord,
      color: id,
      anchor: null,
    });
    const map: PoliticalMap = {
      revision: 1,
      kept: { provinces: [], realms: [], locked: [] },
      cities: [],
      provinces: [province(1, 1), province(2, 1), province(3, 2), province(4, 3)],
      realms: [realm(1, null), realm(2, 1), realm(3, null)],
      routes: [],
      borders: [
        { provinces: [1, 4], line: new Float32Array([0, 0, 1, 0]) },
        { provinces: [1, 2], line: new Float32Array([0, 1, 1, 1]) },
        { provinces: [1, 3], line: new Float32Array([0, 2, 1, 2]) },
      ],
    };
    const { vertices } = buildPoliticalLines(map).borders;
    const kinds: string[] = [];
    for (let i = 0; i < vertices.length; i += 2 * POLITICAL_LINE_STRIDE) {
      kinds.push(LINE_KINDS[vertices[i + 5] ?? -1] ?? "");
    }
    expect(kinds).toEqual(["province", "province", "realm", "realm", "sovereign", "sovereign"]);
  });
});

describe("buildRegionalLines", () => {
  const land = (id: number, realm: number | null) => ({
    id,
    capital: id,
    name: `Province${id}`,
    realm,
    area_km2: 1,
    population: 1,
    anchor: null,
  });
  const world: PoliticalMap = {
    revision: 1,
    kept: { provinces: [], realms: [], locked: [] },
    cities: [],
    provinces: [land(1, 1), land(2, 1), land(3, 2)],
    realms: [1, 2].map((id) => ({
      id,
      capital: id,
      name: `Realm${id}`,
      overlord: null,
      color: id,
      anchor: null,
    })),
    borders: [],
    routes: [],
  };
  const line_m: [number, number][] = [
    [0, 0],
    [3000, 4000],
    [3000, 4000],
    [3000, 9000],
  ];
  const border = (left: number, right: number) => ({
    provinces: [left, right] as [number, number],
    line_m,
  });
  const none = { kind: "regional" as const, id: 1 };
  const line2_m: [number, number][] = [
    [0, 0],
    [4000, 0],
  ];
  const line3_m: [number, number][] = [
    [0, 0],
    [0, 4000],
  ];
  const { borders, routes } = buildRegionalLines(
    {
      projected: {
        cities: [],
        borders: [border(2, 3), border(1, 2)],
        routes: [{ cities: [1, 2], way: "road", level: "main", days: 1, traffic: 1, line_m }],
        province_names: [],
        realm_names: [],
      },
      routes: [
        { endpoints: [none, none], way: "road", level: "common", days: 1, traffic: 1, line_m: line2_m },
        { endpoints: [none, none], way: "road", level: "minor", days: 1, traffic: 1, line_m: line3_m },
      ],
    },
    world,
  );
  const at = ({ vertices }: typeof borders, field: number) =>
    Array.from(
      { length: vertices.length / POLITICAL_LINE_STRIDE / 2 },
      (_, i) => vertices[2 * i * POLITICAL_LINE_STRIDE + field] ?? NaN,
    );

  it("draws lines in kilometres, without repeated points", () => {
    expect(at(borders, 0).slice(0, 3)).toEqual([0, 3, 3]);
    expect(at(borders, 1).slice(0, 3)).toEqual([0, 4, 9]);
    expect(at(borders, 4).slice(0, 3)).toEqual([0, 5, 10]);
  });

  it("gives borders and routes the same looks as on the map of the world", () => {
    const kinds = (mesh: typeof borders) => [...new Set(at(mesh, 5).map((id) => LINE_KINDS[id]))];
    expect(kinds(borders)).toEqual(["province", "sovereign"]);
    expect(kinds(routes)).toEqual(["track", "road", "main_road"]);
  });
});

describe("buildSelectionOutline", () => {
  const borders: [number | null, number | null, number][] = [
    [1, 2, 0],
    [2, 3, 10],
    [3, null, 20],
  ];
  const map: PoliticalMap = {
    revision: 1,
    kept: { provinces: [], realms: [], locked: [] },
    cities: [],
    provinces: [],
    realms: [],
    routes: [],
    borders: borders.map(([left, right, lon]) => ({
      provinces: [left, right],
      line: new Float32Array([0, lon, 1, lon]),
    })),
  };
  const outlineLons = (...provinces: number[]) => {
    const { vertices } = buildSelectionOutline(map, provinces);
    const lons = new Set<number>();
    for (let i = 0; i < vertices.length; i += POLITICAL_LINE_STRIDE) lons.add(vertices[i] ?? NaN);
    return [...lons].sort((a, b) => a - b);
  };

  it("goes around provinces together, not between them", () => {
    expect(outlineLons(2)).toEqual([0, 10]);
    expect(outlineLons(2, 3)).toEqual([0, 20]);
    expect(outlineLons(1, 2, 3)).toEqual([20]);
  });

  it("builds open regional outlines excluding shared interior borders", () => {
    const projectedBorders = [
      { provinces: [1, 2] as [number, number], line_m: [[0, 0], [5000, 0]] as [number, number][] },
      { provinces: [2, 3] as [number, number], line_m: [[5000, 0], [10000, 0]] as [number, number][] },
      { provinces: [3, null] as [number, number | null], line_m: [[10000, 0], [15000, 0]] as [number, number][] },
    ];
    const { vertices } = buildRegionalOutline({ borders: projectedBorders }, [2, 3]);
    const segments = new Set<string>();
    for (let i = 0; i < vertices.length; i += 4 * POLITICAL_LINE_STRIDE) {
      const a = vertices[i] ?? NaN;
      const b = vertices[i + 2 * POLITICAL_LINE_STRIDE] ?? NaN;
      segments.add(`${a}..${b}`);
    }
    expect([...segments].sort()).toEqual(["0..5", "10..15"]);
  });
});

describe("line styles", () => {
  it("makes realms stand out and provinces recede on a map of the world", () => {
    const [far, near] = [lineStyles(38), lineStyles(3)];
    expect(far.sovereign.alpha).toBeGreaterThan(far.realm.alpha);
    expect(far.realm.alpha).toBeGreaterThan(far.province.alpha);
    for (const kind of LINE_KINDS) {
      // Only regional maps come close enough for minor routes.
      if (kind === "track" || kind === "sea_minor" || kind === "river_minor") continue;
      // What is selected stands out from any distance.
      const isSelection = kind === "selection" || kind === "selection_halo";
      expect(near[kind].alpha - far[kind].alpha > 0).toBe(!isSelection);
      expect(near[kind].widthPx).toBeGreaterThan(far[kind].widthPx);
    }
  });

  it("adds tracks and wider lines on closer maps", () => {
    const [country, town] = [lineStyles(2), lineStyles(0.1)];
    expect(country.track.alpha).toBe(0);
    expect(town.track.alpha).toBeGreaterThan(country.track.alpha);
    for (const kind of LINE_KINDS) expect(town[kind].widthPx).toBeGreaterThan(country[kind].widthPx);
    // Roads that matter more are wider, on every map.
    for (const { main_road, road, track } of [country, town]) {
      const widths = [main_road, road, track].map(({ widthPx }) => widthPx);
      expect(widths).toEqual([...widths].sort((a, b) => b - a));
    }
  });

  it("keeps dashes in place through small steps of the zoom", () => {
    expect(dashLengthKm(9, 12)).toBe(dashLengthKm(9, 13));
    expect(dashLengthKm(9, 20)).toBe(2 * dashLengthKm(9, 10));
    expect(dashLengthKm(0, 10)).toBe(0);
  });

  it("widens lines on dense displays", () => {
    const [plain, dense] = [lineUniforms(5, 1), lineUniforms(5, 2)];
    expect(dense.lines.shapes[0]).toBeCloseTo(2 * (plain.lines.shapes[0] ?? 0));
    expect(plain.lines.colors).toHaveLength(4 * LINE_KINDS.length);
  });

  it("sets routes apart from ground of any colour, and borders from nothing", () => {
    const edgeAt = (kmPerPx: number, kind: (typeof LINE_KINDS)[number]) => {
      const { lines, edges } = lineUniforms(kmPerPx, 1);
      const i = LINE_KINDS.indexOf(kind);
      const beyondPx = (edges.shapes[2 * i] ?? 0) - (lines.shapes[2 * i] ?? 0);
      return { alpha: edges.colors[4 * i + 3] ?? NaN, beyondPx };
    };
    for (const kind of ["sea", "sea_main", "road", "main_road"] as const) {
      for (const kmPerPx of [4, 1, 0.3]) {
        expect(edgeAt(kmPerPx, kind).alpha).toBeGreaterThan(0);
        expect(edgeAt(kmPerPx, kind).beyondPx).toBeGreaterThan(0);
      }
    }
    expect(edgeAt(0.4, "sovereign").alpha).toBe(0);
  });
});
