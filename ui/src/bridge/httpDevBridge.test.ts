import { describe, expect, it, vi } from "vitest";

import { DEFAULT_PLANET_PARAMS, decodeDirtyPatchWire, decodeLayerWire, HttpDevBridge } from "./index";
import type { SimProgress, SimSummary, WorldMeta } from "./types";

describe("HttpDevBridge", () => {
  it("fetches WorldMeta and raw Float32Array binary layers", async () => {
    const mockMeta: WorldMeta = {
      name: "Cordillera",
      engine_id: "aether-2.5d",
      engine_version: "0.1.0",
      edit_width: 4,
      edit_height: 2,
      sim_width: 36,
      sim_height: 18,
      params: DEFAULT_PLANET_PARAMS,
      has_simulation: false,
      simulation_stale: true,
      terrain_revision: 1,
      min_elevation_m: -3000,
      max_elevation_m: 4500,
      land_fraction: 0.28,
      undo_depth: 0,
      redo_depth: 0,
      bookmarks: [],
    };

    const rawElev = new Float32Array([-1200, -50, 250, 3100, -500, 0, 120, 900]);
    const fetchMock = vi.fn<typeof fetch>(async (input) => {
      const url = String(input);
      if (url.endsWith("/api/world/meta")) {
        return new Response(JSON.stringify(mockMeta), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.endsWith("/api/world/layer/elevation")) {
        // `[width:u32, height:u32]` header + raster, as emitted by `LayerBinary::to_wire_bytes`.
        const frame = new Uint8Array(8 + rawElev.byteLength);
        const header = new DataView(frame.buffer);
        header.setUint32(0, 4, true);
        header.setUint32(4, 2, true);
        frame.set(new Uint8Array(rawElev.buffer), 8);
        return new Response(frame.buffer, {
          status: 200,
          headers: { "Content-Type": "application/octet-stream" },
        });
      }
      return new Response(JSON.stringify({ error: "not found" }), { status: 404 });
    });

    const bridge = new HttpDevBridge("http://127.0.0.1:41731/", fetchMock);
    const meta = await bridge.getWorldMeta();
    expect(meta.edit_width).toBe(4);
    expect(meta.name).toBe("Cordillera");

    const raster = await bridge.fetchLayerBinary("elevation");
    expect([raster.width, raster.height]).toEqual([4, 2]);
    expect(Array.from(new Float32Array(raster.buffer))).toEqual(Array.from(rawElev));
  });

  it("streams NDJSON simulation progress events and resolves SimSummary", async () => {
    const summary: SimSummary = {
      sim_width: 180,
      sim_height: 90,
      edit_width: 1024,
      edit_height: 512,
      elapsed_ms: 142.5,
      temp_mean_c: 15.4,
      global_mean_precip_mm_yr: 950.0,
      freshwater_lake_count: 18,
      endorheic_lake_count: 9,
      max_discharge_m3ps: 42000,
      koppen_class_count: 25,
      biome_class_count: 14,
    };

    const ndjson = [
      JSON.stringify({
        type: "progress",
        progress: {
          stage: "OceanGyresAndSst",
          stage_label: "Ocean gyres & SST",
          fraction: 0.2,
          message: "Solving gyres",
        },
      }),
      JSON.stringify({
        type: "progress",
        progress: {
          stage: "HydrologyAndBiomes",
          stage_label: "Hydrology, lakes & biomes",
          fraction: 1.0,
          message: "Simulation complete",
        },
      }),
      JSON.stringify({ type: "complete", summary }),
    ].join("\n");

    const fetchMock = vi.fn<typeof fetch>(async () => {
      return new Response(ndjson, {
        status: 200,
        headers: { "Content-Type": "application/x-ndjson" },
      });
    });

    const bridge = new HttpDevBridge("http://127.0.0.1:41731", fetchMock);
    const seen: SimProgress[] = [];
    const result = await bridge.runSimulation(DEFAULT_PLANET_PARAMS, (p) => seen.push(p));

    expect(seen).toHaveLength(2);
    expect(seen[0]?.stage).toBe("OceanGyresAndSst");
    expect(seen[1]?.fraction).toBe(1.0);
    expect(result.elapsed_ms).toBe(142.5);
    expect(result.koppen_class_count).toBe(25);
  });

  it("rejects layer frames whose header does not match the payload", () => {
    const frame = new ArrayBuffer(8 + 12);
    const header = new DataView(frame);
    header.setUint32(0, 4, true);
    header.setUint32(4, 2, true);
    expect(() => decodeLayerWire(frame)).toThrow("Layer byte length mismatch");
    expect(() => decodeLayerWire(new ArrayBuffer(4))).toThrow("too small");
  });

  it("propagates structured backend errors", async () => {
    const fetchMock = vi.fn<typeof fetch>(async () => {
      return new Response(JSON.stringify({ error: "climate simulation has not been run yet" }), {
        status: 409,
        headers: { "Content-Type": "application/json" },
      });
    });

    const bridge = new HttpDevBridge("http://127.0.0.1:41731", fetchMock);
    await expect(bridge.fetchLayerBinary("biome")).rejects.toThrow(
      "climate simulation has not been run yet",
    );
  });

  it("decodes binary DirtyPatch frames zero-copy", () => {
    const buf = new ArrayBuffer(28 + 2 * 2 * 4);
    const view = new DataView(buf);
    view.setUint32(0, 10, true); // x
    view.setUint32(4, 20, true); // y
    view.setUint32(8, 2, true); // width
    view.setUint32(12, 2, true); // height
    view.setUint32(16, 42, true); // revision low
    view.setUint32(20, 0, true); // revision high
    view.setUint32(24, 0b01, true); // canUndo=true, canRedo=false
    new Float32Array(buf, 28, 4).set([-100, 0, 250, 1500]);

    const patch = decodeDirtyPatchWire(buf);
    expect(patch.rect).toEqual({ x: 10, y: 20, width: 2, height: 2, terrain_revision: 42 });
    expect(patch.canUndo).toBe(true);
    expect(patch.canRedo).toBe(false);
    expect(Array.from(patch.elevation)).toEqual([-100, 0, 250, 1500]);
  });
});
