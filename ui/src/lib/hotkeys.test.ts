import { describe, expect, it, vi } from "vitest";

import { dispatchHotkey } from "./hotkeys";
import type { HotkeyHandlers } from "./hotkeys";

function makeHandlers(): HotkeyHandlers {
  return {
    selectTool: vi.fn(),
    toggleLastBrush: vi.fn(),
    adjustBrushRadius: vi.fn(),
    toggleZenMode: vi.fn(),
    toggleLeftPanel: vi.fn(),
    toggleRightPanel: vi.fn(),
    toggleViewMode: vi.fn(),
    zoomIn: vi.fn(),
    zoomOut: vi.fn(),
    resetView: vi.fn(),
    simulate: vi.fn(),
    undo: vi.fn(),
    redo: vi.fn(),
    togglePlayTimeline: vi.fn(),
    stepMonth: vi.fn(),
    toggleShortcutsHelp: vi.fn(),
    closeModals: vi.fn(),
  };
}

describe("creative studio hotkey dispatcher", () => {
  it("routes tool selection, brush resizing, Zen mode, and 2D/3D toggle", () => {
    const h = makeHandlers();

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "1" }), h)).toBe(true);
    expect(h.selectTool).toHaveBeenCalledWith("raise");

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "6" }), h)).toBe(true);
    expect(h.selectTool).toHaveBeenCalledWith("mountain_ridge");

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "v" }), h)).toBe(true);
    expect(h.selectTool).toHaveBeenCalledWith("inspect");

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "]" }), h)).toBe(true);
    expect(h.adjustBrushRadius).toHaveBeenCalledWith(1.25);

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "Tab" }), h)).toBe(true);
    expect(h.toggleZenMode).toHaveBeenCalledTimes(1);

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "g" }), h)).toBe(true);
    expect(h.toggleViewMode).toHaveBeenCalledTimes(1);
  });

  it("handles Cmd/Ctrl shortcuts for simulate, undo, and redo", () => {
    const h = makeHandlers();

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "Enter", metaKey: true }), h)).toBe(
      true,
    );
    expect(h.simulate).toHaveBeenCalledTimes(1);

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "z", metaKey: true }), h)).toBe(true);
    expect(h.undo).toHaveBeenCalledTimes(1);

    expect(
      dispatchHotkey(new KeyboardEvent("keydown", { key: "z", metaKey: true, shiftKey: true }), h),
    ).toBe(true);
    expect(h.redo).toHaveBeenCalledTimes(1);
  });

  it("ignores hotkeys when focus is inside an input element", () => {
    const h = makeHandlers();
    const input = document.createElement("input");
    const ev = new KeyboardEvent("keydown", { key: "g" });
    Object.defineProperty(ev, "target", { value: input });

    expect(dispatchHotkey(ev, h)).toBe(false);
    expect(h.toggleViewMode).not.toHaveBeenCalled();
  });
});
