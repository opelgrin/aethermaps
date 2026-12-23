import type { BrushFalloff, BrushKind, BrushLock, ErosionBrushMode } from "../bridge";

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

export const DEFAULT_BRUSH_SETTINGS: BrushSettings = {
  radiusKm: 350,
  strength: 0.45,
  falloff: "smooth",
  lock: "none",
  targetElevationM: 1200,
  erosionMode: "combined",
};

export interface ShortcutEntry {
  keys: string;
  label: string;
  category: "Tools" | "Navigation & Panels" | "Simulation & Timeline";
}

export const SHORTCUT_GUIDE: readonly ShortcutEntry[] = [
  { keys: "V", label: "Inspect / Hand tool", category: "Tools" },
  { keys: "B", label: "Toggle last sculpting brush", category: "Tools" },
  { keys: "1 – 7", label: "Select brush (Raise, Lower, Altitude, Flatten, Smooth, Ridge, Erode)", category: "Tools" },
  { keys: "E", label: "Toggle Global Erosion popover", category: "Tools" },
  { keys: "[ / ]", label: "Decrease / Increase brush radius", category: "Tools" },
  { keys: "Space + Drag", label: "Temporary pan while brushing", category: "Tools" },
  { keys: "Tab", label: "Zen mode (collapse / restore panels)", category: "Navigation & Panels" },
  { keys: "L / I", label: "Toggle Layers popover / Inspector & Planet panel", category: "Navigation & Panels" },
  { keys: "G", label: "Toggle 2D Map / 3D Globe", category: "Navigation & Panels" },
  { keys: "+ / - / 0", label: "Zoom in, zoom out, reset camera", category: "Navigation & Panels" },
  { keys: "⌘↵ / Ctrl+↵", label: "Simulate climate & hydrology", category: "Simulation & Timeline" },
  { keys: "⌘Z / ⇧⌘Z", label: "Undo / Redo terrain edit", category: "Simulation & Timeline" },
  { keys: "⌘N / ⌘O / ⌘S", label: "New, Open, or Save .aether project", category: "Simulation & Timeline" },
  { keys: "⇧⌘E", label: "Open Creator & Game-Dev Export Pack", category: "Simulation & Timeline" },
  { keys: "P / , / .", label: "Play-pause / step 12-month timeline", category: "Simulation & Timeline" },
  { keys: "Ctrl/⌘ + ,", label: "Preferences", category: "Navigation & Panels" },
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
    description: "Elevate land or seabed smoothly inside brush radius",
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

export interface HotkeyHandlers {
  selectTool: (tool: ActiveTool) => void;
  toggleLastBrush: () => void;
  adjustBrushRadius: (deltaScale: number) => void;
  toggleZenMode: () => void;
  toggleErosionPopover?: () => void;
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

/**
 * Pure keyboard event router so every creative shortcut is deterministic and unit-testable.
 * Returns `true` when the event matched and was handled.
 */
export function dispatchHotkey(event: KeyboardEvent, handlers: HotkeyHandlers): boolean {
  if (isEditableEventTarget(event.target)) {
    return false;
  }

  const mod = event.metaKey || event.ctrlKey;
  const key = event.key;
  const lower = key.toLowerCase();

  if (key === "Escape") {
    handlers.closeModals();
    return true;
  }

  if (mod && key === "Enter") {
    handlers.simulate();
    return true;
  }

  if (mod && lower === "z") {
    if (event.shiftKey) {
      handlers.redo();
    } else {
      handlers.undo();
    }
    return true;
  }

  if (mod && key === "," && !event.altKey && !event.shiftKey && handlers.preferences) {
    handlers.preferences();
    return true;
  }

  if (mod && lower === "n" && handlers.newProject) {
    handlers.newProject();
    return true;
  }

  if (mod && lower === "o" && handlers.openProject) {
    handlers.openProject();
    return true;
  }

  if (mod && lower === "s" && handlers.saveProject) {
    if (event.shiftKey && handlers.saveProjectAs) {
      handlers.saveProjectAs();
    } else {
      handlers.saveProject();
    }
    return true;
  }

  if (mod && event.shiftKey && lower === "e" && handlers.exportPack) {
    handlers.exportPack();
    return true;
  }

  if (mod && lower === "y") {
    handlers.redo();
    return true;
  }

  if (mod || event.altKey) {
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
    default:
      return false;
  }
}
