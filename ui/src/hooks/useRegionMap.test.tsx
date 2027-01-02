import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { EngineBridge, LayerId, LayerRaster, PoliticalMap, RegionMeta } from "../bridge";
import { useRegionMap, type RegionMap } from "./useRegionMap";

const REGION = { id: "region-1", name: "Westmark", revision: 1, width: 2, height: 1 } as RegionMeta;

const raster = (mark: number): LayerRaster => ({
  bytes: new Uint8Array(8).fill(mark),
  width: 2,
  height: 1,
});

const noop = () => undefined;

interface HarnessProps {
  bridge: EngineBridge;
  worldCount: number;
  region: RegionMeta | null;
  worldLayer?: LayerId;
  worldRealmsRevision?: number;
  worldPolitical?: PoliticalMap;
  onRender: (map: RegionMap) => void;
}

function Harness({ onRender, worldLayer = "elevation", ...args }: HarnessProps) {
  const map = useRegionMap({
    ...args,
    worldLayer,
    onOpenInspector: noop,
    onError: noop,
  });
  useEffect(() => onRender(map));
  return null;
}

describe("useRegionMap", () => {
  let root: Root;
  let map: RegionMap;
  /** Marks everything that the engine sends, as if it came from this world. */
  let world: number;
  const bridge = {
    fetchRegionLayer: vi.fn(async () => raster(world)),
    fetchRegionCover: vi.fn(async () => raster(world)),
    fetchRegionRivers: vi.fn(async () => ({ counts: new Uint32Array(), points: new Float32Array() })),
    inspectRegionPoint: vi.fn(async () => ({ elevation_m: world })),
  };

  const show = (worldCount: number, region: RegionMeta | null) =>
    act(async () =>
      root.render(
        <Harness
          bridge={bridge as unknown as EngineBridge}
          worldCount={worldCount}
          region={region}
          onRender={(next) => {
            map = next;
          }}
        />,
      ),
    );

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.clearAllMocks();
    root = createRoot(document.createElement("div"));
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it("shows nothing of a region from another world, even with the same id and revision", async () => {
    world = 1;
    await show(1, REGION);
    await act(async () => map.clickMap({ lat: 10, lon: 20, isLand: true }, null));
    expect(map.surface?.elevation.bytes[0]).toBe(1);
    expect(map.report?.elevation_m).toBe(1);

    world = 2;
    await show(2, null);
    await show(2, REGION);
    expect(map.surface?.elevation.bytes[0]).toBe(2);
    expect(map.raster?.bytes[0]).toBe(2);
    expect(map.pin).toBeNull();
    expect(map.report).toBeNull();
  });

  it("keeps what it holds of a region while the world is shown", async () => {
    world = 1;
    await show(1, REGION);
    await act(async () => map.clickMap({ lat: 10, lon: 20, isLand: true }, null));
    await show(1, null);
    await show(1, REGION);
    expect(map.pin).toEqual({ lat: 10, lon: 20 });
    expect(bridge.fetchRegionLayer).toHaveBeenCalledOnce();
  });

  describe("with realms", () => {
    const village = { id: 4, name: "Brook", lat_deg: 1, lon_deg: 2, east_m: 1, north_m: 1, footprint: null };
    let settlements = [village];
    const realmsBridge = {
      ...bridge,
      fetchRegionRealms: vi.fn(async () => ({
        projected: {
          cities: [],
          routes: [],
          borders: [],
          province_names: [{ id: 7, anchor: { lat_deg: 0, lon_deg: 0, radius_km: 1 } }],
          realm_names: [],
        },
        settlements,
        routes: [],
        undo_depth: 1,
        redo_depth: 0,
      })),
      undoRegionRealms: vi.fn(async () => ({})),
    };
    const political = {
      cities: [],
      provinces: [{ id: 7, name: "Somen", realm: 3, population: 1 }],
      realms: [{ id: 3, name: "Varn", overlord: null }],
      borders: [],
      routes: [],
    } as unknown as PoliticalMap;
    const showRealms = (layer: "realms" | "elevation", revision = 1) =>
      act(async () =>
        root.render(
          <Harness
            bridge={realmsBridge as unknown as EngineBridge}
            worldCount={1}
            region={{ ...REGION, center_lat_deg: 0, center_lon_deg: 0 }}
            worldLayer={layer}
            worldRealmsRevision={revision}
            worldPolitical={political}
            onRender={(next) => {
              map = next;
            }}
          />,
        ),
      );
    const click = (hit: Parameters<RegionMap["clickMap"]>[1] = null) =>
      act(async () => map.clickMap({ lat: 0, lon: 0, isLand: true }, hit));
    beforeEach(() => {
      world = 1;
      settlements = [village];
      realmsBridge.fetchRegionRealms.mockClear();
      realmsBridge.undoRegionRealms.mockClear();
    });

    it("picks realms, then their provinces, on political layers only", async () => {
      await showRealms("realms");
      await click();
      expect(map.selection).toEqual({ kind: "realm", id: 3 });
      await click();
      expect(map.selection).toEqual({ kind: "province", id: 7 });
      expect(map.selectedProvinces).toEqual([7]);
      expect(map.pin).toBeNull();
    });

    it("inspects cells elsewhere, but still picks settlements", async () => {
      await showRealms("elevation");
      await click();
      expect(map.selection).toBeNull();
      expect(map.pin).toEqual({ lat: 0, lon: 0 });
      await click({ kind: "settlement", id: 4 });
      expect(map.selection).toEqual({ kind: "settlement", id: 4 });
      expect(map.pin).toBeNull();
      expect(bridge.inspectRegionPoint).toHaveBeenLastCalledWith(1, 2);
    });

    it("steps back from the tool, the selection, and then editing", async () => {
      await showRealms("elevation");
      await click({ kind: "settlement", id: 4 });
      await act(async () => map.enterEditRealms());
      expect(map.selection).toEqual({ kind: "settlement", id: 4 });
      await act(async () => map.setTool("move"));
      await act(async () => void map.escape());
      expect([map.tool, map.selection?.id, map.editingRealms]).toEqual(["inspect", 4, true]);
      await act(async () => void map.escape());
      expect([map.selection, map.editingRealms]).toEqual([null, true]);
      await act(async () => void map.escape());
      expect(map.editingRealms).toBe(false);
      expect(map.escape()).toBe(false);
    });

    it("undoes only while editing, and lets go of what an edit removed", async () => {
      await showRealms("elevation");
      await click({ kind: "settlement", id: 4 });
      expect(map.history.canUndo).toBe(false);
      await act(async () => map.history.undo());
      expect(realmsBridge.undoRegionRealms).not.toHaveBeenCalled();
      await act(async () => map.enterEditRealms());
      expect(map.history.canUndo).toBe(true);
      await act(async () => map.history.undo());
      expect(realmsBridge.undoRegionRealms).toHaveBeenCalledOnce();
      settlements = [];
      await showRealms("elevation", 2);
      expect(map.selection).toBeNull();
    });
  });
});
