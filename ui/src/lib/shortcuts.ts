import { PLATFORM } from "./platform";
import type { Platform } from "./platform";
import bindings from "./shortcuts.json";

/**
 * Modifier shortcuts, keyed by native-menu action id.
 *
 * `shortcuts.json` is the only definition: the desktop shell embeds it for its menu accelerators
 * (`src-tauri/src/shortcuts.rs`), and both the labels and the key matching below derive from it.
 */
export type ShortcutId = keyof typeof bindings;

export const SHORTCUT_IDS = Object.keys(bindings) as ShortcutId[];

interface ShortcutBinding {
  /** Tauri accelerator syntax, e.g. `CmdOrCtrl+Shift+S`. */
  keys: string;
  /** Replaces `keys` on Windows. */
  windows?: string;
}

interface Chord {
  shift: boolean;
  /** `KeyboardEvent.key`, lowercased. */
  key: string;
}

const BINDINGS: Readonly<Record<ShortcutId, ShortcutBinding>> = bindings;

/** Accelerator key names that differ from `KeyboardEvent.key`. */
const NAMED_KEYS: Readonly<Record<string, string>> = { Comma: ",", Return: "enter" };

/** Every binding is Cmd/Ctrl + optional Shift + one key; anything else is a definition error. */
function parseAccelerator(accelerator: string): Chord {
  const match = /^(?:CmdOrCtrl|Ctrl)\+(Shift\+)?([A-Z]|Comma|Return)$/.exec(accelerator);
  const key = match?.[2];
  if (!match || !key) {
    throw new Error(`Unsupported accelerator in shortcuts.json: ${accelerator}`);
  }
  return { shift: match[1] !== undefined, key: NAMED_KEYS[key] ?? key.toLowerCase() };
}

/** Text shown to the user, following the platform's own notation (`⇧⌘S` or `Ctrl+Shift+S`). */
export function shortcutLabel(id: ShortcutId, platform: Platform = PLATFORM): string {
  const { keys, windows } = BINDINGS[id];
  const { shift, key } = parseAccelerator(platform === "windows" ? (windows ?? keys) : keys);
  if (platform === "macos") {
    return `${shift ? "⇧" : ""}⌘${key === "enter" ? "↵" : key.toUpperCase()}`;
  }
  return `Ctrl+${shift ? "Shift+" : ""}${key === "enter" ? "Enter" : key.toUpperCase()}`;
}

const CHORDS = SHORTCUT_IDS.flatMap((id) => {
  const { keys, windows } = BINDINGS[id];
  return [keys, windows]
    .filter((accelerator) => accelerator !== undefined)
    .map((accelerator) => ({ id, ...parseAccelerator(accelerator) }));
});

/**
 * Finds the shortcut a key event triggers. Deliberately lenient about platform: Cmd and Ctrl are
 * interchangeable and every platform's variant is accepted everywhere.
 */
export function matchShortcut(event: KeyboardEvent): ShortcutId | null {
  if (!(event.metaKey || event.ctrlKey) || event.altKey) {
    return null;
  }
  const key = event.key.toLowerCase();
  return CHORDS.find((c) => c.key === key && c.shift === event.shiftKey)?.id ?? null;
}
