import { act, createRef, useEffect } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { BridgeError, DEFAULT_GLOBAL_EROSION_CONFIG, DEFAULT_PLANET_PARAMS } from "../bridge";
import type {
  EngineBridge,
  ErosionRunResult,
  LayerRaster,
  NewWorldSpec,
  SimSummary,
  WorldMeta,
} from "../bridge";
import type { WebGLMapCanvasHandle } from "../components/WebGLMapCanvas";
import { DEFAULT_BRUSH_SETTINGS } from "../lib/hotkeys";
import { useWorldSession } from "./useWorldSession";

type Session = ReturnType<typeof useWorldSession>;

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: Error) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (err: Error) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const META: WorldMeta = {
  name: "Cordillera",
  engine_id: "aether-2.5d",
  engine_version: "0.1.0",
  edit_width: 2,
  edit_height: 1,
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
  bookmarks: [],
};

const RASTER: LayerRaster = { bytes: new Uint8Array(8), width: 2, height: 1 };

/** Only the bridge methods these flows reach; engine runs and param syncs stay under test control. */
function createBridge() {
  return {
    getWorldMeta: vi.fn(() => Promise.resolve(META)),
    fetchLayerBinary: vi.fn(() => Promise.resolve(RASTER)),
    fetchRiverNetwork: vi.fn(() =>
      Promise.resolve({ min_discharge_m3ps: 0, max_discharge_m3ps: 0, polylines: [] }),
    ),
    createWorld: vi.fn(() => Promise.resolve({ ...META, name: "Replacement" })),
    rebuildPlates: vi.fn(() => deferred<WorldMeta>().promise),
    cancelCreateWorld: vi.fn(() => Promise.resolve()),
    confirmDiscardChanges: vi.fn(() => Promise.resolve(true)),
    setPlanetParams: vi.fn<EngineBridge["setPlanetParams"]>(() => Promise.resolve(META)),
    runSimulation: vi.fn(() => deferred<SimSummary>().promise),
    runGlobalErosion: vi.fn(() => deferred<ErosionRunResult>().promise),
  };
}

const canvasHandleRef = createRef<WebGLMapCanvasHandle>();
const noop = () => undefined;

function Harness({ bridge, onRender }: { bridge: EngineBridge; onRender: (s: Session) => void }) {
  const session = useWorldSession({
    bridge,
    runtimeMode: "http-dev",
    canvasHandleRef,
    activeTool: "inspect",
    brushSettings: DEFAULT_BRUSH_SETTINGS,
    onOpenInspector: noop,
    onCloseInspector: noop,
    onShowToast: noop,
  });
  useEffect(() => onRender(session));
  return null;
}

describe("useWorldSession engine runs with a pending parameter edit", () => {
  let bridge: ReturnType<typeof createBridge>;
  let root: Root;
  let session: Session;

  const editParam = () => session.updateParam("axial_tilt_deg", 30);
  const simulate = () => session.handleSimulate();
  const erode = () => session.handleRunGlobalErosion(DEFAULT_GLOBAL_EROSION_CONFIG);
  const createWorld = (autoSimulate: boolean) =>
    session.handleCreateWorld({} as NewWorldSpec, { autoSimulate });
  const runCount = () =>
    bridge.runSimulation.mock.calls.length + bridge.runGlobalErosion.mock.calls.length;

  beforeEach(async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    bridge = createBridge();
    root = createRoot(document.createElement("div"));
    await act(async () => {
      root.render(
        <Harness
          bridge={bridge as unknown as EngineBridge}
          onRender={(next) => {
            session = next;
          }}
        />,
      );
    });
    expect(session.meta).not.toBeNull();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it.each([
    ["simulate, simulate", simulate, simulate],
    ["erode, erode", erode, erode],
    ["simulate, erode", simulate, erode],
    ["erode, simulate", erode, simulate],
  ])("starts one run when triggered twice during the flush: %s", async (_name, first, second) => {
    const flush = deferred<WorldMeta>();
    bridge.setPlanetParams.mockReturnValueOnce(flush.promise);
    await act(async () => {
      editParam();
      void first();
      void second();
    });
    expect(bridge.setPlanetParams).toHaveBeenCalledTimes(1);

    await act(async () => flush.resolve(META));
    expect(runCount()).toBe(1);
  });

  it.each([
    ["simulate", simulate],
    ["erode", erode],
  ])("reports a rejected flush and accepts the next run: %s", async (_name, trigger) => {
    bridge.setPlanetParams.mockRejectedValueOnce(new Error("params rejected"));
    let escaped: unknown = null;
    await act(async () => {
      editParam();
      await trigger().catch((err: unknown) => {
        escaped = err;
      });
    });
    expect(escaped).toBeNull();
    expect(session.errorMessage).toBe("params rejected");
    expect(session.simRunning || session.eroding).toBe(false);
    expect(runCount()).toBe(0);

    await act(async () => void trigger());
    expect(runCount()).toBe(1);
  });

  it.each([
    ["simulate", simulate],
    ["erode", erode],
  ])("drops a run whose world is replaced during the flush: %s", async (_name, trigger) => {
    const flush = deferred<WorldMeta>();
    bridge.setPlanetParams.mockReturnValueOnce(flush.promise);
    await act(async () => {
      editParam();
      void trigger();
    });
    await act(async () => createWorld(false));
    expect(session.meta?.name).toBe("Replacement");

    await act(async () => flush.resolve(META));
    expect(runCount()).toBe(0);
    expect(session.simRunning || session.eroding).toBe(false);

    await act(async () => void trigger());
    expect(runCount()).toBe(1);
  });

  it("does not let a simulation supersede a running erosion pass", async () => {
    await act(async () => void erode());
    expect(session.eroding).toBe(true);
    await act(async () => void simulate());
    expect(bridge.runSimulation).not.toHaveBeenCalled();
  });

  it("still auto-simulates a new world created while the old one is eroding", async () => {
    await act(async () => void erode());
    await act(async () => createWorld(true));
    expect(bridge.runSimulation).toHaveBeenCalledTimes(1);
  });

  it("auto-simulates a new world once the old simulation has been stopped", async () => {
    const old = deferred<SimSummary>();
    bridge.runSimulation.mockReturnValueOnce(old.promise);
    await act(async () => void simulate());
    await act(async () => void createWorld(true));
    expect(session.meta?.name).toBe("Replacement");
    expect(bridge.runSimulation).toHaveBeenCalledTimes(1);

    await act(async () => old.reject(new BridgeError("cancelled", "superseded")));
    expect(bridge.runSimulation).toHaveBeenCalledTimes(2);
    expect(session.errorMessage).toBeNull();
  });

  it("keeps the open world and its simulation when world creation is cancelled", async () => {
    const old = deferred<SimSummary>();
    bridge.runSimulation.mockReturnValueOnce(old.promise);
    await act(async () => void simulate());
    const build = deferred<WorldMeta>();
    bridge.createWorld.mockReturnValueOnce(build.promise);

    let failure: unknown = null;
    await act(async () => {
      void createWorld(true).catch((err: unknown) => {
        failure = err;
      });
    });
    expect(session.creatingWorld).toBe(true);
    await act(async () => session.handleCancelCreateWorld());
    expect(bridge.cancelCreateWorld).toHaveBeenCalledTimes(1);
    await act(async () => build.reject(new BridgeError("cancelled", "cancelled")));

    expect(failure).toBeInstanceOf(BridgeError);
    expect(session.creatingWorld).toBe(false);
    expect(session.meta?.name).toBe("Cordillera");
    expect(session.simRunning).toBe(true);
    expect(session.errorMessage).toBeNull();
  });

  it("shows terrain rebuilt from plates, and keeps the old one when that is cancelled", async () => {
    const run = async (settle: (build: Deferred<WorldMeta>) => void) => {
      const build = deferred<WorldMeta>();
      bridge.rebuildPlates.mockReturnValueOnce(build.promise);
      let changed: boolean | null = null;
      await act(async () => {
        void session.handleRebuildPlates({ edits: [] }).then((result) => {
          changed = result;
        });
      });
      expect(session.rebuildingPlates).toBe(true);
      await act(async () => settle(build));
      expect(session.rebuildingPlates).toBe(false);
      expect(session.errorMessage).toBeNull();
      return changed;
    };

    const loads = bridge.fetchLayerBinary.mock.calls.length;
    const cancelled = new BridgeError("cancelled", "cancelled");
    expect(await run((build) => build.reject(cancelled))).toBe(false);
    expect(session.projectDirty).toBe(false);
    expect(bridge.fetchLayerBinary).toHaveBeenCalledTimes(loads);

    expect(await run((build) => build.resolve({ ...META, undo_depth: 1 }))).toBe(true);
    expect(session.projectDirty && session.canUndo).toBe(true);
    expect(bridge.fetchLayerBinary).toHaveBeenCalledTimes(loads + 1);
  });
});
