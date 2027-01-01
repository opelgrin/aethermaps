import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const PLATFORMS = [
  {
    name: "macos",
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
    saveAll: "⌘N / ⌘O / ⌘S",
    redo: "⇧⌘Z",
    foreign: /Ctrl/,
  },
  {
    name: "windows",
    userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
    saveAll: "Ctrl+N / Ctrl+O / Ctrl+S",
    redo: "Ctrl+Y",
    foreign: /[⌘⇧]/,
  },
  {
    name: "linux",
    userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15",
    saveAll: "Ctrl+N / Ctrl+O / Ctrl+S",
    redo: "Ctrl+Shift+Z",
    foreign: /[⌘⇧]/,
  },
] as const;

describe("platform shortcut labels in UI modals", () => {
  let root: Root;
  let container: HTMLDivElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it.each(PLATFORMS)(
    "renders only $name notation in ShortcutsModal and WelcomeModal",
    async ({ userAgent, saveAll, redo, foreign }) => {
      vi.resetModules();
      vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(userAgent);
      const { ShortcutsModal } = await import("./ShortcutsModal");
      const { WelcomeModal } = await import("./WelcomeModal");
      await act(async () => {
        root.render(
          <>
            <WelcomeModal
              open
              engineLabel="v0"
              showOnStartup
              recentProjects={[]}
              isTauri={false}
              onToggleShowOnStartup={() => {}}
              onClose={() => {}}
              onOpenNewProject={() => {}}
              onOpenProject={() => {}}
              onOpenRecentPath={() => {}}
            />
            <ShortcutsModal open onClose={() => {}} />
          </>,
        );
      });
      const text = container.textContent ?? "";
      expect(text).toContain(saveAll);
      expect(text).toContain(redo);
      expect(text).not.toMatch(foreign);
    },
  );
});
