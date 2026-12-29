import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { BridgeError } from "../bridge";
import type { EngineBridge, PlateEdit, PlatePreview } from "../bridge";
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

  it("adds ocean plates on water only, under the lowest free number", async () => {
    await act(async () => editor.toggleAdding());
    await act(async () => editor.clickMap({ lat: 0, lon: 90 }, 1));
    expect([editor.adding, editor.changeCount]).toEqual([true, 0]);
    expect(toast).toHaveBeenCalledTimes(1);

    await act(async () => editor.clickMap({ lat: 0, lon: -90 }, 1));
    expect([editor.adding, editor.changeCount]).toEqual([false, 1]);
    const added = { ...PREVIEW.plates[1], id: 1 } as PlatePreview["plates"][number];
    await answer({ ...PREVIEW, plates: [...PREVIEW.plates, added] });
    expect(editor.selected?.id).toBe(1);
  });

  it("ends when another world is opened, and a late preview does not bring it back", async () => {
    await act(async () => editor.apply(turn(1), "a"));
    await render(2);
    expect(editor.active).toBe(false);
    await answer();
    expect([editor.active, editor.preview, editor.request]).toEqual([false, null, null]);
  });
});
