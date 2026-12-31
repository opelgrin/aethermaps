import { act } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { App } from "./App";
import type { PlateEditor } from "./hooks/usePlateEditor";
import type { useWorldSession } from "./hooks/useWorldSession";

type Session = ReturnType<typeof useWorldSession>;

const mocks = vi.hoisted(() => ({
  editor: {} as Record<string, unknown>,
  session: {} as Record<string, unknown>,
  menu: null as ((actionId: string) => void) | null,
  runtime: "http-dev" as "http-dev" | "tauri",
}));

vi.mock("./hooks/usePlateEditor", () => ({ usePlateEditor: () => mocks.editor }));
vi.mock("./hooks/useWorldSession", () => ({ useWorldSession: () => mocks.session }));
vi.mock("./components/WebGLMapCanvas", () => ({ WebGLMapCanvas: () => null }));
vi.mock("./components/regions/RegionMapCanvas", () => ({ RegionMapCanvas: () => null }));
vi.mock("./bridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./bridge")>()),
  getRuntimeMode: () => mocks.runtime,
  createEngineBridge: () => ({
    onNativeMenuAction: async (listener: (actionId: string) => void) => {
      mocks.menu = listener;
      return () => {};
    },
    // What a region holds is up to `useRegionMap`, which has its own tests.
    fetchRegionLayer: () => new Promise(() => {}),
    fetchRegionCover: () => new Promise(() => {}),
    fetchRegionRivers: () => new Promise(() => {}),
  }),
}));

const REQUEST = { edits: [] };

function makeEditor(state: Partial<PlateEditor> = {}): Partial<PlateEditor> {
  return {
    active: false,
    start: vi.fn(),
    stop: vi.fn(),
    preview: null,
    request: REQUEST,
    plates: [],
    selected: null,
    boundary: null,
    tool: "select",
    toggleTool: vi.fn(),
    geology: "mixed",
    widthKm: 1000,
    setWidthKm: vi.fn(),
    cutLine: null,
    stroke: null,
    isBlank: false,
    changeCount: 0,
    canUndo: true,
    canRedo: true,
    undo: vi.fn(),
    redo: vi.fn(),
    escape: vi.fn(() => false),
    ...state,
  };
}

function makeSession(state: Partial<Session> = {}): Partial<Session> {
  return {
    meta: { name: "World", bookmarks: [], has_plates: true, has_simulation: true } as unknown as Session["meta"],
    simGrid: { width: 180, height: 90 },
    recentProjects: [],
    worldCount: 1,
    rebuildingPlates: false,
    activeLayer: "elevation",
    selectedMonth: null,
    overlays: {} as Session["overlays"],
    canUndo: true,
    canRedo: true,
    setTimelinePlaying: vi.fn(),
    handleUndo: vi.fn(),
    handleRedo: vi.fn(),
    handleSimulate: vi.fn(async () => {}),
    handleSaveProject: vi.fn(async () => {}),
    handleRebuildPlates: vi.fn(async () => true),
    settleTerrain: vi.fn(async () => true),
    handleCreateRegion: vi.fn(async () => true),
    reportError: vi.fn(),
    ...state,
  };
}

describe("App", () => {
  let root: Root;
  let container: HTMLDivElement;
  let editor: Partial<PlateEditor>;
  let session: Partial<Session>;

  const render = () => act(async () => root.render(<App />));
  /** Shows the app with the plate editor and the world in these states. */
  const show = async (plates: Partial<PlateEditor> = {}, world: Partial<Session> = {}) => {
    editor = makeEditor(plates);
    session = makeSession(world);
    mocks.editor = editor;
    mocks.session = session;
    await render();
  };
  const press = (key: string, modifiers: KeyboardEventInit = {}) =>
    act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key, ...modifiers }));
    });
  const pickMenu = (actionId: string) => act(async () => mocks.menu?.(actionId));
  const find = (testId: string) => container.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
  const click = (element: HTMLElement | null | undefined) => act(async () => element?.click());
  const dialog = () => find("plate-confirm-dialog");
  const button = (text: string) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    // Sliders measure themselves, which jsdom does not offer.
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    window.localStorage.setItem("aethermaps.showWelcome", "false");
    mocks.runtime = "http-dev";
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    window.localStorage.clear();
    vi.unstubAllGlobals();
  });

  describe("Escape while editing plates", () => {
    it("puts down the tool or selection before it cancels the task", async () => {
      await show({ active: true, changeCount: 1, escape: vi.fn(() => true) });
      await press("Escape");
      expect(editor.escape).toHaveBeenCalledOnce();
      expect(dialog()).toBeNull();
      expect(editor.stop).not.toHaveBeenCalled();
    });

    it("asks before it discards changes, and closes that question first", async () => {
      await show({ active: true, changeCount: 1 });
      await press("Escape");
      expect(dialog()?.textContent).toContain("Discard your plate changes?");
      await press("Escape");
      expect(dialog()).toBeNull();
      expect(editor.escape).toHaveBeenCalledOnce();
      expect(editor.stop).not.toHaveBeenCalled();

      await press("Escape");
      await click(find("plate-confirm-btn"));
      expect(editor.stop).toHaveBeenCalledOnce();
      expect(dialog()).toBeNull();
    });

    it("ends the task at once when nothing was changed", async () => {
      await show({ active: true });
      await press("Escape");
      expect(editor.stop).toHaveBeenCalledOnce();
    });

    it("does nothing while terrain is being built", async () => {
      await show({ active: true, changeCount: 1 }, { rebuildingPlates: true });
      await press("Escape");
      expect(editor.escape).not.toHaveBeenCalled();
      expect(editor.stop).not.toHaveBeenCalled();
      expect(dialog()).toBeNull();
    });

    it("closes what lies above the map before it reaches the plates", async () => {
      await show({ active: true });
      await press("?");
      await press("Escape");
      expect(editor.escape).not.toHaveBeenCalled();
      await press("Escape");
      expect(editor.escape).toHaveBeenCalledOnce();
    });
  });

  it("closes the erosion popover before it puts down the brush", async () => {
    await show();
    await press("1");
    await press("e");
    expect(find("erosion-popover")).not.toBeNull();
    await press("Escape");
    expect(find("erosion-popover")).toBeNull();
    expect(find("brush-options-bar")).not.toBeNull();
    await press("Escape");
    expect(find("brush-options-bar")).toBeNull();
  });

  describe("undo and redo", () => {
    const viaKeys = async () => {
      await press("z", { ctrlKey: true });
      await press("z", { ctrlKey: true, shiftKey: true });
    };
    const viaMenu = async () => {
      await pickMenu("edit.undo");
      await pickMenu("edit.redo");
    };

    it.each([
      ["keys", viaKeys],
      ["the native menu", viaMenu],
    ])("reach the plates while they are edited, and the terrain otherwise, by %s", async (_, use) => {
      await show();
      await use();
      expect(session.handleUndo).toHaveBeenCalledOnce();
      expect(session.handleRedo).toHaveBeenCalledOnce();
      expect(editor.undo).not.toHaveBeenCalled();

      await show({ active: true });
      await use();
      expect(editor.undo).toHaveBeenCalledOnce();
      expect(editor.redo).toHaveBeenCalledOnce();
      expect(session.handleUndo).not.toHaveBeenCalled();

      await show({ active: true }, { rebuildingPlates: true });
      await use();
      expect(editor.undo).not.toHaveBeenCalled();
      expect(session.handleUndo).not.toHaveBeenCalled();
    });

    it("leave the keys to the native menu on the desktop", async () => {
      mocks.runtime = "tauri";
      await show();
      await viaKeys();
      expect(session.handleUndo).not.toHaveBeenCalled();
    });
  });

  it("holds back work on the whole project while plates are edited", async () => {
    await show({ active: true });
    await press("s", { ctrlKey: true });
    await press("Enter", { ctrlKey: true });
    await pickMenu("file.save");
    await pickMenu("world.simulate");
    expect(session.handleSaveProject).not.toHaveBeenCalled();
    expect(session.handleSimulate).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Build the terrain or cancel your plate changes first");

    await show();
    await press("s", { ctrlKey: true });
    await pickMenu("world.simulate");
    expect(session.handleSaveProject).toHaveBeenCalledExactlyOnceWith(false);
    expect(session.handleSimulate).toHaveBeenCalledOnce();
  });

  describe("tool keys while editing plates", () => {
    it("reach the plate tools and leave those for terrain alone", async () => {
      await show({ active: true, tool: "continent" });
      for (const key of ["1", "b", "e", "l", "i", "p", "Tab"]) await press(key);
      expect(find("brush-options-bar")).toBeNull();
      expect(find("erosion-popover")).toBeNull();
      expect(session.setTimelinePlaying).not.toHaveBeenCalled();
      expect(editor.toggleTool).not.toHaveBeenCalled();

      await press("s");
      expect(editor.toggleTool).toHaveBeenLastCalledWith("split");
      await press("v");
      expect(editor.toggleTool).toHaveBeenLastCalledWith("select");
      await press("]");
      expect(editor.setWidthKm).toHaveBeenCalledExactlyOnceWith(1250);
    });

    it("size nothing without the continent tool, and rest during a build", async () => {
      await show({ active: true });
      await press("]");
      expect(editor.setWidthKm).not.toHaveBeenCalled();
      await show({ active: true }, { rebuildingPlates: true });
      await press("s");
      expect(editor.toggleTool).not.toHaveBeenCalled();
    });
  });

  describe("starting to edit plates", () => {
    it("puts down the brush and waits for the terrain to settle", async () => {
      let settle: (settled: boolean) => void = () => {};
      const settled = new Promise<boolean>((resolve) => (settle = resolve));
      await show({}, { settleTerrain: vi.fn(() => settled) });
      await press("1");
      await press("t");
      expect(find("brush-options-bar")).toBeNull();
      expect(session.setTimelinePlaying).toHaveBeenCalledWith(false);
      expect(editor.start).not.toHaveBeenCalled();
      // A brush taken up in the meantime is put down as well.
      await press("1");
      await act(async () => settle(true));
      expect(editor.start).toHaveBeenCalledOnce();
      expect(find("brush-options-bar")).toBeNull();
    });

    it("does not happen when the terrain cannot settle, is busy, or has no plates", async () => {
      await show({}, { settleTerrain: vi.fn(async () => false) });
      await press("t");
      expect(editor.start).not.toHaveBeenCalled();
      await show({}, { simRunning: true });
      await press("t");
      expect(session.settleTerrain).not.toHaveBeenCalled();
      await show({}, { meta: { ...session.meta, has_plates: false } as Session["meta"] });
      await press("t");
      expect(session.settleTerrain).not.toHaveBeenCalled();
    });
  });

  describe("building terrain from plates", () => {
    const preview = (sculpted: boolean) =>
      ({
        width: 1,
        height: 1,
        elevation: new Uint8Array(4),
        plate: new Uint8Array(1),
        segments: new Float32Array(0),
        segmentClasses: new Uint8Array(0),
        plates: [],
        ocean_fraction: 0.5,
        original_ocean_fraction: 0.5,
        sculpted,
      }) as unknown as PlateEditor["preview"];

    it("ends the task once the terrain is built", async () => {
      await show({ active: true, changeCount: 1, preview: preview(false) });
      await click(button("Build terrain"));
      expect(session.handleRebuildPlates).toHaveBeenCalledExactlyOnceWith(REQUEST);
      expect(editor.stop).toHaveBeenCalledOnce();
    });

    it("asks before it replaces sculpted terrain, and keeps the task if the build fails", async () => {
      await show(
        { active: true, changeCount: 1, preview: preview(true) },
        { handleRebuildPlates: vi.fn(async () => false) },
      );
      await click(button("Build terrain"));
      expect(dialog()?.textContent).toContain("Replace your terrain edits?");
      expect(session.handleRebuildPlates).not.toHaveBeenCalled();
      await click(find("plate-confirm-btn"));
      expect(session.handleRebuildPlates).toHaveBeenCalledOnce();
      expect(dialog()).toBeNull();
      expect(editor.stop).not.toHaveBeenCalled();
    });
  });

  describe("regional maps", () => {
    const region = {
      ...{ id: "region-1", name: "Westmark", revision: 1, outdated: true },
      ...{ center_lat_deg: 10, center_lon_deg: 20, width_km: 800, height_km: 600 },
      ...{ ruggedness: 1, variation: 1, detail: "standard", cell_m: 500, width: 1600, height: 1200 },
    };
    const withRegions = (open: typeof region | null, regions = [region]) =>
      ({ ...makeSession().meta, region: open, regions }) as unknown as Session["meta"];

    it("is unavailable before a simulation has run", async () => {
      await show({}, {
        meta: { name: "World", bookmarks: [], has_plates: true, has_simulation: false } as unknown as Session["meta"],
      });
      expect((find("region-tool-btn") as HTMLButtonElement | null)?.disabled).toBe(true);
      await press("r");
      expect(find("region-setup-panel")).toBeNull();
    });

    it("remains accessible when the simulation is outdated, without a second simulate button", async () => {
      await show({}, { simStale: true });
      expect((find("region-tool-btn") as HTMLButtonElement | null)?.disabled).toBe(false);
      await press("r");
      expect(find("region-setup-panel")).not.toBeNull();
      expect(find("region-simulate")).toBeNull();
    });

    it("shows the settings of a new map in place of the inspector", async () => {
      await show();
      await press("r");
      expect(find("region-setup-panel")).not.toBeNull();
      expect(find("region-tool-btn")).not.toBeNull();
      await press("Escape");
      expect(find("region-setup-panel")).toBeNull();
      expect(find("region-tool-btn")).not.toBeNull();
    });

    it("keeps plates from being edited while a saved map is updated", async () => {
      let finish: (updated: boolean) => void = () => {};
      const handleUpdateRegion = vi.fn(() => new Promise<boolean>((resolve) => (finish = resolve)));
      await show({}, { meta: withRegions(null), handleUpdateRegion });
      const editPlates = () => find("edit-plates-btn") as HTMLButtonElement | null;
      await press("r");
      expect(editPlates()?.disabled).toBe(false);

      await click(find("region-update"));
      expect(handleUpdateRegion).toHaveBeenCalledOnce();
      expect(editPlates()?.disabled).toBe(true);
      await press("t");
      expect(editor.start).not.toHaveBeenCalled();

      await act(async () => finish(true));
      expect(editPlates()?.disabled).toBe(false);
    });

    it("exports the open map in place of the world", async () => {
      const exported = { label: "Westmark", bytes: 1 };
      const handleRunRegionExport = vi.fn(async () => exported);
      const handleRunExport = vi.fn(async () => exported);
      await show({}, {
        meta: withRegions(region),
        handleRunRegionExport: handleRunRegionExport as unknown as Session["handleRunRegionExport"],
        handleRunExport: handleRunExport as unknown as Session["handleRunExport"],
      });
      await press("r");
      await click(find("region-open"));
      expect(find("region-view")).not.toBeNull();

      await click(find("export-btn"));
      expect(find("export-modal")?.textContent).toContain("Export Westmark");
      await click(find("export-submit-btn"));
      expect(handleRunRegionExport).toHaveBeenCalledOnce();
      expect(handleRunExport).not.toHaveBeenCalled();
    });

    it("holds back other tools and maps until a saved map has opened", async () => {
      let finish: (opened: boolean) => void = () => {};
      const handleOpenRegion = vi.fn(() => new Promise<boolean>((resolve) => (finish = resolve)));
      const other = { ...region, id: "region-2", name: "Eastmark", revision: 2 };
      await show({}, { meta: withRegions(null, [region, other]), handleOpenRegion });
      await press("r");
      await click(find("region-open"));
      expect(find("region-opening")).not.toBeNull();
      const openButtons = [...container.querySelectorAll<HTMLButtonElement>('[data-testid="region-open"]')];
      expect(openButtons.map((b) => b.disabled)).toEqual([true, true]);
      expect((find("edit-plates-btn") as HTMLButtonElement | null)?.disabled).toBe(true);
      await press("b");
      await press("t");
      expect(find("region-setup-panel")).not.toBeNull();
      expect(editor.start).not.toHaveBeenCalled();

      // The engine now has it open.
      Object.assign(session, { meta: withRegions(region, [region, other]) });
      await act(async () => finish(true));
      expect(find("region-title")?.textContent).toBe("Westmark");
      expect(handleOpenRegion).toHaveBeenCalledOnce();
    });

    it("stays with the list when a saved map cannot be opened", async () => {
      const handleOpenRegion = vi.fn(async () => false);
      await show({}, { meta: withRegions(null), handleOpenRegion });
      await press("r");
      await click(find("region-open"));
      expect(find("region-view")).toBeNull();
      expect(find("region-opening")).toBeNull();
      expect((find("region-open") as HTMLButtonElement | null)?.disabled).toBe(false);
    });

    it("gives way to a brush and to plate editing", async () => {
      await show();
      await press("r");
      await press("b");
      expect(find("region-setup-panel")).toBeNull();
      await press("r");
      await press("t");
      expect(find("region-setup-panel")).toBeNull();
      expect(editor.start).toHaveBeenCalled();
    });
  });
});
