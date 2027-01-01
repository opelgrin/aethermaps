import { describe, expect, it } from "vitest";

import type { PoliticalMap, RegionMeta, RegionRealmsView } from "../bridge";
import type { RegionMapView } from "../webgl/regionCamera";
import { layoutLabels, layoutScale } from "../webgl/mapLabels";
import { mapPointOnScreen } from "../webgl/regionCamera";
import { createPoliticalGuide } from "./realmSelection";
import {
  footprintAt,
  locateOnMap,
  pickOfPlace,
  placeOfPick,
  pointInFootprint,
  provinceFinder,
  regionalLayout,
  regionalNeighboursOf,
  regionalPlaces,
  settlementRole,
} from "./regionalPolitical";
import { frameCenter, RegionProjection } from "./regions";

const REGION: RegionMeta = {
  id: "region-1",
  name: "Test Valley",
  center_lat_deg: 28,
  center_lon_deg: 10,
  width_km: 100,
  height_km: 100,
  variation: 1,
  ruggedness: 1,
  detail: "standard",
  revision: 1,
  cell_m: 100,
  width: 1000,
  height: 1000,
  outdated: false,
};

const VIEW: RegionMapView = {
  region: REGION,
  camera: { eastKm: 0, northKm: 0, zoom: 1 },
  widthPx: 800,
  heightPx: 800,
};

describe("regionalPolitical", () => {
  it("labels villages under 250 population as Hamlets", () => {
    const base = {
      id: 1,
      lat_deg: 28,
      lon_deg: 10,
      name: "Brook",
      province: 1,
      site: "plain" as const,
      people_nearby: 500,
      is_port: false,
      is_fixed: false,
    };
    expect(settlementRole({ ...base, tier: "town", population: 2000 })).toBe("town");
    expect(settlementRole({ ...base, tier: "village", population: 400 })).toBe("village");
    expect(settlementRole({ ...base, tier: "village", population: 180 })).toBe("hamlet");
  });

  it("hit-tests the footprints that the map shows", () => {
    const squareFootprint = {
      area_km2: 16,
      cell_count: 1600,
      rings_m: [
        [
          [-2000, -2000],
          [2000, -2000],
          [2000, 2000],
          [-2000, 2000],
        ] as [number, number][],
      ],
    };
    expect(pointInFootprint(1500, 1500, squareFootprint)).toBe(true);
    expect(pointInFootprint(5000, 0, squareFootprint)).toBe(false);

    const realms: RegionRealmsView = {
      projected: {
        cities: [
          {
            city_id: 7,
            snapped_lat_deg: 28,
            snapped_lon_deg: 10,
            east_m: 0,
            north_m: 0,
            province: 1,
            footprint: squareFootprint,
          },
        ],
        borders: [],
        routes: [],
        province_names: [],
        realm_names: [],
      },
      settlements: [
        {
          id: 42,
          tier: "town",
          lat_deg: 28.2,
          lon_deg: 10.2,
          east_m: 20000,
          north_m: 20000,
          name: "Fordham",
          population: 4500,
          province: 1,
          site: "river_crossing",
          people_nearby: 50000,
          is_port: false,
          is_fixed: false,
          footprint: null,
        },
      ],
      routes: [],
      settings: { town_density: 1, village_density: 1, seed: 1 },
      outdated: false,
      revision: 1,
      has_generated: true,
      undo_depth: 0,
      redo_depth: 0,
    };

    // Clicking inside the city's multi-cell footprint (away from its symbol) selects the city.
    const inFootprintPx = mapPointOnScreen(VIEW, { eastKm: 1.6, northKm: 1.6 });
    expect(footprintAt(VIEW, realms, inFootprintPx)).toEqual({ kind: "city", id: 7 });
    // Far out, the map shows only its symbol.
    const far = { ...VIEW, widthPx: 40, heightPx: 40 };
    const sameFarPx = mapPointOnScreen(far, { eastKm: 1.6, northKm: 1.6 });
    expect(footprintAt(far, realms, sameFarPx)).toBeNull();
    const emptyPx = mapPointOnScreen(VIEW, { eastKm: -30, northKm: -30 });
    expect(footprintAt(VIEW, realms, emptyPx)).toBeNull();
  });

  it("tells world cities and regional settlements with the same number apart", () => {
    for (const pick of [
      { kind: "city", id: 7 },
      { kind: "settlement", id: 7 },
    ] as const) {
      const place = placeOfPick(pick);
      expect(place !== null && pickOfPlace(place)).toEqual(pick);
    }
    expect(placeOfPick({ kind: "city", id: 7 })).not.toBe(
      placeOfPick({ kind: "settlement", id: 7 }),
    );
  });
});

describe("land on a regional map", () => {
  /** Three provinces that meet in the middle: one in the west, and two in the east. */
  const PROJECTED: RegionRealmsView["projected"] = {
    cities: [],
    routes: [],
    borders: [
      { provinces: [1, 2], line_m: [[0, 0], [0, 50_000]] },
      { provinces: [2, 3], line_m: [[0, 0], [30_000, 8_000], [50_000, 0]] },
      { provinces: [3, 1], line_m: [[0, 0], [-20_000, -50_000]] },
    ],
    province_names: [],
    realm_names: [],
  };

  it("belongs to the province on that side of the closest border, corners included", () => {
    const at = provinceFinder(PROJECTED);
    const byEye = (eastKm: number, northKm: number) => {
      if (northKm > 0 && eastKm < 0) return 1;
      if (northKm <= 0 && eastKm < 0.4 * northKm) return 1;
      const northOfBorder =
        northKm > (eastKm < 30 ? (8 / 30) * eastKm : 8 - 0.4 * (eastKm - 30));
      return northOfBorder && eastKm > 0 ? 2 : 3;
    };
    for (let east = -49; east < 50; east += 3.7) {
      for (let north = -49; north < 50; north += 3.1) {
        expect(at({ eastKm: east, northKm: north }), `${east}/${north}`).toBe(byEye(east, north));
      }
    }
  });

  it("belongs to the only province of a map without borders, if there is one", () => {
    const anchor = { lat_deg: 28, lon_deg: 10, radius_km: 20 };
    const here = { eastKm: 3, northKm: 4 };
    expect(provinceFinder({ borders: [], province_names: [{ id: 5, anchor }] })(here)).toBe(5);
    expect(provinceFinder({ borders: [], province_names: [] })(here)).toBeNull();
  });

  it("comes into view as far as the map shows it", () => {
    const realms = { projected: PROJECTED, settlements: [] };
    const camera = locateOnMap(VIEW, realms, { kind: "province", id: 2 }, [2]);
    if (!camera) throw new Error("not on the map");
    const seen = { ...VIEW, camera };
    for (const [eastKm, northKm] of [[0, 0], [0, 50], [50, 0], [50, 50]] as const) {
      const { x, y } = mapPointOnScreen(seen, { eastKm, northKm });
      expect(Math.min(x, y)).toBeGreaterThanOrEqual(0);
      expect(Math.max(x, y)).toBeLessThanOrEqual(800);
    }
    expect(camera.zoom).toBeGreaterThan(1.2);
    expect(locateOnMap(VIEW, realms, { kind: "province", id: 9 }, [9])).toBeNull();
  });

  it("is linked by the routes of the region and the world, the closest first", () => {
    const city = (id: number, name: string) => ({
      id, name, lat_deg: 28, lon_deg: 10, population: 9000, trade_population: 0, province: 1, site: "plain" as const,
      people_nearby: 1, is_port: false, is_fixed: false, is_flooded: false,
    });
    const guide = createPoliticalGuide({
      revision: 1,
      cities: [city(1, "Varn"), city(2, "Faraway")],
      provinces: [],
      realms: [],
      borders: [],
      routes: [{ cities: [1, 2], way: "road", level: "common", days: 6, traffic: 1, line: [] }],
      kept: { provinces: [], realms: [], locked: [] },
    } as unknown as PoliticalMap);
    const realms = {
      settlements: [{ id: 2, name: "Brook", tier: "village", population: 100 }],
      routes: [
        {
          endpoints: [{ kind: "regional", id: 2 }, { kind: "world_city", id: 1 }],
          way: "road",
          level: "minor",
          days: 1,
        },
      ],
    } as unknown as RegionRealmsView;
    const named = (kind: "city" | "settlement", id: number) =>
      regionalNeighboursOf(realms, guide, { kind, id }).map((n) => [n.pick.kind, n.name, n.routeName]);
    expect(named("city", 1)).toEqual([
      ["settlement", "Brook", "track"],
      ["city", "Faraway", "road"],
    ]);
    expect(named("settlement", 2)).toEqual([["city", "Varn", "track"]]);
  });
});

describe("names on a regional map", () => {
  const measure = (text: string) => 0.55 * text.length;
  const ALL = { cities: true, labels: true };
  const projection = new RegionProjection(frameCenter(REGION));
  const settlementAt = (
    id: number,
    eastKm: number,
    northKm: number,
    population: number,
  ): RegionRealmsView["settlements"][number] => {
    const { lat, lon } = projection.toGlobe({ eastKm, northKm });
    return {
      id,
      tier: population >= 1000 ? "town" : "village",
      lat_deg: lat,
      lon_deg: lon,
      east_m: 1000 * eastKm,
      north_m: 1000 * northKm,
      name: `S${id}`,
      population,
      province: 1,
      site: "plain",
      people_nearby: 1,
      is_port: false,
      is_fixed: false,
      footprint: null,
    };
  };
  /** A town by each side of the map, and villages and hamlets all over it. */
  const SETTLEMENTS = [
    settlementAt(1, -49.5, 0, 5000),
    settlementAt(2, 49.5, 10, 4000),
    settlementAt(3, 10, 49.5, 3000),
    settlementAt(4, -10, -49.5, 2000),
    ...Array.from({ length: 81 }, (_, i) =>
      settlementAt(10 + i, -40 + 10 * (i % 9), -40 + 10 * Math.floor(i / 9), i % 2 ? 600 : 100),
    ),
  ];
  const WORLD: PoliticalMap = {
    revision: 1,
    cities: [],
    provinces: [],
    realms: [
      { id: 3, capital: 1, name: "Varn", overlord: null, color: 0, anchor: null },
    ],
    borders: [],
    routes: [],
    kept: { provinces: [], realms: [], locked: [] },
  };
  const realmAt = projection.toGlobe({ eastKm: 20, northKm: -20 });
  const PLACES = regionalPlaces(
    {
      projected: {
        cities: [],
        borders: [],
        routes: [],
        province_names: [],
        realm_names: [
          { id: 3, anchor: { lat_deg: realmAt.lat, lon_deg: realmAt.lon, radius_km: 30 } },
        ],
      },
      settlements: SETTLEMENTS,
    },
    WORLD,
  );
  const layoutAt = regionalLayout(REGION);
  const at = (kmPerPx: number, selected: `region:${number}` | null = null) => {
    const layout = layoutAt(layoutScale(kmPerPx));
    return { layout, ...layoutLabels(PLACES, layout, measure, ALL, selected) };
  };

  it.each([0.05, 0.12, 0.3, 0.8])("keep within the edges of the map at %d km/px", (kmPerPx) => {
    const { layout, labels } = at(kmPerPx);
    const reachPx = 50 / kmPerPx;
    expect(labels.some(({ style }) => style === "town")).toBe(true);
    for (const { at: place, text, sizePx, offset } of labels) {
      const px = layout.project(place);
      if (!px) throw new Error("out of sight");
      // The true scale has at least as much room as the one of the layout.
      const grown = layout.kmPerPx / kmPerPx;
      const halfWidth = 0.5 * sizePx * measure(text);
      expect(Math.abs(px.x * grown + offset.x) + halfWidth).toBeLessThanOrEqual(reachPx + 1e-6);
      expect(Math.abs(px.y * grown + offset.y) + 0.5 * sizePx).toBeLessThanOrEqual(reachPx + 1e-6);
    }
  });

  it("show towns first, then villages, then hamlets", () => {
    const styles = (kmPerPx: number) => new Set(at(kmPerPx).labels.map(({ style }) => style));
    expect(styles(1.1)).toEqual(new Set(["realm", "town"]));
    expect(styles(0.6)).toEqual(new Set(["realm", "town", "village"]));
    expect(styles(0.1)).toEqual(new Set(["realm", "town", "village", "hamlet"]));
  });

  it("always show the selected settlement", () => {
    expect(at(1.6).cities.some(({ place }) => place.id === "region:10")).toBe(false);
    const { cities, labels } = at(1.6, "region:10");
    expect(cities.filter(({ place }) => place.id === "region:10")).toHaveLength(1);
    expect(labels.filter(({ text }) => text === "S10")).toHaveLength(1);
  });
});
