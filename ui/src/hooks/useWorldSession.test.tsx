import { act, createRef, useEffect } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { BridgeError, DEFAULT_GLOBAL_EROSION_CONFIG, DEFAULT_PLANET_PARAMS } from "../bridge";
import type {
  BrushStroke,
  DirtyPatch,
  EngineBridge,
  ErosionRunResult,
  LayerRaster,
  PoliticalMap,
  RealmsMeta,
  NewWorldSpec,
  RegionSpec,
  SimSummary,
  WorldMeta,
} from "../bridge";
import type { WebGLMapCanvasHandle } from "../components/WebGLMapCanvas";
import { DEFAULT_BRUSH_SETTINGS } from "../lib/hotkeys";
import type { ActiveTool } from "../lib/hotkeys";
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
  realms_undo_depth: 0,
  realms_redo_depth: 0,
  bookmarks: [],
  region: null,
  regions: [],
  realms: null,
};

const RASTER: LayerRaster = { bytes: new Uint8Array(8), width: 2, height: 1 };

const PATCH: DirtyPatch = {
  rect: { x: 0, y: 0, width: 1, height: 1 },
  elevation: new Float32Array(1),
  canUndo: true,
  canRedo: false,
} as DirtyPatch;

const REALMS: RealmsMeta = {
  settings: { population: 1, city_spacing_days: 3, realms: null, wilderness: 0.2, seed: 7 },
  outdated: false,
  revision: 1,
  city_count: 40,
  flooded_city_count: 0,
  province_count: 20,
  realm_count: 4,
  next_ids: { city: 9, province: 9, realm: 9 },
  fixed_city_count: 0,
  fixed_province_count: 0,
  fixed_realm_count: 0,
};
const politicalMap = (revision: number): PoliticalMap => ({
  revision,
  cities: [],
  provinces: [],
  realms: [],
  borders: [],
  routes: [],
  kept: { provinces: [], realms: [], locked: [] },
});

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
    applyBrush: vi.fn<EngineBridge["applyBrush"]>(() => deferred<DirtyPatch>().promise),
    undoTerrain: vi.fn(() => Promise.resolve(PATCH)),
    createRegion: vi.fn<EngineBridge["createRegion"]>(() => deferred<WorldMeta>().promise),
    cancelCreateRegion: vi.fn(() => Promise.resolve()),
    renameWorld: vi.fn(() => Promise.resolve(META)),
    fetchPoliticalMap: vi.fn(() => Promise.resolve(politicalMap(1))),
    generateRealms: vi.fn<EngineBridge["generateRealms"]>(() => deferred<WorldMeta>().promise),
    updateRealms: vi.fn<EngineBridge["updateRealms"]>(() => deferred<WorldMeta>().promise),
    cancelRealms: vi.fn(() => Promise.resolve()),
    editRealms: vi.fn<EngineBridge["editRealms"]>(() => deferred<WorldMeta>().promise),
    undoRealms: vi.fn(() => deferred<WorldMeta>().promise),
    redoRealms: vi.fn(() => deferred<WorldMeta>().promise),
  };
}

const canvasHandleRef = createRef<WebGLMapCanvasHandle>();
const noop = () => undefined;

const showToast = vi.fn();

interface HarnessProps {
  bridge: EngineBridge;
  activeTool?: ActiveTool;
  onRender: (s: Session) => void;
}

function Harness({ bridge, activeTool = "inspect", onRender }: HarnessProps) {
  const session = useWorldSession({
    bridge,
    runtimeMode: "http-dev",
    canvasHandleRef,
    activeTool,
    brushSettings: DEFAULT_BRUSH_SETTINGS,
    onOpenInspector: noop,
    onCloseInspector: noop,
    onShowToast: showToast,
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
    showToast.mockClear();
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

  it("counts plates as rebuilt even if the new terrain cannot be loaded", async () => {
    bridge.rebuildPlates.mockResolvedValueOnce({ ...META, undo_depth: 1 });
    bridge.fetchLayerBinary.mockRejectedValueOnce(new Error("connection lost"));
    let changed: boolean | null = null;
    await act(async () => {
      changed = await session.handleRebuildPlates({ edits: [] });
    });
    expect(changed).toBe(true);
    expect(session.errorMessage).toContain("connection lost");
    expect(session.projectDirty).toBe(true);
  });

  it("syncs a preset in one call and reloads elevation when sea level changes", async () => {
    const fetchCallsBefore = bridge.fetchLayerBinary.mock.calls.length;
    const preset = {
      global_temp_offset_c: 4.5,
      axial_tilt_deg: 23.44,
      sea_level_offset_m: 65.0,
      moisture_factor: 1.25,
    };
    await act(async () => {
      session.updateParams(preset);
      void session.handleSimulate();
    });
    expect(bridge.setPlanetParams).toHaveBeenCalledTimes(1);
    expect(bridge.setPlanetParams).toHaveBeenCalledWith(preset, {
      width: META.sim_width,
      height: META.sim_height,
    });
    expect(bridge.fetchLayerBinary.mock.calls.length).toBe(fetchCallsBefore + 1);
    expect(bridge.fetchLayerBinary).toHaveBeenLastCalledWith("elevation");
  });
});

describe("useWorldSession brush queue", () => {
  let bridge: ReturnType<typeof createBridge>;
  let root: Root;
  let session: Session;
  let calls: string[];
  let applied: Deferred<DirtyPatch>[];

  const stamp = (strokeId: number) =>
    act(async () =>
      session.handleBrushStamp({ lat: 0, lon: 0, strokeId, flattenAnchorM: null }),
    );
  const finishOne = () => act(async () => applied.shift()?.resolve(PATCH));

  beforeEach(async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    calls = [];
    applied = [];
    bridge = createBridge();
    bridge.applyBrush.mockImplementation((stroke: BrushStroke) => {
      calls.push(`stamp ${stroke.stroke_id}`);
      const next = deferred<DirtyPatch>();
      applied.push(next);
      return next.promise;
    });
    bridge.undoTerrain.mockImplementation(() => {
      calls.push("undo");
      return Promise.resolve(PATCH);
    });
    root = createRoot(document.createElement("div"));
    await act(async () => {
      root.render(
        <Harness
          bridge={bridge as unknown as EngineBridge}
          activeTool="raise"
          onRender={(next) => {
            session = next;
          }}
        />,
      );
    });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it("goes on after a stamp fails while others wait", async () => {
    for (const id of [1, 1, 1]) await stamp(id);
    await act(async () => applied.shift()?.reject(new Error("engine hiccup")));
    expect(session.errorMessage).toBe("engine hiccup");
    await stamp(2);
    expect(calls.at(-1)).toBe("stamp 2");
  });

  it("undoes the stroke before it, not one made while stamps still waited", async () => {
    for (const id of [1, 1]) await stamp(id);
    await act(async () => session.handleUndo());
    await stamp(2);
    while (applied.length > 0) await finishOne();
    expect(calls).toEqual(["stamp 1", "stamp 1", "undo", "stamp 2"]);
  });

  it("settles once every waiting stamp has reached the map", async () => {
    for (const id of [1, 1]) await stamp(id);
    let settled: boolean | null = null;
    await act(async () => {
      void session.settleTerrain().then((result) => {
        settled = result;
      });
    });
    await finishOne();
    expect(settled).toBeNull();
    await finishOne();
    expect(settled).toBe(true);
  });

  describe("cancelling a regional map", () => {
    const create = () => {
      const state: { created: boolean | null } = { created: null };
      void session.handleCreateRegion({} as RegionSpec, noop).then((created) => {
        state.created = created;
      });
      return state;
    };

    it("does not begin a map that was cancelled while terrain edits were still applied", async () => {
      await stamp(1);
      let build!: ReturnType<typeof create>;
      await act(async () => {
        build = create();
      });
      await act(async () => session.handleCancelRegion());
      await finishOne();
      expect(build.created).toBe(false);
      expect(bridge.createRegion).not.toHaveBeenCalled();
      expect(session.errorMessage).toBeNull();

      // The next map is not affected.
      await act(async () => {
        build = create();
      });
      expect(bridge.createRegion).toHaveBeenCalledOnce();
      expect(build.created).toBeNull();
    });

    it("asks again if the engine begins the map only after the first request", async () => {
      await act(async () => {
        create();
      });
      await act(async () => session.handleCancelRegion());
      expect(bridge.cancelCreateRegion).toHaveBeenCalledOnce();

      const onProgress = bridge.createRegion.mock.calls[0]?.[1];
      await act(async () => onProgress?.({ fraction: 0.1 }));
      expect(bridge.cancelCreateRegion).toHaveBeenCalledTimes(2);
    });
  });
});

describe("useWorldSession political map", () => {
  let bridge: ReturnType<typeof createBridge>;
  let root: Root;
  let session: Session;

  const simulated: WorldMeta = { ...META, has_simulation: true, simulation_stale: false };
  const withRealms = (realms: Partial<RealmsMeta> = {}): WorldMeta => ({
    ...simulated,
    realms: { ...REALMS, ...realms },
  });
  const open = async (meta: WorldMeta) => {
    bridge.getWorldMeta.mockResolvedValue(meta);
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
  };

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    showToast.mockClear();
    bridge = createBridge();
    root = createRoot(document.createElement("div"));
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it("makes a map with the given settings and shows it", async () => {
    await open(simulated);
    expect(session.politicalMap).toBeNull();
    expect(bridge.fetchPoliticalMap).not.toHaveBeenCalled();
    // There is nothing to show yet.
    await act(async () => session.handleSelectLayer("realms"));
    expect(session.activeLayer).toBe("elevation");

    bridge.generateRealms.mockResolvedValueOnce(withRealms());
    let made: boolean | null = null;
    await act(async () => {
      made = await session.handleGenerateRealms(REALMS.settings, noop);
    });
    expect(made).toBe(true);
    expect(bridge.generateRealms).toHaveBeenCalledWith(REALMS.settings, expect.any(Function));
    expect(session.activeLayer).toBe("realms");
    expect(session.loadedRaster?.layer).toBe("realms");
    expect(session.politicalMap?.revision).toBe(1);
    expect(session.projectDirty).toBe(true);
  });

  it("updates the map and passes on the progress", async () => {
    await open(withRealms());
    const run = deferred<WorldMeta>();
    bridge.updateRealms.mockReturnValueOnce(run.promise);
    bridge.fetchPoliticalMap.mockResolvedValue(politicalMap(2));
    const onProgress = vi.fn();
    await act(async () => void session.handleUpdateRealms(onProgress));
    const forward = bridge.updateRealms.mock.calls[0]?.[0];
    await act(async () => forward?.({ fraction: 0.4 }));
    expect(onProgress).toHaveBeenCalledWith({ fraction: 0.4 });
    await act(async () => run.resolve(withRealms({ revision: 2 })));
    expect(session.politicalMap?.revision).toBe(2);
  });

  it("keeps the old map without an error when the user cancels", async () => {
    await open(withRealms());
    const run = deferred<WorldMeta>();
    bridge.generateRealms.mockReturnValueOnce(run.promise);
    await act(async () => void session.handleGenerateRealms(REALMS.settings, noop));
    await act(async () => session.handleCancelRealms());
    expect(bridge.cancelRealms).toHaveBeenCalledOnce();
    // The engine may begin only after the first request, which then had nothing to stop.
    const forward = bridge.generateRealms.mock.calls[0]?.[1];
    await act(async () => forward?.({ fraction: 0.1 }));
    expect(bridge.cancelRealms).toHaveBeenCalledTimes(2);
    await act(async () => run.reject(new BridgeError("cancelled", "cancelled")));
    expect(session.errorMessage).toBeNull();
    expect(session.politicalMap?.revision).toBe(1);
    expect(session.projectDirty).toBe(false);
  });

  it("loads the map again when the sea drowns cities, and marks it outdated", async () => {
    await open(withRealms());
    expect(bridge.fetchPoliticalMap).toHaveBeenCalledOnce();
    expect(session.realmsOutdated).toBe(false);
    bridge.renameWorld.mockResolvedValueOnce(withRealms({ outdated: true, flooded_city_count: 3 }));
    await act(async () => session.handleRenameWorld("Drowned"));
    expect(bridge.fetchPoliticalMap).toHaveBeenCalledTimes(2);
    expect(session.realmsOutdated).toBe(true);
  });

  it("applies a change without leaving the layer on show", async () => {
    await open(withRealms());
    bridge.fetchPoliticalMap.mockResolvedValue(politicalMap(2));
    const edit = { kind: "remove_city", id: 3 } as const;
    bridge.editRealms.mockResolvedValueOnce(withRealms({ revision: 2 }));
    await act(async () => void (await session.handleEditRealms(edit, noop)));
    expect(bridge.editRealms).toHaveBeenCalledWith(edit, expect.any(Function));
    expect(session.politicalMap?.revision).toBe(2);
    expect(session.activeLayer).toBe("elevation");
    expect(session.projectDirty).toBe(true);

    // The realms are drawn again when they are what the user looks at.
    await act(async () => session.handleSelectLayer("realms"));
    bridge.fetchLayerBinary.mockClear();
    bridge.editRealms.mockResolvedValueOnce(withRealms({ revision: 3 }));
    await act(async () => void (await session.handleEditRealms(edit, noop)));
    expect(bridge.fetchLayerBinary).toHaveBeenCalledOnce();
  });

  it("tells why a change makes no sense without raising an error", async () => {
    await open(withRealms());
    const refusal = new BridgeError("invalid_realm_edit", "cities stand on dry land");
    bridge.editRealms.mockRejectedValueOnce(refusal);
    const edit = { kind: "add_city", lat_deg: 0, lon_deg: 0 } as const;
    let isDone: boolean | null = null;
    await act(async () => {
      isDone = await session.handleEditRealms(edit, noop);
    });
    expect(isDone).toBe(false);
    expect(showToast).toHaveBeenCalledWith("Cities stand on dry land");
    expect(session.errorMessage).toBeNull();
    expect(session.projectDirty).toBe(false);
  });

  it("undoes the first map and brings it back", async () => {
    await open(withRealms());
    await act(async () => session.handleSelectLayer("realms"));
    bridge.undoRealms.mockResolvedValueOnce(simulated);
    await act(async () => session.handleUndoRealms());
    expect(session.politicalMap).toBeNull();
    expect(session.activeLayer).toBe("biome");
    bridge.redoRealms.mockResolvedValueOnce(withRealms({ revision: 3 }));
    await act(async () => session.handleRedoRealms());
    expect(session.activeLayer).toBe("realms");
    expect(session.meta?.realms?.revision).toBe(3);
  });

  it("reports a failure and lets the user try again", async () => {
    await open(simulated);
    bridge.generateRealms.mockRejectedValueOnce(new Error("no land"));
    let made: boolean | null = null;
    await act(async () => {
      made = await session.handleGenerateRealms(REALMS.settings, noop);
    });
    expect(made).toBe(false);
    expect(session.errorMessage).toBe("no land");
    expect(session.activeLayer).toBe("elevation");
  });
});
