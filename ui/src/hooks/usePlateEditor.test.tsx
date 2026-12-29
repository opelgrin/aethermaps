import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { BridgeError } from "../bridge";
import type { EngineBridge, PlateEdit, PlatePreview } from "../bridge";
import { DEFAULT_PLATE_EDIT } from "../lib/engine.generated";
import { usePlateEditor, type PlateEditor } from "./usePlateEditor";

const PREVIEW: PlatePreview = {
  width: 2,
  height: 1,
  elevation: new Uint8Array(new Float32Array([-100, 100]).buffer),
  plate: new Uint8Array([4, 0]),
  segments: new Float32Array(0),
  segmentClasses: new Uint8Array(0),
  plates: [0, 4].map((id) => ({
    id,
    lat_deg: 0,
    lon_deg: 0,
    speed_cm_yr: 1,
    bearing_deg: 0,
    spin_deg_per_myr: 0,
    continents: id === 4 ? 0 : 1,
    radius_km: id === 4 ? 3000 : null,
  })),
  sea_level_crust_km: 31,
  ocean_fraction: 0.5,
  original_ocean_fraction: 0.5,
  sculpted: false,
};

const turn = (turn_deg: number): PlateEdit => ({ kind: "turn", plate: 0, turn_deg });

describe("usePlateEditor", () => {
  let root: Root;
  let editor: PlateEditor;
  let pending: { resolve: (p: PlatePreview) => void; reject: (e: Error) => void }[];
  const toast = vi.fn();
  const previewPlates = vi.fn<EngineBridge["previewPlates"]>(
    () => new Promise((resolve, reject) => pending.push({ resolve, reject })),
  );
  const bridge = { previewPlates } as unknown as EngineBridge;

  function Harness({ worldId }: { worldId: number }) {
    const next = usePlateEditor({ bridge, worldId, onShowToast: toast });
    useEffect(() => {
      editor = next;
    });
    return null;
  }

  const render = (worldId: number) => act(async () => root.render(<Harness worldId={worldId} />));
  const answer = (preview = PREVIEW) => act(async () => pending.shift()?.resolve(preview));
  const lastRequest = () => previewPlates.mock.lastCall?.[0];

  beforeEach(async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.clearAllMocks();
    pending = [];
    root = createRoot(document.createElement("div"));
    await render(1);
    await act(async () => editor.start());
    await answer();
    // The first preview reports the sea level, which is then held.
    await answer();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  });

  it("holds the sea level of the first preview unless the ocean share is kept", async () => {
    await act(async () => editor.apply(turn(10), "a"));
    expect(lastRequest()).toMatchObject({ edits: [turn(10)], sea_level_crust_km: 31 });
    await answer();
    await act(async () => editor.setKeepOceanShare(true));
    expect(lastRequest()).not.toHaveProperty("sea_level_crust_km");
  });

  it("runs one preview at a time and skips to the latest change", async () => {
    const before = previewPlates.mock.calls.length;
    for (const deg of [1, 2, 3]) await act(async () => editor.apply(turn(deg), "drag"));
    expect(previewPlates).toHaveBeenCalledTimes(before + 1);
    await answer();
    expect(previewPlates).toHaveBeenCalledTimes(before + 2);
    expect(lastRequest()?.edits).toEqual([turn(3)]);
  });

  it("takes back a change the engine rejects", async () => {
    await act(async () => editor.apply(turn(1), "a"));
    await answer();
    await act(async () => editor.apply(turn(2), "b"));
    await act(async () => pending.shift()?.reject(new BridgeError("invalid_plates", "too many")));
    expect(toast).toHaveBeenCalledWith("too many");
    expect(editor.request?.edits).toEqual([turn(1)]);
    expect(editor.canRedo).toBe(false);
  });

  it("undoes and redoes its own changes", async () => {
    await act(async () => editor.apply(turn(1), "a"));
    await act(async () => editor.undo());
    expect([editor.changeCount, editor.canUndo, editor.canRedo]).toEqual([0, false, true]);
    await act(async () => editor.redo());
    expect(editor.request?.edits).toEqual([turn(1)]);
  });

  it("places continents by a click or a drag and keeps the chosen kind", async () => {
    await act(async () => editor.toggleTool("continent"));
    await act(async () => editor.setGeology("highland"));
    await act(async () => editor.clickMap({ lat: 0, lon: -90 }, 1));
    expect([editor.tool, editor.selected?.id]).toEqual(["select", 4]);
    const placed = {
      kind: "add_continent",
      geology: "highland",
      lat_deg: 0,
      lon_deg: -90,
      radius_km: DEFAULT_PLATE_EDIT.continent_radius_km,
    };
    expect(editor.request?.edits).toEqual([placed]);

    await act(async () => editor.toggleTool("continent"));
    const [center, edge] = [{ lat: 0, lon: 90 }, { lat: 10, lon: 90 }];
    await act(async () => editor.drawRing(center, edge, "drawing"));
    expect(editor.ring).toEqual({ center, radiusKm: 1100 });
    await act(async () => editor.drawRing(center, edge, "cancelled"));
    expect([editor.ring, editor.changeCount]).toEqual([null, 1]);
    await act(async () => editor.drawRing(center, edge, "done"));
    expect(editor.request?.edits[1]).toMatchObject({ radius_km: 1100, geology: "highland" });
    expect(editor.selected?.id).toBe(0);
  });

  it("removes a plate's only continent at once and asks which of several", async () => {
    const withLand = (continents: number): PlatePreview => ({
      ...PREVIEW,
      plates: PREVIEW.plates.map((plate) => (plate.id === 0 ? { ...plate, continents } : plate)),
    });
    await act(async () => editor.apply(turn(1), "a"));
    await answer(withLand(2));
    await act(async () => editor.pickPlate(0));
    await act(async () => editor.removeContinent());
    expect([editor.tool, editor.changeCount]).toEqual(["remove_continent", 1]);
    await act(async () => editor.clickMap({ lat: 0, lon: -90 }, 1));
    expect([editor.tool, editor.changeCount]).toEqual(["remove_continent", 1]);
    expect(toast).toHaveBeenCalledWith("Click one of the continents of Plate 1.");
    await act(async () => editor.clickMap({ lat: 5, lon: 80 }, 1));
    const removed = { kind: "remove_continent", plate: 0 };
    expect(editor.request?.edits[1]).toEqual({ ...removed, lat_deg: 5, lon_deg: 80 });
    expect(editor.tool).toBe("select");

    await answer(withLand(1));
    await act(async () => editor.removeContinent());
    expect(editor.request?.edits[2]).toEqual({ ...removed, lat_deg: 0, lon_deg: 0 });
  });

  it("adds ocean plates on water only, under the lowest free number", async () => {
    await act(async () => editor.toggleTool("add"));
    await act(async () => editor.clickMap({ lat: 0, lon: 90 }, 1));
    expect([editor.tool, editor.changeCount]).toEqual(["add", 0]);
    expect(toast).toHaveBeenCalledTimes(1);

    await act(async () => editor.clickMap({ lat: 0, lon: -90 }, 1));
    expect([editor.tool, editor.changeCount]).toEqual(["select", 1]);
    const added = { ...PREVIEW.plates[1], id: 1 } as PlatePreview["plates"][number];
    await answer({ ...PREVIEW, plates: [...PREVIEW.plates, added] });
    expect(editor.selected?.id).toBe(1);
  });

  it("splits the plate below a drawn line and offers the tool again if that fails", async () => {
    const draw = (phase: "drawing" | "done" | "cancelled") =>
      act(async () => editor.drawLine({ lat: 20, lon: 80 }, { lat: -20, lon: 100 }, phase));
    await act(async () => editor.toggleTool("split"));
    await draw("drawing");
    expect([editor.cutLine?.plate, editor.changeCount]).toEqual([0, 0]);
    await draw("cancelled");
    expect([editor.cutLine, editor.changeCount]).toEqual([null, 0]);

    await draw("done");
    expect([editor.cutLine, editor.tool]).toEqual([null, "select"]);
    expect(editor.request?.edits[0]).toEqual({
      kind: "split_plate",
      plate: 0,
      from_lat_deg: 20,
      from_lon_deg: 80,
      to_lat_deg: -20,
      to_lon_deg: 100,
    });
    await act(async () => pending.shift()?.reject(new BridgeError("invalid_plates", "missed")));
    expect([editor.tool, editor.changeCount]).toEqual(["split", 0]);
  });

  it("joins neighbours, and starts over from a plate that does not touch", async () => {
    await act(async () => editor.toggleTool("join"));
    await act(async () => editor.pickPlate(0));
    await act(async () => editor.pickPlate(4));
    expect([editor.changeCount, editor.selected?.id]).toEqual([0, 4]);
    expect(toast).toHaveBeenCalledTimes(1);

    const touching = { segments: new Float32Array(6), segmentClasses: new Uint8Array([0, 0, 4]) };
    await act(async () => editor.setKeepOceanShare(true));
    await answer({ ...PREVIEW, ...touching });
    await act(async () => editor.pickPlate(0));
    expect(editor.request?.edits).toEqual([{ kind: "join_plates", plate: 4, with: 0 }]);
    expect([editor.tool, editor.selected?.id]).toEqual(["select", 4]);
  });

  it("starts from a blank ocean and tells when something was built on it", async () => {
    const first = { ...PREVIEW.plates[1], id: 0, radius_km: null } as PlatePreview["plates"][number];
    const blank: PlatePreview = {
      ...PREVIEW,
      elevation: new Uint8Array(new Float32Array([-5000, -5000]).buffer),
      plate: new Uint8Array([0, 0]),
      plates: [first],
      ocean_fraction: 1,
      original_ocean_fraction: null,
    };
    expect(editor.isBlank).toBe(false);
    await act(async () => editor.setKeepOceanShare(true));
    await answer(blank);
    expect(editor.isBlank).toBe(true);

    await act(async () => editor.toggleTool("continent"));
    await act(async () => editor.clickMap({ lat: 0, lon: 90 }, 1));
    expect(editor.selected?.id).toBe(0);
    await answer({ ...blank, plates: [{ ...first, continents: 1 }] });
    expect(editor.isBlank).toBe(false);
  });

  it("ends when another world is opened, and a late preview does not bring it back", async () => {
    await act(async () => editor.apply(turn(1), "a"));
    await render(2);
    expect(editor.active).toBe(false);
    await answer();
    expect([editor.active, editor.preview, editor.request]).toEqual([false, null, null]);
  });
});
