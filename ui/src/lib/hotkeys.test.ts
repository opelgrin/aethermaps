import { describe, expect, it, vi } from "vitest";

import { dispatchHotkey, forwardMenuEditToTextField } from "./hotkeys";
import type { HotkeyHandlers } from "./hotkeys";

function makeHandlers(): HotkeyHandlers {
  return {
    selectTool: vi.fn(),
    toggleLastBrush: vi.fn(),
    adjustBrushRadius: vi.fn(),
    toggleZenMode: vi.fn(),
    toggleErosionPopover: vi.fn(),
    toggleLayersPopover: vi.fn(),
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
  it("distinguishes Preferences from stepping back one month", () => {
    const h = { ...makeHandlers(), preferences: vi.fn() };
    for (const modifier of [{ ctrlKey: true }, { metaKey: true }]) {
      const shortcut = new KeyboardEvent("keydown", { key: ",", ...modifier });
      expect(dispatchHotkey(shortcut, h)).toBe(true);
      expect(dispatchHotkey(shortcut, makeHandlers())).toBe(false);
    }
    expect(h.preferences).toHaveBeenCalledTimes(2);
    expect(h.stepMonth).not.toHaveBeenCalled();
    dispatchHotkey(new KeyboardEvent("keydown", { key: "," }), h);
    expect(h.stepMonth).toHaveBeenCalledWith(-1);
  });

  it("offers plate editing only where it is available", () => {
    const press = (key: string, h: HotkeyHandlers) =>
      dispatchHotkey(new KeyboardEvent("keydown", { key }), h);
    expect(press("t", makeHandlers())).toBe(false);
    for (const key of ["a", "c", "s", "j"]) expect(press(key, makeHandlers())).toBe(false);
    const selectPlateTool = vi.fn();
    const h = { ...makeHandlers(), editPlates: vi.fn(), selectPlateTool };
    for (const key of ["t", "a", "c", "s", "j"]) expect(press(key, h)).toBe(true);
    expect(h.editPlates).toHaveBeenCalledTimes(1);
    expect(selectPlateTool.mock.calls).toEqual([["add"], ["continent"], ["split"], ["join"]]);
  });

  it("takes up the tools of the realms while they are open", () => {
    const press = (key: string, h: HotkeyHandlers) =>
      dispatchHotkey(new KeyboardEvent("keydown", { key }), h);
    for (const key of ["m", "h"]) expect(press(key, makeHandlers())).toBe(false);
    const selectRealmTool = vi.fn();
    const h = { ...makeHandlers(), selectRealmTool };
    for (const key of ["a", "m", "h", "j"]) expect(press(key, h)).toBe(true);
    expect(press("c", h)).toBe(false);
    expect(selectRealmTool.mock.calls).toEqual([["add"], ["move"], ["hand_over"], ["join"]]);
  });

  it("opens the realms only where there are some or some can be made", () => {
    const press = (h: HotkeyHandlers) =>
      dispatchHotkey(new KeyboardEvent("keydown", { key: "k" }), h);
    expect(press(makeHandlers())).toBe(false);
    const toggleRealms = vi.fn();
    expect(press({ ...makeHandlers(), toggleRealms })).toBe(true);
    expect(toggleRealms).toHaveBeenCalledOnce();
  });

  it("takes a tool up once while its key is held, but keeps resizing", () => {
    const h = makeHandlers();
    const hold = (key: string) => {
      for (const repeat of [false, true, true]) {
        expect(dispatchHotkey(new KeyboardEvent("keydown", { key, repeat }), h)).toBe(true);
      }
    };
    hold("1");
    expect(h.selectTool).toHaveBeenCalledTimes(1);
    hold("]");
    expect(h.adjustBrushRadius).toHaveBeenCalledTimes(3);
  });

  it("routes tool selection, brush resizing, Zen mode, and 2D/3D toggle", () => {
    const h = makeHandlers();

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "1" }), h)).toBe(true);
    expect(h.selectTool).toHaveBeenCalledWith("raise");

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "6" }), h)).toBe(true);
    expect(h.selectTool).toHaveBeenCalledWith("mountain_ridge");

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "7" }), h)).toBe(true);
    expect(h.selectTool).toHaveBeenCalledWith("erode");

    expect(dispatchHotkey(new KeyboardEvent("keydown", { key: "e" }), h)).toBe(true);
    expect(h.toggleErosionPopover).toHaveBeenCalledTimes(1);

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

describe("forwardMenuEditToTextField", () => {
  function withExecCommandSpy(run: (spy: ReturnType<typeof vi.fn>) => void): void {
    // jsdom does not implement execCommand, so install a stub for the duration of the test.
    const spy = vi.fn(() => true);
    Object.defineProperty(document, "execCommand", { value: spy, configurable: true });
    try {
      run(spy);
    } finally {
      Reflect.deleteProperty(document, "execCommand");
    }
  }

  it("leaves terrain undo to the caller when no text field is focused", () => {
    withExecCommandSpy((spy) => {
      const canvas = document.createElement("canvas");
      expect(forwardMenuEditToTextField("undo", canvas, true)).toBe(false);
      expect(forwardMenuEditToTextField("redo", null, true)).toBe(false);
      expect(spy).not.toHaveBeenCalled();
    });
  });

  it("replays undo/redo into a focused text field on macOS", () => {
    withExecCommandSpy((spy) => {
      const input = document.createElement("input");
      expect(forwardMenuEditToTextField("undo", input, true)).toBe(true);
      expect(forwardMenuEditToTextField("redo", input, true)).toBe(true);
      expect(spy.mock.calls).toEqual([["undo"], ["redo"]]);
    });
  });

  it("claims the event without replaying it on other platforms", () => {
    withExecCommandSpy((spy) => {
      const textarea = document.createElement("textarea");
      expect(forwardMenuEditToTextField("undo", textarea, false)).toBe(true);
      expect(spy).not.toHaveBeenCalled();
    });
  });
});
