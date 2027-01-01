import type { BrushFalloff, BrushKind, BrushLock, ErosionBrushMode } from "../bridge";
import type { PlateTool } from "./plates";
import { matchShortcut } from "./shortcuts";
import type { ShortcutId } from "./shortcuts";

export type { BrushFalloff };
export type ActiveTool = "inspect" | BrushKind;

export interface BrushSettings {
  radiusKm: number;
  strength: number;
  falloff: BrushFalloff;
  lock: BrushLock;
  targetElevationM: number;
  erosionMode: ErosionBrushMode;
}

/** Limits of the brush radius (`km`). The user sees and sets its width. */
export const BRUSH_RADIUS_KM = { min: 40, max: 1800 } as const;

export const DEFAULT_BRUSH_SETTINGS: BrushSettings = {
  radiusKm: 350,
  strength: 0.45,
  falloff: "smooth",
  lock: "none",
  targetElevationM: 1200,
  erosionMode: "combined",
};

export interface ShortcutEntry {
  /** Plain keys that read the same on every platform, or modifier shortcuts to format. */
  keys: string | readonly ShortcutId[];
  label: string;
  category: "Tools" | "Navigation & Panels" | "Simulation & Timeline";
}

export const SHORTCUT_GUIDE: readonly ShortcutEntry[] = [
  { keys: "V", label: "Inspect / Hand tool", category: "Tools" },
  { keys: "B", label: "Toggle last sculpting brush", category: "Tools" },
  { keys: "1 – 7", label: "Select brush (Raise, Lower, Altitude, Flatten, Smooth, Ridge, Erode)", category: "Tools" },
  { keys: "E", label: "Toggle Global Erosion popover", category: "Tools" },
  { keys: "T", label: "Edit plates (worlds built from plates and blank oceans)", category: "Tools" },
  { keys: "A / C / S / J", label: "Add a plate, paint a continent, split or join plates while editing plates", category: "Tools" },
  { keys: "R", label: "New regional map: draw a frame on the map or globe", category: "Tools" },
  { keys: "K", label: "Edit realms: cities, routes, provinces, and realms", category: "Tools" },
  { keys: "A / M / H / J", label: "Add or move a city, assign or join provinces while editing realms", category: "Tools" },
  { keys: "[ / ]", label: "Decrease / Increase brush width", category: "Tools" },
  { keys: "Space / Right-drag", label: "Pan the map or turn the globe while brushing", category: "Tools" },
  { keys: "Tab", label: "Zen mode (collapse / restore panels)", category: "Navigation & Panels" },
  { keys: "L / I", label: "Toggle Layers popover / Inspector & Planet panel", category: "Navigation & Panels" },
  { keys: "G", label: "Toggle 2D Map / 3D Globe", category: "Navigation & Panels" },
  { keys: "+ / - / 0", label: "Zoom in, zoom out, reset camera", category: "Navigation & Panels" },
  { keys: ["world.simulate"], label: "Simulate climate & hydrology", category: "Simulation & Timeline" },
  { keys: ["edit.undo", "edit.redo"], label: "Undo / Redo terrain, plate, or realm edit", category: "Simulation & Timeline" },
  { keys: ["file.new", "file.open", "file.save"], label: "New, Open, or Save .aether project", category: "Simulation & Timeline" },
  { keys: ["file.export"], label: "Open Creator & Game-Dev Export Pack", category: "Simulation & Timeline" },
  { keys: "P / , / .", label: "Play-pause / step 12-month timeline", category: "Simulation & Timeline" },
  { keys: ["app.preferences"], label: "Preferences", category: "Navigation & Panels" },
  { keys: "?", label: "Show keyboard shortcuts", category: "Navigation & Panels" },
];

export const BRUSH_TOOL_ORDER: readonly {
  kind: BrushKind;
  label: string;
  shortLabel: string;
  hotkey: string;
  description: string;
}[] = [
  {
    kind: "raise",
    label: "Raise Terrain",
    shortLabel: "Raise",
    hotkey: "1",
    description: "Elevate land or seabed smoothly inside the brush",
  },
  {
    kind: "lower",
    label: "Lower Terrain",
    shortLabel: "Lower",
    hotkey: "2",
    description: "Carve valleys, basins, or ocean trenches",
  },
  {
    kind: "set_altitude",
    label: "Set Altitude",
    shortLabel: "Altitude",
    hotkey: "3",
    description: "Blend terrain toward a target elevation in meters",
  },
  {
    kind: "flatten",
    label: "Flatten / Plateau",
    shortLabel: "Flatten",
    hotkey: "4",
    description: "Level terrain toward the brush center altitude",
  },
  {
    kind: "smooth",
    label: "Smooth Relief",
    shortLabel: "Smooth",
    hotkey: "5",
    description: "Soften steep slopes and jagged ridgelines",
  },
  {
    kind: "mountain_ridge",
    label: "Mountain Ridge",
    shortLabel: "Ridge",
    hotkey: "6",
    description: "Stamp ridged multifractal mountain chains",
  },
  {
    kind: "erode",
    label: "Erode Terrain",
    shortLabel: "Erode",
    hotkey: "7",
    description: "Carve hydraulic gullies and soften steep slopes into talus aprons",
  },
];

/** Tools of the plate editor that change something, in the order they are offered. */
export const PLATE_TOOL_ORDER = [
  {
    tool: "add",
    label: "Add Ocean Plate",
    hotkey: "A",
    description: "Click open ocean to split off a new plate there",
  },
  {
    tool: "continent",
    label: "Paint Continent",
    hotkey: "C",
    description:
      "Paint where land goes, or click for a round continent. Paint on from its coast to extend it",
  },
  {
    tool: "split",
    label: "Split Plate",
    hotkey: "S",
    description: "Drag a line across a plate to break it in two, continent and all",
  },
  {
    tool: "join",
    label: "Join Plates",
    hotkey: "J",
    description: "Click two neighbouring plates to make them one",
  },
] as const satisfies readonly {
  tool: PlateTool;
  label: string;
  hotkey: string;
  description: string;
}[];

/** Tools of the Realms task; `select` is the hand. */
export type RealmTool = "select" | "add" | "move" | "hand_over" | "join";

/** Tools that change the political map, in the order they are offered. */
export const REALM_TOOL_ORDER = [
  {
    tool: "add",
    label: "Add City",
    hotkey: "A",
    description: "Click land to found a city there",
  },
  {
    tool: "move",
    label: "Move City",
    hotkey: "M",
    description: "Click a city, then where it should be",
  },
  {
    tool: "hand_over",
    label: "Assign Provinces",
    hotkey: "H",
    description: "Click a realm, then the provinces to assign to it or release",
  },
  {
    tool: "join",
    label: "Join Provinces",
    hotkey: "J",
    description: "Click the province to keep, then those to join to it",
  },
] as const satisfies readonly {
  tool: RealmTool;
  label: string;
  hotkey: string;
  description: string;
}[];

export interface HotkeyHandlers {
  selectTool: (tool: ActiveTool) => void;
  toggleLastBrush: () => void;
  adjustBrushRadius: (deltaScale: number) => void;
  toggleZenMode: () => void;
  toggleErosionPopover?: () => void;
  /** Starts the plate editor; absent where it cannot start. */
  editPlates?: () => void;
  /** Starts or ends picking the place of a regional map; absent where there is none to make. */
  toggleRegionTool?: () => void;
  /** Opens or closes the realms; absent where there are none and none can be made. */
  toggleRealms?: () => void;
  /** Only present while plates are being edited. */
  selectPlateTool?: (tool: PlateTool) => void;
  /** Only present in the Realms task. */
  selectRealmTool?: (tool: RealmTool) => void;
  toggleLayersPopover: () => void;
  toggleRightPanel: () => void;
  toggleViewMode: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  resetView: () => void;
  simulate: () => void;
  undo: () => void;
  redo: () => void;
  togglePlayTimeline: () => void;
  stepMonth: (delta: -1 | 1) => void;
  toggleShortcutsHelp: () => void;
  closeModals: () => void;
  preferences?: () => void;
  newProject?: () => void;
  openProject?: () => void;
  saveProject?: () => void;
  saveProjectAs?: () => void;
  exportPack?: () => void;
}

/** Keys whose meaning depends on whether terrain or plates are being edited. */
export type ToolHotkeys = Pick<
  HotkeyHandlers,
  | "selectTool"
  | "toggleLastBrush"
  | "adjustBrushRadius"
  | "toggleZenMode"
  | "toggleErosionPopover"
  | "editPlates"
  | "toggleRegionTool"
  | "toggleRealms"
  | "selectPlateTool"
  | "selectRealmTool"
  | "toggleLayersPopover"
  | "toggleRightPanel"
  | "togglePlayTimeline"
  | "stepMonth"
>;

export function isEditableEventTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  const tag = target.tagName;
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    target.isContentEditable
  );
}

/**
 * Routes a native-menu Undo/Redo to the focused text field instead of the terrain history.
 *
 * On macOS the "Undo Terrain" ⌘Z accelerator swallows the key before WKWebView can apply its
 * own text undo, so we replay it as an editing command. Returns `true` when the focused element
 * is editable (the caller must then skip terrain undo/redo).
 */
export function forwardMenuEditToTextField(
  command: "undo" | "redo",
  activeElement: Element | null,
  isMac: boolean,
): boolean {
  if (!isEditableEventTarget(activeElement)) {
    return false;
  }
  if (isMac) {
    // Deprecated but still the only way to drive the native text-field undo stack in WebKit.
    document.execCommand(command);
  }
  return true;
}

/** Exhaustive over `ShortcutId`, so a new shortcut does not compile until it is routed. */
function shortcutHandler(id: ShortcutId, handlers: HotkeyHandlers): (() => void) | undefined {
  const routes: Record<ShortcutId, (() => void) | undefined> = {
    "app.preferences": handlers.preferences,
    "file.new": handlers.newProject,
    "file.open": handlers.openProject,
    "file.save": handlers.saveProject,
    "file.save_as": handlers.saveProjectAs,
    "file.export": handlers.exportPack,
    "edit.undo": handlers.undo,
    "edit.redo": handlers.redo,
    "world.simulate": handlers.simulate,
  };
  return routes[id];
}

/**
 * Pure keyboard event router so every creative shortcut is deterministic and unit-testable.
 * Returns `true` when the event matched and was handled.
 */
export function dispatchHotkey(event: KeyboardEvent, handlers: HotkeyHandlers): boolean {
  if (isEditableEventTarget(event.target)) {
    return false;
  }

  const key = event.key;
  const lower = key.toLowerCase();

  if (key === "Escape") {
    handlers.closeModals();
    return true;
  }

  const shortcut = matchShortcut(event);
  if (shortcut) {
    const handler = shortcutHandler(shortcut, handlers);
    handler?.();
    return handler !== undefined;
  }

  if (event.metaKey || event.ctrlKey || event.altKey) {
    return false;
  }

  if (key === "Tab") {
    handlers.toggleZenMode();
    return true;
  }

  if (key === "?" || (key === "/" && event.shiftKey)) {
    handlers.toggleShortcutsHelp();
    return true;
  }

  // These take something up or put it down again, which must not flicker while a key is held.
  if (event.repeat && /^[1-7abceghijklmrstv]$/.test(lower)) return true;

  switch (lower) {
    case "v":
      handlers.selectTool("inspect");
      return true;
    case "b":
      handlers.toggleLastBrush();
      return true;
    case "1":
      handlers.selectTool("raise");
      return true;
    case "2":
      handlers.selectTool("lower");
      return true;
    case "3":
      handlers.selectTool("set_altitude");
      return true;
    case "4":
      handlers.selectTool("flatten");
      return true;
    case "5":
      handlers.selectTool("smooth");
      return true;
    case "6":
      handlers.selectTool("mountain_ridge");
      return true;
    case "7":
      handlers.selectTool("erode");
      return true;
    case "e":
      if (handlers.toggleErosionPopover) {
        handlers.toggleErosionPopover();
        return true;
      }
      return false;
    case "t":
      handlers.editPlates?.();
      return handlers.editPlates !== undefined;
    case "r":
      handlers.toggleRegionTool?.();
      return handlers.toggleRegionTool !== undefined;
    case "k":
      handlers.toggleRealms?.();
      return handlers.toggleRealms !== undefined;
    case "[":
      handlers.adjustBrushRadius(event.shiftKey ? 0.92 : 0.8);
      return true;
    case "]":
      handlers.adjustBrushRadius(event.shiftKey ? 1.09 : 1.25);
      return true;
    case "l":
      handlers.toggleLayersPopover();
      return true;
    case "i":
      handlers.toggleRightPanel();
      return true;
    case "g":
      handlers.toggleViewMode();
      return true;
    case "=":
    case "+":
      handlers.zoomIn();
      return true;
    case "-":
    case "_":
      handlers.zoomOut();
      return true;
    case "0":
      handlers.resetView();
      return true;
    case "p":
      handlers.togglePlayTimeline();
      return true;
    case ",":
      handlers.stepMonth(-1);
      return true;
    case ".":
      handlers.stepMonth(1);
      return true;
    default: {
      const isOnKey = ({ hotkey }: { hotkey: string }) => hotkey.toLowerCase() === lower;
      const plateTool = handlers.selectPlateTool && PLATE_TOOL_ORDER.find(isOnKey);
      const realmTool = handlers.selectRealmTool && REALM_TOOL_ORDER.find(isOnKey);
      if (plateTool) handlers.selectPlateTool?.(plateTool.tool);
      else if (realmTool) handlers.selectRealmTool?.(realmTool.tool);
      return Boolean(plateTool ?? realmTool);
    }
  }
}
