import { useEffect, useRef } from "react";

import type { EngineBridge } from "../bridge";
import { forwardMenuEditToTextField } from "../lib/hotkeys";
import { listenUntilCleanup } from "../lib/listenUntilCleanup";
import { PLATFORM } from "../lib/platform";

/** What the app can do from the keyboard and from the native menu alike. */
export interface AppCommands {
  preferences: () => void;
  newProject: () => void;
  openProject: () => void;
  saveProject: () => void;
  saveProjectAs: () => void;
  exportPack: () => void;
  undo: () => void;
  redo: () => void;
  simulate: () => void;
  toggleViewMode: () => void;
}

interface MenuCommands extends AppCommands {
  toggleZenMode: () => void;
  showShortcuts: () => void;
}

function runMenuAction(actionId: string, commands: MenuCommands): void {
  const edit = (command: "undo" | "redo") => {
    if (!forwardMenuEditToTextField(command, document.activeElement, PLATFORM === "macos")) {
      commands[command]();
    }
  };
  const actions: Readonly<Record<string, () => void>> = {
    "app.preferences": commands.preferences,
    "file.new": commands.newProject,
    "file.open": commands.openProject,
    "file.save": commands.saveProject,
    "file.save_as": commands.saveProjectAs,
    "file.export": commands.exportPack,
    "edit.undo": () => edit("undo"),
    "edit.redo": () => edit("redo"),
    "world.simulate": commands.simulate,
    "view.toggle_globe": commands.toggleViewMode,
    "view.toggle_zen": commands.toggleZenMode,
    "help.shortcuts": commands.showShortcuts,
  };
  actions[actionId]?.();
}

/** Runs commands picked in the native menu of the desktop app while `enabled`. */
export function useNativeMenu(bridge: EngineBridge, commands: MenuCommands, enabled: boolean): void {
  // One subscription for good; the latest commands are synced after each render.
  const latestRef = useRef({ commands, enabled });
  useEffect(() => {
    latestRef.current = { commands, enabled };
  });
  useEffect(
    () =>
      listenUntilCleanup((isActive) =>
        bridge.onNativeMenuAction?.((actionId) => {
          const latest = latestRef.current;
          if (isActive() && latest.enabled) runMenuAction(actionId, latest.commands);
        }),
      ),
    [bridge],
  );
}
