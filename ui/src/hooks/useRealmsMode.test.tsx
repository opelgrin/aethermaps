import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { EngineBridge, RealmEdit, RealmsMeta, RealmsProgressCb, WorldMeta } from "../bridge";
import { PoliticalInspector } from "../components/realms/PoliticalInspector";
import { RealmsPanel } from "../components/realms/RealmsPanel";
import { DEFAULT_REALMS } from "../lib/engine.generated";
import { parseRealmsDraft, useRealmsMode, type RealmsMode } from "./useRealmsMode";
import type { WorldSession } from "./useWorldSession";

const SAVED: RealmsMeta = {
  settings: { population: 2, city_spacing_days: 6, realms: 12, wilderness: 0.3, seed: 42 },
  outdated: false,
  revision: 1,
  city_count: 3,
  flooded_city_count: 0,
  province_count: 2,
  realm_count: 1,
  next_ids: { city: 9, province: 9, realm: 9 },
  fixed_city_count: 0,
  fixed_province_count: 0,
  fixed_realm_count: 0,
};
const city = (id: number, name: string) => ({
  id,
  lat_deg: 5,
  lon_deg: 10 + id,
  name,
  population: 440_000,
  trade_population: 0,
  province: 1,
  site: "river_mouth" as const,
  people_nearby: 1_200_000,
  is_port: true,
  is_fixed: false,
  is_flooded: false,
});
const MAP = {
  revision: 1,
  cities: [city(1, "Narvor"), city(2, "Belt")],
  provinces: [
    { id: 1, capital: 1, name: "Toren", realm: 1, area_km2: 1_000, population: 2e6, anchor: null },
  ],
  realms: [{ id: 1, capital: 1, name: "Varn", overlord: null, color: 0, anchor: null }],
  borders: [
    { provinces: [null, 1] as [null, number], line: new Float32Array([0, 10, 10, 10]) },
    { provinces: [1, null] as [number, null], line: new Float32Array([0, 20, 10, 20]) },
  ],
  kept: { provinces: [] as number[], realms: [] as number[], locked: [] as number[] },
  routes: [{ cities: [1, 2] as [number, number], way: "boat" as const, level: "common" as const, days: 4, line: new Float32Array() }],
};

describe("useRealmsMode", () => {
  let root: Root;
  let container: HTMLDivElement;
  let mode: RealmsMode;
  let session: Record<string, unknown>;
  const generate = vi.fn<(settings: unknown, onProgress: RealmsProgressCb) => Promise<boolean>>();
  const edit = vi.fn<(change: RealmEdit, onProgress: RealmsProgressCb) => Promise<boolean>>();
  const inspectPoint = vi.fn(() => new Promise(() => {}));
  const inspectCell = vi.fn();
  const openInspector = vi.fn();
  const toast = vi.fn();

  const Harness = () => {
    const next = useRealmsMode({
      bridge: { inspectPoint } as unknown as EngineBridge,
      session: session as unknown as WorldSession,
      onShowToast: toast,
      onLeaveTools: () => undefined,
      onOpenInspector: openInspector,
      onInspectCell: inspectCell,
    });
    useEffect(() => {
      mode = next;
    });
    if (next.active) return <RealmsPanel mode={next} />;
    if (next.guide && next.inspected) {
      return (
        <PoliticalInspector
          guide={next.guide}
          selection={next.inspected}
          climate={next.climate}
          selectedMonth={null}
          onSelectMonth={() => undefined}
          onSelect={next.selectInspected}
          onEditRealms={next.start}
        />
      );
    }
    return null;
  };
  const render = async (change: Record<string, unknown> = {}) => {
    session = { ...session, ...change };
    await act(async () => root.render(<Harness />));
  };
  const text = (testId: string) =>
    container.querySelector(`[data-testid="${testId}"]`)?.textContent ?? null;
  const press = async (testId: string) => {
    const button = container.querySelector<HTMLButtonElement>(`[data-testid="${testId}"]`);
    if (!button) throw new Error(`no ${testId}`);
    await act(async () => {
      button.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
      button.click();
    });
  };
  const click = (lat: number, lon: number, cityId: number | null = null) =>
    act(async () => mode.canvasView?.onClickMap({ lat, lon, isLand: true }, cityId));

  beforeEach(async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    generate.mockReset().mockImplementation(() => new Promise(() => {}));
    edit.mockReset().mockResolvedValue(true);
    inspectPoint.mockClear();
    inspectCell.mockClear();
    openInspector.mockClear();
    toast.mockClear();
    session = {
      worldCount: 1,
      politicalMap: MAP,
      meta: { has_simulation: true, realms: SAVED } as unknown as WorldMeta,
      activeLayer: "realms",
      realmsOutdated: false,
      simStale: false,
      simRunning: false,
      eroding: false,
      simSummary: null,
      reportError: vi.fn(),
      handleSelectLayer: vi.fn(() => Promise.resolve()),
      handleGenerateRealms: generate,
      handleUpdateRealms: vi.fn(() => Promise.resolve(true)),
      handleEditRealms: edit,
      handleUndoRealms: vi.fn(() => Promise.resolve()),
      handleRedoRealms: vi.fn(() => Promise.resolve()),
      handleCancelRealms: vi.fn(() => Promise.resolve()),
    };
    container = document.createElement("div");
    root = createRoot(container);
    await render();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it("starts from the settings of the saved map, or else the defaults", async () => {
    await act(async () => mode.toggle());
    expect(parseRealmsDraft(mode.draft)).toEqual(SAVED.settings);
    await press("realms-tab-generate");
    expect(text("realms-same-settings")).not.toBeNull();
    await act(async () => mode.toggle());
    await render({ meta: { has_simulation: true, realms: null }, politicalMap: null });
    await act(async () => mode.toggle());
    expect(parseRealmsDraft(mode.draft)).toEqual({ ...DEFAULT_REALMS, realms: null, seed: 1 });
  });

  it("does not generate from a number of realms or a seed that cannot be used", async () => {
    await act(async () => mode.toggle());
    for (const change of [{ realms: "0" }, { realms: "501" }, { realms: "2.5" }, { seed: "x" }]) {
      await act(async () => mode.changeDraft({ realms: "", seed: "1", ...change }));
      expect(mode.canGenerate).toBe(false);
    }
    await act(async () => mode.changeDraft({ realms: " ", seed: "1" }));
    expect(mode.canGenerate).toBe(true);
  });

  it("stays open and holds the project while the map is made", async () => {
    let finish!: (made: boolean) => void;
    generate.mockImplementation(() => new Promise((resolve) => (finish = resolve)));
    await act(async () => mode.toggle());
    await press("realms-tab-generate");
    await press("realms-generate");
    await act(async () => generate.mock.calls[0]?.[1]({ fraction: 0.37 }));
    expect(text("realms-progress")).toContain("37%");
    await act(async () => {
      expect(mode.blocks()).toBe(true);
      expect(mode.leave()).toBe(false);
      expect(mode.escape()).toBe(true);
    });
    expect(mode.active).toBe(true);
    expect(toast).toHaveBeenCalled();
    await act(async () => finish(true));
    expect(mode.busy).toBe(false);
    await act(async () => mode.toggle());
    expect(mode.active).toBe(false);
  });

  it("inspects realms/provinces/cities read-only on the normal map, showing climate only for cities", async () => {
    expect(mode.active).toBe(false);
    await click(5, 15);
    expect(openInspector).toHaveBeenCalled();
    expect(text("realms-selection-name")).toBe("Varn");
    expect(text("realms-edits")).toBeNull();
    expect(text("realms-climate")).toBeNull();
    expect(inspectPoint).not.toHaveBeenCalled();

    // Realm members toggle between Provinces and Cities.
    expect(text("realms-link-province")).toBe("Toren");
    await press("realms-list-tab-cities");
    await press("realms-link-city");
    expect(text("realms-selection-name")).toBe("Narvor");
    expect(text("realms-city-coords")).toBe("5.0°, 11.0°");
    expect(text("realms-city-reason")).toContain("River mouth · food from about 1.2 million");
    expect(text("realms-climate")).toContain("Climate");
    expect(inspectPoint).toHaveBeenLastCalledWith(5, 11);

    // Carrying the inspected item straight into Edit Realms drops the climate section.
    await press("inspector-edit-realms");
    expect(mode.active).toBe(true);
    expect(text("realms-selection-name")).toBe("Narvor");
    expect(text("realms-edits")).not.toBeNull();
    expect(text("realms-climate")).toBeNull();

    // Leaving Edit Realms keeps the selection for read-only inspection.
    await act(async () => void mode.leave());
    expect(mode.active).toBe(false);
    expect(mode.inspected).toMatchObject({ kind: "city", id: 1 });
  });

  it("falls back to regular cell inspection when clicking land on a non-political layer", async () => {
    await render({ activeLayer: "biome" });
    await click(5, 15);
    expect(mode.inspected).toBeNull();
    expect(inspectCell).toHaveBeenCalledWith(5, 15);

    // Clicking directly on a city symbol still inspects the city over biomes.
    await click(5, 11, 1);
    expect(mode.inspected).toMatchObject({ kind: "city", id: 1 });
    expect(openInspector).toHaveBeenCalled();
  });

  it("shows the city's elevation and yearly climate stats in read-only Inspector once resolved", async () => {
    inspectPoint.mockImplementationOnce(() =>
      Promise.resolve({
        lat_deg: 5,
        lon_deg: 11,
        elevation_m: 342,
        is_land: true,
        has_simulation: true,
        mean_temp_c: 12.4,
        annual_precip_mm: 980,
        monthly_temp_c: [2, 3, 6, 10, 14, 18, 22, 21, 17, 12, 7, 3],
        monthly_precip_mm: Array(12).fill(80),
      }),
    );
    await click(5, 11, 1);
    expect(text("realms-city-elevation")).toBe("342 m");
    const stats = text("realms-climate-stats");
    expect(stats).toContain("12.4 °C");
    expect(stats).toContain("Δ20.0 °C");
    expect(stats).toContain("980 mm/yr");
  });

  it("lets go of a selection that the next map does not have, and ends with its world", async () => {
    await act(async () => mode.toggle());
    await click(5, 15, 2);
    expect(mode.selection).toMatchObject({ kind: "city", id: 2 });
    await render({ politicalMap: { ...MAP, revision: 2, cities: [city(1, "Narvor")] } });
    expect(mode.selection).toBeNull();
    await render({ worldCount: 2 });
    expect(mode.active).toBe(false);
  });

  it("offers an update once the world changed, but only with a fresh simulation", async () => {
    await act(async () => mode.toggle());
    expect(text("realms-panel-outdated")).toBeNull();
    await render({ realmsOutdated: true, simStale: true });
    expect(text("realms-update")).toBeNull();
    expect(text("realms-needs-simulation")).toContain("Run Simulate");
    await render({ simStale: false });
    await press("realms-update");
    expect(session.handleUpdateRealms).toHaveBeenCalledOnce();
  });

  const changes = () => edit.mock.calls.map(([change]) => change);
  /** Two realms side by side, each with one province. */
  const TWO_REALMS = {
    ...MAP,
    provinces: [
      ...MAP.provinces,
      { ...MAP.provinces[0], id: 2, capital: 2, name: "Ostra", realm: 2 },
    ],
    cities: [city(1, "Narvor"), { ...city(2, "Belt"), province: 2, lon_deg: 25 }],
    realms: [...MAP.realms, { ...MAP.realms[0], id: 2, capital: 2, name: "Eld" }],
    borders: [
      { provinces: [null, 1] as [null, number], line: new Float32Array([0, 10, 10, 10]) },
      { provinces: [1, 2] as [number, number], line: new Float32Array([0, 20, 10, 20]) },
      { provinces: [2, null] as [number, null], line: new Float32Array([0, 30, 10, 30]) },
    ],
  };

  it("founds, moves, and joins with the tools straight inside Edit Realms", async () => {
    await render({ politicalMap: TWO_REALMS });
    await act(async () => mode.toggle());
    await act(async () => mode.editor.toggleTool("add"));
    await click(6, 16);
    expect(changes()).toEqual([{ kind: "add_city", lat_deg: 6, lon_deg: 16 }]);
    expect(mode.editor.tool).toBe("add");

    edit.mockClear();
    await act(async () => mode.editor.toggleTool("move"));
    await click(5, 11, 1);
    expect(edit).not.toHaveBeenCalled();
    await click(6, 14);
    expect(changes()).toEqual([{ kind: "move_city", id: 1, lat_deg: 6, lon_deg: 14 }]);
    expect(mode.editor.tool).toBe("select");

    edit.mockClear();
    await act(async () => mode.editor.toggleTool("join"));
    expect(mode.selection).toMatchObject({ kind: "province", id: 1 });
    await click(5, 15);
    expect(edit).not.toHaveBeenCalled();
    await click(5, 25);
    expect(changes()).toEqual([{ kind: "merge_provinces", from: 2, into: 1 }]);
  });

  it("hands over provinces, but not the one a realm is governed from", async () => {
    await render({ politicalMap: TWO_REALMS });
    await act(async () => mode.toggle());
    await act(async () => mode.editor.toggleTool("hand_over"));
    await click(5, 15);
    expect(mode.selection).toMatchObject({ kind: "realm", id: 1 });
    await click(5, 15);
    expect(edit).not.toHaveBeenCalled();
    expect(toast).toHaveBeenCalledWith(expect.stringContaining("governed from here"));
    await click(5, 25);
    expect(changes()).toEqual([{ kind: "assign_province", id: 2, realm: 1 }]);
  });

  it("steps Escape back through tool, selection, and Edit Realms", async () => {
    await act(async () => mode.toggle());
    await click(5, 15);
    await act(async () => mode.editor.toggleTool("hand_over"));
    await act(async () => void mode.escape());
    expect(mode.editor.tool).toBe("select");
    expect(mode.selection).not.toBeNull();
    expect(mode.active).toBe(true);
    await act(async () => void mode.escape());
    expect(mode.selection).toBeNull();
    expect(mode.active).toBe(true);
    await act(async () => void mode.escape());
    expect(mode.active).toBe(false);
  });

  it("changes a realm, confirms dissolve, and guards land edits without a fresh simulation", async () => {
    await render({ simStale: true });
    await act(async () => mode.toggle());
    expect(mode.editor.canUseTool("add")).toBe(false);
    await act(async () => mode.editor.toggleTool("add"));
    expect(mode.editor.tool).toBe("select");
    await click(5, 15);
    await press("realms-color-trigger");
    await press("realms-color-3");
    await press("realms-lock");
    expect(changes()).toEqual([
      { kind: "set_color", realm: 1, color: 3 },
      { kind: "set_locked", realm: 1, locked: true },
    ]);
    await press("realms-dissolve");
    expect(changes()).toHaveLength(2);
    expect(text("realms-dissolve-confirm")).toContain("Dissolve Varn?");
    await press("realms-dissolve-yes");
    expect(changes()).toHaveLength(3);
    expect(changes()[2]).toEqual({ kind: "dissolve_realm", id: 1 });

    await click(5, 15);
    await press("realms-list-tab-cities");
    await press("realms-link-city");
    const remove = container.querySelector<HTMLButtonElement>('[data-testid="realms-remove-city"]');
    expect(remove?.disabled).toBe(true);
    expect(text("realms-edits-need-simulation")).toContain("up-to-date simulation");
  });

  it("renames with Enter and lets go with Escape", async () => {
    await act(async () => mode.toggle());
    await click(5, 15);
    const type = async (name: string, key: string) => {
      await press("realms-rename");
      const field = container.querySelector<HTMLInputElement>('[data-testid="realms-name-field"]');
      if (!field) throw new Error("no field");
      const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      await act(async () => {
        setValue?.call(field, name);
        field.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () =>
        field.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })),
      );
    };
    document.body.append(container);
    await type("Nobody", "Escape");
    expect(edit).not.toHaveBeenCalled();
    await type("  Heronland ", "Enter");
    expect(changes()).toEqual([{ kind: "rename_realm", id: 1, name: "Heronland" }]);
    container.remove();
  });

  it("undoes changes to the realms only while Edit Realms is open", async () => {
    const meta = { has_simulation: true, realms: SAVED, realms_undo_depth: 1, realms_redo_depth: 0 };
    await render({ meta });
    expect(mode.history).toBeNull();
    await act(async () => mode.toggle());
    expect(mode.history).toMatchObject({ canUndo: true, canRedo: false });
    await act(async () => mode.history?.undo());
    await act(async () => mode.history?.redo());
    expect(session.handleUndoRealms).toHaveBeenCalledOnce();
    expect(session.handleRedoRealms).not.toHaveBeenCalled();
  });

  it("says what the next map keeps, and may make it from the same settings", async () => {
    const realms = { ...SAVED, fixed_city_count: 4, fixed_realm_count: 1 };
    await render({ meta: { has_simulation: true, realms } });
    await act(async () => mode.toggle());
    expect(text("realms-kept")).toBe("Keeps 4 cities and 1 realm");
    await press("realms-tab-generate");
    expect(text("realms-same-settings")).toBeNull();
  });
});
