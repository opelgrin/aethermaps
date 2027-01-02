import { describe, expect, it, vi } from "vitest";

import {
  BridgeError,
  DEFAULT_GLOBAL_EROSION_CONFIG,
  DEFAULT_PLANET_PARAMS,
  decodeDirtyPatchWire,
  decodeLayerWire,
  decodeLayoutPreviewWire,
  decodePlatePreviewWire,
  decodePoliticalMapWire,
  ERROR_CODES,
  errorText,
  hasErrorCode,
  HttpDevBridge,
  rasterAsFloat32,
  toBridgeError,
} from "./index";
import type {
  ErosionProgress,
  ErosionRunResult,
  NewWorldSpec,
  SimProgress,
  SimSummary,
  WorldMeta,
} from "./types";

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
      has_plates: false,
      min_elevation_m: -3000,
      max_elevation_m: 4500,
      land_fraction: 0.28,
      undo_depth: 0,
      redo_depth: 0,
      realms_undo_depth: 0,
      realms_redo_depth: 0,
      bookmarks: [],
      region: null,
      regions: [],
      realms: null,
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
        // `[width:u32, height:u32]` header + raster, as emitted by `WorldState::layer_wire_bytes`.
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
    expect(raster.bytes.byteOffset).toBe(8);
    expect(Array.from(rasterAsFloat32(raster.bytes))).toEqual(Array.from(rawElev));
  });

  it("posts terrain preview requests to /api/world/preview and decodes the binary frame", async () => {
    const rawElev = new Float32Array([-3200, -100, 120, 2400, -800, 0, 50, 900]);
    const fetchMock = vi.fn<typeof fetch>(async (input, init) => {
      expect(String(input)).toContain("/api/world/preview");
      expect(init?.method).toBe("POST");
      const body = JSON.parse(String(init?.body)) as { mode: string; custom?: { ocean_fraction: number } };
      expect(body.mode).toBe("procedural");
      expect(body.custom?.ocean_fraction).toBe(0.8);
      const frame = new Uint8Array(8 + rawElev.byteLength);
      const header = new DataView(frame.buffer);
      header.setUint32(0, 4, true);
      header.setUint32(4, 2, true);
      frame.set(new Uint8Array(rawElev.buffer), 8);
      return new Response(frame.buffer, {
        status: 200,
        headers: { "Content-Type": "application/octet-stream" },
      });
    });

    const bridge = new HttpDevBridge("http://127.0.0.1:41731/", fetchMock);
    const raster = await bridge.previewTerrain({
      mode: "procedural",
      name: "Preview",
      seed: 42,
      width: 4,
      height: 2,
      custom: {
        ocean_fraction: 0.8,
        fragmentation: 0.7,
        coastline_ruggedness: 0.5,
        mountain_height_m: 4500,
        mountain_coverage: 0.4,
        latitude_bias: 0.2,
        shelf_width: 0.6,
      },
    });
    expect([raster.width, raster.height]).toEqual([4, 2]);
    expect(Array.from(rasterAsFloat32(raster.bytes))).toEqual(Array.from(rawElev));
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

  it("splits a layout preview frame into its rasters", () => {
    const frame = new ArrayBuffer(8 + 7 * 2);
    const header = new DataView(frame);
    header.setUint32(0, 2, true);
    header.setUint32(4, 1, true);
    new Float32Array(frame, 8, 2).set([-4000, 250]);
    new Uint8Array(frame, 16).set([0, 3, 5, 6, 0, 2]);
    const layout = decodeLayoutPreviewWire(frame);
    expect([layout.width, layout.height]).toEqual([2, 1]);
    expect(Array.from(layout.elevation)).toEqual([-4000, 250]);
    expect(Array.from(layout.province)).toEqual([0, 3]);
    expect(Array.from(layout.plate)).toEqual([5, 6]);
    expect(Array.from(layout.boundary)).toEqual([0, 2]);
    expect(() => decodeLayoutPreviewWire(frame.slice(0, 20))).toThrow("length mismatch");
  });

  it("splits a political map frame into lines and what they belong to", () => {
    const info = {
      revision: 3,
      cities: [],
      provinces: [],
      realms: [],
      borders: [{ provinces: [1, null] }],
      routes: [{ cities: [1, 2], way: "road", level: "common" }],
    };
    const json = new TextEncoder().encode(JSON.stringify(info));
    const lines = [[10, 20, 11, 21], [5, 6, 7, 8, 9, 10]];
    const lineBytes = lines.reduce((sum, line) => sum + 4 + 4 * line.length, 0);
    const frame = new ArrayBuffer(8 + lineBytes + json.length);
    const view = new DataView(frame);
    view.setUint32(0, lineBytes, true);
    view.setUint32(4, json.length, true);
    let at = 8;
    for (const line of lines) {
      view.setUint32(at, line.length / 2, true);
      line.forEach((value, i) => view.setFloat32(at + 4 + 4 * i, value, true));
      at += 4 + 4 * line.length;
    }
    new Uint8Array(frame, at).set(json);

    const map = decodePoliticalMapWire(frame);
    expect(map.revision).toBe(3);
    expect(map.borders[0]).toEqual({ provinces: [1, null], line: new Float32Array([10, 20, 11, 21]) });
    expect(map.borders[0]?.line.buffer).toBe(frame);
    expect(Array.from(map.routes[0]?.line ?? [])).toEqual([5, 6, 7, 8, 9, 10]);
    expect(map.routes[0]?.line.buffer).toBe(frame);
    expect(() => decodePoliticalMapWire(frame.slice(0, -1))).toThrow(/length mismatch/);
    expect(() => decodePoliticalMapWire(new ArrayBuffer(4))).toThrow(/too small/);

    const buildFrame = (rawJson: Uint8Array, packedLines: number[][]) => {
      const len = packedLines.reduce((sum, line) => sum + 4 + 4 * line.length, 0);
      const buf = new ArrayBuffer(8 + len + rawJson.length);
      const dv = new DataView(buf);
      dv.setUint32(0, len, true);
      dv.setUint32(4, rawJson.length, true);
      let pos = 8;
      for (const line of packedLines) {
        dv.setUint32(pos, line.length / 2, true);
        line.forEach((value, i) => dv.setFloat32(pos + 4 + 4 * i, value, true));
        pos += 4 + 4 * line.length;
      }
      new Uint8Array(buf, pos).set(rawJson);
      return buf;
    };
    expect(() => decodePoliticalMapWire(buildFrame(json, [[10, 20, 11, 21]]))).toThrow(/too few lines/);
    expect(() => decodePoliticalMapWire(buildFrame(new TextEncoder().encode("{bad"), []))).toThrow();
  });

  it("splits a plate preview frame into rasters, boundaries, and plates", () => {
    const info = new TextEncoder().encode(
      JSON.stringify({ plates: [{ id: 3 }], sea_level_crust_km: 31.5, sculpted: true }),
    );
    const frame = new ArrayBuffer(16 + 8 + 24 + 2 + 3 + info.length);
    new Uint32Array(frame, 0, 4).set([2, 1, 1, info.length]);
    new Float32Array(frame, 16, 8).set([-4000, 250, 10, 170, 11, -170, 4.5, 1]);
    new Uint8Array(frame, 48).set([3, 0, 5, 3, 0, ...info]);
    const preview = decodePlatePreviewWire(frame);
    expect([preview.width, preview.height]).toEqual([2, 1]);
    expect(Array.from(rasterAsFloat32(preview.elevation))).toEqual([-4000, 250]);
    expect(Array.from(preview.segments)).toEqual([10, 170, 11, -170, 4.5, 1]);
    expect(Array.from(preview.plate)).toEqual([3, 0]);
    expect(Array.from(preview.segmentClasses)).toEqual([5, 3, 0]);
    expect(preview.plates[0]?.id).toBe(3);
    expect([preview.sea_level_crust_km, preview.sculpted]).toEqual([31.5, true]);
    expect(() => decodePlatePreviewWire(frame.slice(0, 60))).toThrow("length mismatch");
  });

  it("reports world creation progress across split chunks and rejects when cancelled", async () => {
    const step = (fraction: number) => ({
      stage: "mountains",
      stage_label: "Raising and wearing down mountains",
      step: 2,
      steps: 3,
      fraction,
      message: "12 of 30 million years",
    });
    const respond = (last: object) => {
      const text = [
        { type: "progress", progress: step(0.2) },
        { type: "progress", progress: step(0.4) },
        last,
      ]
        .map((line) => JSON.stringify(line))
        .join("\n");
      const bytes = new TextEncoder().encode(text);
      // Network chunks do not respect line ends.
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          for (let i = 0; i < bytes.length; i += 50) controller.enqueue(bytes.slice(i, i + 50));
          controller.close();
        },
      });
      return new HttpDevBridge(
        "http://127.0.0.1:41731",
        vi.fn<typeof fetch>(async () => new Response(body, { status: 200 })),
      );
    };
    const spec: NewWorldSpec = { mode: "blank_ocean", name: "Sea", width: 1024, height: 512 };

    const seen: number[] = [];
    const meta = await respond({ type: "complete", meta: { name: "Sea" } }).createWorld(spec, (p) =>
      seen.push(p.fraction),
    );
    expect(meta.name).toBe("Sea");
    expect(seen).toEqual([0.2, 0.4]);

    const err = await respond({ type: "error", code: "cancelled", error: "cancelled" })
      .createWorld(spec, () => {})
      .catch((e: unknown) => e);
    expect(hasErrorCode(err, ERROR_CODES.cancelled)).toBe(true);
  });

  it("throws BridgeError with the backend code and message for HTTP failures", async () => {
    const fetchMock = vi.fn<typeof fetch>(async () => {
      return new Response(
        JSON.stringify({
          error: "climate simulation has not been run yet",
          code: "simulation_required",
        }),
        { status: 409, headers: { "Content-Type": "application/json" } },
      );
    });

    const bridge = new HttpDevBridge("http://127.0.0.1:41731", fetchMock);
    const err = await bridge.fetchLayerBinary("biome").catch((e: unknown) => e);
    expect(err).toBeInstanceOf(BridgeError);
    expect((err as BridgeError).code).toBe(ERROR_CODES.simulationRequired);
    expect((err as BridgeError).message).toBe("climate simulation has not been run yet");
  });

  it("falls back to the unknown code when the error body is not typed JSON", async () => {
    const plain = new HttpDevBridge(
      "http://127.0.0.1:41731",
      vi.fn<typeof fetch>(async () => new Response("boom", { status: 502, statusText: "Bad Gateway" })),
    );
    const err = await plain.getWorldMeta().catch((e: unknown) => e);
    expect(err).toBeInstanceOf(BridgeError);
    expect((err as BridgeError).code).toBe(ERROR_CODES.unknown);
    expect((err as BridgeError).message).toBe("502 Bad Gateway");

    const legacy = new HttpDevBridge(
      "http://127.0.0.1:41731",
      vi.fn<typeof fetch>(async () => new Response(JSON.stringify({ error: "old server" }), { status: 400 })),
    );
    const legacyErr = await legacy.getWorldMeta().catch((e: unknown) => e);
    expect((legacyErr as BridgeError).code).toBe(ERROR_CODES.unknown);
    expect((legacyErr as BridgeError).message).toBe("old server");
  });

  it("surfaces a coded error line on the simulation stream, after progress events", async () => {
    const ndjson = [
      JSON.stringify({
        type: "progress",
        progress: { stage: "OceanGyresAndSst", stage_label: "x", fraction: 0.1, message: "m" },
      }),
      JSON.stringify({ type: "error", code: "cancelled", error: "simulation cancelled" }),
    ].join("\n");
    const fetchMock = vi.fn<typeof fetch>(
      async () =>
        new Response(ndjson, { status: 200, headers: { "Content-Type": "application/x-ndjson" } }),
    );

    const bridge = new HttpDevBridge("http://127.0.0.1:41731", fetchMock);
    const seen: SimProgress[] = [];
    const err = await bridge
      .runSimulation(DEFAULT_PLANET_PARAMS, (p) => seen.push(p))
      .catch((e: unknown) => e);

    expect(seen).toHaveLength(1);
    expect(err).toBeInstanceOf(BridgeError);
    expect((err as BridgeError).code).toBe(ERROR_CODES.cancelled);
    expect(hasErrorCode(err, ERROR_CODES.cancelled)).toBe(true);
    expect(errorText(err)).toBe("simulation cancelled");
  });

  it("treats a stream error line without a code as unknown, and a truncated stream as interrupted", async () => {
    const respond = (body: string) =>
      new HttpDevBridge(
        "http://127.0.0.1:41731",
        vi.fn<typeof fetch>(async () => new Response(body, { status: 200 })),
      );

    const uncoded = await respond(JSON.stringify({ type: "error", error: "legacy" }))
      .runSimulation(DEFAULT_PLANET_PARAMS, () => {})
      .catch((e: unknown) => e);
    expect((uncoded as BridgeError).code).toBe(ERROR_CODES.unknown);
    expect((uncoded as BridgeError).message).toBe("legacy");

    const truncated = await respond("")
      .runSimulation(DEFAULT_PLANET_PARAMS, () => {})
      .catch((e: unknown) => e);
    expect((truncated as BridgeError).code).toBe(ERROR_CODES.streamInterrupted);
  });

  it("does not infer the error kind from message wording", () => {
    // A message that merely mentions cancellation must not be classified as cancelled.
    expect(hasErrorCode(new Error("simulation cancelled"), ERROR_CODES.cancelled)).toBe(false);
    expect(hasErrorCode("simulation cancelled", ERROR_CODES.cancelled)).toBe(false);
    expect(hasErrorCode(new BridgeError("internal", "simulation cancelled"), ERROR_CODES.cancelled)).toBe(false);
  });

  it("normalizes Tauri-style { code, message } rejections into BridgeError", () => {
    const err = toBridgeError({ code: "cancelled", message: "simulation cancelled" });
    expect(err).toBeInstanceOf(BridgeError);
    expect(err.code).toBe(ERROR_CODES.cancelled);
    expect(err.editIndex).toBeUndefined();
    expect(toBridgeError({ code: "invalid_plates", message: "m", edit_index: 2 }).editIndex).toBe(2);
    expect(toBridgeError("plain string").message).toBe("plain string");
    expect(toBridgeError("plain string").code).toBe(ERROR_CODES.unknown);
    expect(toBridgeError(new Error("e")).message).toBe("e");
    const same = new BridgeError("x", "y");
    expect(toBridgeError(same)).toBe(same);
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

  it("streams NDJSON global erosion progress events and resolves ErosionRunResult", async () => {
    const result: ErosionRunResult = {
      meta: {
        name: "Cordillera",
        engine_id: "aether-2.5d",
        engine_version: "0.1.0",
        edit_width: 1024,
        edit_height: 512,
        sim_width: 180,
        sim_height: 90,
        params: DEFAULT_PLANET_PARAMS,
        has_simulation: true,
        simulation_stale: true,
        terrain_revision: 5,
        has_plates: false,
        min_elevation_m: -4000,
        max_elevation_m: 5800,
        land_fraction: 0.3,
        undo_depth: 1,
        redo_depth: 0,
        realms_undo_depth: 0,
        realms_redo_depth: 0,
        bookmarks: [],
        region: null,
      regions: [],
      realms: null,
      },
      summary: {
        iterations: 16,
        elapsed_ms: 210.4,
        mean_abs_delta_m: 52.3,
        max_incision_m: 1420.0,
        max_deposition_m: 380.0,
        used_simulated_weather: true,
      },
    };
    const p1: ErosionProgress = {
      iteration: 1,
      total_iterations: 16,
      fraction: 0.0625,
      message: "Eroding terrain (1/16)…",
    };
    const body = [
      JSON.stringify({ type: "progress", progress: p1 }),
      JSON.stringify({ type: "complete", result }),
    ].join("\n");

    const fetchMock = vi.fn<typeof fetch>(async (input, init) => {
      expect(String(input)).toContain("/api/world/erode");
      expect(init?.method).toBe("POST");
      return new Response(body, { status: 200 });
    });

    const seen: ErosionProgress[] = [];
    const bridge = new HttpDevBridge("http://127.0.0.1:41731", fetchMock);
    const out = await bridge.runGlobalErosion(DEFAULT_GLOBAL_EROSION_CONFIG, (p) => seen.push(p));
    expect(seen).toEqual([p1]);
    expect(out).toEqual(result);
  });
});
