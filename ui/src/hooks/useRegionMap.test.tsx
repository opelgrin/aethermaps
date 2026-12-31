import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { EngineBridge, LayerRaster, RegionMeta } from "../bridge";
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
  onRender: (map: RegionMap) => void;
}

function Harness({ bridge, worldCount, region, onRender }: HarnessProps) {
  const map = useRegionMap({
    bridge,
    region,
    worldCount,
    worldLayer: "elevation",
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
    await act(async () => map.inspect({ lat: 10, lon: 20 }));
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
    await act(async () => map.inspect({ lat: 10, lon: 20 }));
    await show(1, null);
    await show(1, REGION);
    expect(map.pin).toEqual({ lat: 10, lon: 20 });
    expect(bridge.fetchRegionLayer).toHaveBeenCalledOnce();
  });
});
