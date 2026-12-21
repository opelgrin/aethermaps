import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { createEngineBridge, getRuntimeMode } from "./bridge";
import type { BrushKind, LayerId, ViewportBookmark } from "./bridge";
import { BrushOptionsBar } from "./components/BrushOptionsBar";
import { CellInspectorPanel } from "./components/CellInspectorPanel";
import { ExportModal } from "./components/ExportModal";
import { LayerSwitcherPopover } from "./components/LayerSwitcherPopover";
import { NewWorldModal } from "./components/NewWorldModal";
import { ShortcutsModal } from "./components/ShortcutsModal";
import { TelemetryFooter } from "./components/TelemetryFooter";
import type { TelemetryFooterHandle } from "./components/TelemetryFooter";
import { TimelineBar } from "./components/TimelineBar";
import { ToolRail } from "./components/ToolRail";
import { SimProgressCard } from "./components/SimProgressCard";
import { TopBar } from "./components/TopBar";
import { WebGLMapCanvas } from "./components/WebGLMapCanvas";
import type { HoverSample, WebGLMapCanvasHandle } from "./components/WebGLMapCanvas";
import { WelcomeModal } from "./components/WelcomeModal";
import { usePanelLayout } from "./hooks/usePanelLayout";
import { useWorldSession } from "./hooks/useWorldSession";
import {
  DEFAULT_BRUSH_SETTINGS,
  dispatchHotkey,
  forwardMenuEditToTextField,
  isEditableEventTarget,
} from "./lib/hotkeys";
import type { ActiveTool, BrushSettings } from "./lib/hotkeys";
import {
  applyThemePreference,
  persistThemePreference,
  readStoredThemePreference,
  resolveTheme,
} from "./lib/theme";
import type { ResolvedTheme, ThemePreference } from "./lib/theme";
import type { ViewMode } from "./webgl/types";

const SHOW_WELCOME_STORAGE_KEY = "aethermaps.showWelcome";
const IS_MAC = typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent);

function readShowWelcome(): boolean {
  try {
    const params = new URLSearchParams(window.location.search);
    if (params.get("skipWelcome") === "1") return false;
    return window.localStorage.getItem(SHOW_WELCOME_STORAGE_KEY) !== "false";
  } catch {
    return true;
  }
}

export function App() {
  const bridge = useMemo(() => createEngineBridge(), []);
  const runtimeMode = useMemo(() => getRuntimeMode(), []);
  const canvasHandleRef = useRef<WebGLMapCanvasHandle | null>(null);
  const telemetryFooterRef = useRef<TelemetryFooterHandle | null>(null);
  const projectFileInputRef = useRef<HTMLInputElement | null>(null);

  const layout = usePanelLayout();
  const {
    layersPopoverOpen,
    toggleLayersPopover,
    closeLayersPopover,
    toggleRightPanel,
    openInspectorPanel,
    closeRightPanel,
    toggleZenMode,
    startRightResize,
    resetRightWidth,
  } = layout;

  // Modals, menus & tool state
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [welcomeOpen, setWelcomeOpen] = useState<boolean>(() => readShowWelcome());
  const [showWelcomeOnStartup, setShowWelcomeOnStartup] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem(SHOW_WELCOME_STORAGE_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [newWorldOpen, setNewWorldOpen] = useState(false);
  const [newWorldInitialTab, setNewWorldInitialTab] = useState<
    "procedural" | "import" | "blank"
  >("procedural");
  const [exportOpen, setExportOpen] = useState(false);
  const [appMenuOpen, setAppMenuOpen] = useState(false);
  const [bookmarksMenuOpen, setBookmarksMenuOpen] = useState(false);

  const [viewMode, setViewMode] = useState<ViewMode>("2d");
  const [activeTool, setActiveTool] = useState<ActiveTool>("inspect");
  const [lastBrush, setLastBrush] = useState<BrushKind>("raise");
  const [brushSettings, setBrushSettings] = useState<BrushSettings>(DEFAULT_BRUSH_SETTINGS);
  const [spacePanActive, setSpacePanActive] = useState(false);
  const [toastMessage, setToastMessage] = useState<string | null>(null);
  const [themePref, setThemePref] = useState<ThemePreference>(() => readStoredThemePreference());
  const [resolvedTheme, setResolvedTheme] = useState<ResolvedTheme>(() =>
    resolveTheme(readStoredThemePreference()),
  );

  useEffect(() => {
    applyThemePreference(themePref);
    if (themePref !== "system" || typeof window.matchMedia !== "function") {
      return;
    }
    const mq = window.matchMedia("(prefers-color-scheme: light)");
    const onChange = () => setResolvedTheme(applyThemePreference("system"));
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [themePref]);

  const toggleTheme = useCallback(() => {
    const next: ResolvedTheme = resolvedTheme === "dark" ? "light" : "dark";
    persistThemePreference(next);
    setThemePref(next);
    setResolvedTheme(applyThemePreference(next));
  }, [resolvedTheme]);

  const showToast = useCallback((msg: string) => setToastMessage(msg), []);
  useEffect(() => {
    if (!toastMessage) return;
    const timer = window.setTimeout(() => setToastMessage(null), 2400);
    return () => window.clearTimeout(timer);
  }, [toastMessage]);

  const session = useWorldSession({
    bridge,
    runtimeMode,
    canvasHandleRef,
    activeTool,
    brushSettings,
    onOpenInspector: openInspectorPanel,
    onCloseInspector: closeRightPanel,
    onShowToast: showToast,
  });
  // `session` is a fresh object every render; depend on its stable callbacks/values instead so
  // memoized panels, the timeline and the global key listeners don't churn on every App render.
  const {
    handleOpenProject: openProjectInSession,
    handleOpenProjectPath: openProjectPathInSession,
    handleSaveProject: saveProjectInSession,
    confirmDiscardIfDirty,
    handleSelectMonth,
    handleInspectPoint,
    handleSimulate,
    handleUndo,
    handleRedo,
    handleSelectLayer,
    handleRenameWorld,
    handleDeleteBookmark,
    setTimelinePlaying,
  } = session;
  const hasSimulation = Boolean(session.meta?.has_simulation);
  const { selectedMonth, timelinePlaying } = session;

  const handleToggleShowWelcome = useCallback((show: boolean) => {
    setShowWelcomeOnStartup(show);
    try {
      window.localStorage.setItem(SHOW_WELCOME_STORAGE_KEY, show ? "true" : "false");
    } catch {
      // Ignore restricted storage environments.
    }
  }, []);

  const handleOpenProject = useCallback(() => {
    setAppMenuOpen(false);
    void openProjectInSession(() => projectFileInputRef.current?.click());
  }, [openProjectInSession]);

  const handleSaveProject = useCallback(
    (forceSaveAs = false) => {
      setAppMenuOpen(false);
      void saveProjectInSession(forceSaveAs);
    },
    [saveProjectInSession],
  );

  const selectTool = useCallback((tool: ActiveTool) => {
    setActiveTool(tool);
    if (tool !== "inspect") {
      setLastBrush(tool);
      setViewMode("2d");
    }
  }, []);

  const handleSelectMonthStopped = useCallback(
    (month: number | null) => {
      setTimelinePlaying(false);
      void handleSelectMonth(month);
    },
    [handleSelectMonth, setTimelinePlaying],
  );

  const toggleTimelinePlaying = useCallback(
    () => setTimelinePlaying((p) => !p),
    [setTimelinePlaying],
  );

  const handleHover = useCallback((sample: HoverSample | null) => {
    telemetryFooterRef.current?.setHoverSample(sample);
  }, []);

  const handleSelectPoint = useCallback(
    (lat: number, lon: number) => {
      void handleInspectPoint(lat, lon);
    },
    [handleInspectPoint],
  );

  // Stable handlers for memoized chrome (inline arrows would defeat their React.memo)
  const openNewProject = useCallback(() => {
    setNewWorldInitialTab("procedural");
    setNewWorldOpen(true);
  }, []);
  const openExport = useCallback(() => setExportOpen(true), []);
  const openWelcome = useCallback(() => setWelcomeOpen(true), []);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  const renameWorld = useCallback(
    (name: string) => void handleRenameWorld(name),
    [handleRenameWorld],
  );
  const deleteBookmark = useCallback(
    (id: string) => void handleDeleteBookmark(id),
    [handleDeleteBookmark],
  );
  const simulate = useCallback(() => void handleSimulate(), [handleSimulate]);
  const selectLayer = useCallback(
    (layer: LayerId) => void handleSelectLayer(layer),
    [handleSelectLayer],
  );

  const handleJumpToBookmark = useCallback((bm: ViewportBookmark) => {
    setViewMode("2d");
    canvasHandleRef.current?.jumpToBookmark(bm);
  }, []);

  // Global creative-studio hotkeys + Spacebar temporary pan override
  useEffect(() => {
    const isTauri = runtimeMode === "tauri";
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code === "Space" && !isEditableEventTarget(event.target)) {
        event.preventDefault();
        setSpacePanActive(true);
        return;
      }

      // In Tauri desktop, native OS menu accelerators handle Cmd+N/O/S/Shift+E/Z/Enter directly.
      const noop = () => {};
      const handled = dispatchHotkey(event, {
        selectTool,
        toggleLastBrush: () => {
          setActiveTool((prev) => {
            if (prev === "inspect") {
              setViewMode("2d");
              return lastBrush;
            }
            return "inspect";
          });
        },
        adjustBrushRadius: (scale) => {
          setBrushSettings((prev) => ({
            ...prev,
            radiusKm: Math.max(40, Math.min(1800, Math.round((prev.radiusKm * scale) / 10) * 10)),
          }));
        },
        toggleZenMode,
        toggleLayersPopover,
        toggleRightPanel,
        toggleViewMode: () => setViewMode((m) => (m === "2d" ? "3d" : "2d")),
        zoomIn: () => canvasHandleRef.current?.zoomIn(),
        zoomOut: () => canvasHandleRef.current?.zoomOut(),
        resetView: () => canvasHandleRef.current?.resetCamera(),
        simulate: isTauri ? noop : simulate,
        undo: isTauri ? noop : handleUndo,
        redo: isTauri ? noop : handleRedo,
        togglePlayTimeline: () => {
          if (hasSimulation) {
            toggleTimelinePlaying();
          }
        },
        stepMonth: (delta) => {
          if (!hasSimulation) return;
          setTimelinePlaying(false);
          const cur = selectedMonth ?? 0;
          const next = (cur + delta + 12) % 12;
          void handleSelectMonth(next);
        },
        toggleShortcutsHelp: () => setShortcutsOpen((o) => !o),
        newProject: isTauri ? undefined : () => setNewWorldOpen(true),
        openProject: isTauri ? undefined : handleOpenProject,
        saveProject: isTauri ? undefined : () => handleSaveProject(false),
        saveProjectAs: isTauri ? undefined : () => handleSaveProject(true),
        exportPack: isTauri ? undefined : () => setExportOpen(true),
        closeModals: () => {
          if (welcomeOpen) {
            setWelcomeOpen(false);
          } else if (exportOpen) {
            setExportOpen(false);
          } else if (newWorldOpen) {
            setNewWorldOpen(false);
          } else if (shortcutsOpen) {
            setShortcutsOpen(false);
          } else if (appMenuOpen) {
            setAppMenuOpen(false);
          } else if (bookmarksMenuOpen) {
            setBookmarksMenuOpen(false);
          } else if (layersPopoverOpen) {
            closeLayersPopover();
          } else if (activeTool !== "inspect") {
            setActiveTool("inspect");
          }
        },
      });

      if (handled) {
        event.preventDefault();
      }
    };

    const onKeyUp = (event: KeyboardEvent) => {
      if (event.code === "Space") {
        setSpacePanActive(false);
      }
    };
    const onBlur = () => setSpacePanActive(false);

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, [
    activeTool,
    appMenuOpen,
    bookmarksMenuOpen,
    exportOpen,
    handleOpenProject,
    handleRedo,
    handleSaveProject,
    handleSelectMonth,
    handleUndo,
    hasSimulation,
    lastBrush,
    layersPopoverOpen,
    newWorldOpen,
    runtimeMode,
    selectTool,
    selectedMonth,
    setTimelinePlaying,
    shortcutsOpen,
    simulate,
    closeLayersPopover,
    toggleLayersPopover,
    toggleRightPanel,
    toggleTimelinePlaying,
    toggleZenMode,
    welcomeOpen,
  ]);

  // Single-subscription native OS menu handler in Tauri desktop (latest handler synced in effect)
  const menuActionHandlerRef = useRef<(actionId: string) => void>(() => {});
  useEffect(() => {
    menuActionHandlerRef.current = (actionId: string) => {
      switch (actionId) {
        case "file.new":
          setNewWorldOpen(true);
          break;
        case "file.open":
          handleOpenProject();
          break;
        case "file.save":
          handleSaveProject(false);
          break;
        case "file.save_as":
          handleSaveProject(true);
          break;
        case "file.export":
          setExportOpen(true);
          break;
        case "edit.undo":
          if (!forwardMenuEditToTextField("undo", document.activeElement, IS_MAC)) {
            handleUndo();
          }
          break;
        case "edit.redo":
          if (!forwardMenuEditToTextField("redo", document.activeElement, IS_MAC)) {
            handleRedo();
          }
          break;
        case "world.simulate":
          simulate();
          break;
        case "view.toggle_globe":
          setViewMode((m) => (m === "2d" ? "3d" : "2d"));
          break;
        case "view.toggle_zen":
          toggleZenMode();
          break;
        case "help.shortcuts":
          setShortcutsOpen(true);
          break;
        default:
          break;
      }
    };
  }, [handleOpenProject, handleRedo, handleSaveProject, handleUndo, simulate, toggleZenMode]);

  useEffect(() => {
    if (!bridge.onNativeMenuAction) return;
    let active = true;
    let unlisten: (() => void) | null = null;
    void bridge
      .onNativeMenuAction((actionId) => {
        if (active) {
          menuActionHandlerRef.current(actionId);
        }
      })
      .then((fn) => {
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge]);

  // Warn before closing tab/window with unsaved project changes (browser dev + Tauri desktop).
  useEffect(() => {
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (!session.projectDirty) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [session.projectDirty]);

  useEffect(() => {
    if (!bridge.onCloseRequested) return;
    let active = true;
    let unlisten: (() => void) | null = null;
    void bridge
      .onCloseRequested(() => confirmDiscardIfDirty("close AetherMaps"))
      .then((fn) => {
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge, confirmDiscardIfDirty]);

  // Handle `.aether` OS file-association opens (cold-launch CLI arg + warm macOS open-with).
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;

    const openOsPath = (path: string) => {
      if (!active) return;
      setWelcomeOpen(false);
      void openProjectPathInSession(path);
    };

    if (bridge.takeLaunchOpenPath) {
      void bridge.takeLaunchOpenPath().then((launchPath) => {
        if (launchPath) {
          openOsPath(launchPath);
        }
      });
    }

    if (bridge.onOpenFileRequest) {
      void bridge.onOpenFileRequest(openOsPath).then((fn) => {
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      });
    }

    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge, openProjectPathInSession]);

  const renderedLayer = session.loadedRaster?.layer ?? session.activeLayer;
  const showBrushBar = activeTool !== "inspect" && viewMode === "2d";

  const timelineElement = useMemo(
    () =>
      hasSimulation ? (
        <TimelineBar
          selectedMonth={selectedMonth}
          playing={timelinePlaying}
          onSelectMonth={handleSelectMonthStopped}
          onTogglePlay={toggleTimelinePlaying}
        />
      ) : null,
    [handleSelectMonthStopped, hasSimulation, selectedMonth, timelinePlaying, toggleTimelinePlaying],
  );

  const layerPopoverElement = useMemo(
    () => (
      <LayerSwitcherPopover
        hasSimulation={hasSimulation}
        activeLayer={session.activeLayer}
        overlays={session.overlays}
        onSelectLayer={selectLayer}
        onToggleOverlay={session.toggleOverlay}
        onClose={closeLayersPopover}
      />
    ),
    [closeLayersPopover, hasSimulation, selectLayer, session.activeLayer, session.overlays, session.toggleOverlay],
  );

  return (
    <div
      data-testid="app-shell"
      data-runtime={runtimeMode}
      className="flex h-full w-full flex-col bg-canvas text-ink"
    >
      {/* Hidden file input for opening .aether archives in browser / Playwright dev mode */}
      <input
        ref={projectFileInputRef}
        type="file"
        accept=".aether"
        data-testid="project-file-input"
        onChange={(e) =>
          void session.handleProjectFilePicked(e.target.files?.[0], () => {
            if (projectFileInputRef.current) {
              projectFileInputRef.current.value = "";
            }
          })
        }
        className="sr-only"
      />

      <TopBar
        meta={session.meta}
        runtimeMode={runtimeMode}
        projectDirty={session.projectDirty}
        canUndo={session.canUndo}
        canRedo={session.canRedo}
        viewMode={viewMode}
        simGrid={session.simGrid}
        simRunning={session.simRunning}
        simStale={session.simStale}
        isZen={layout.isZen}
        theme={resolvedTheme}
        appMenuOpen={appMenuOpen}
        bookmarksMenuOpen={bookmarksMenuOpen}
        onSetAppMenuOpen={setAppMenuOpen}
        onSetBookmarksMenuOpen={setBookmarksMenuOpen}
        onNewProject={openNewProject}
        onOpenProject={handleOpenProject}
        onSaveProject={handleSaveProject}
        onOpenExport={openExport}
        onOpenWelcome={openWelcome}
        onOpenShortcuts={openShortcuts}
        onRenameWorld={renameWorld}
        onUndo={handleUndo}
        onRedo={handleRedo}
        onSetViewMode={setViewMode}
        onSaveBookmark={session.handleSaveCurrentBookmark}
        onJumpToBookmark={handleJumpToBookmark}
        onDeleteBookmark={deleteBookmark}
        onChangeSimGrid={session.updateSimGrid}
        onSimulate={simulate}
        onToggleZen={toggleZenMode}
        onToggleTheme={toggleTheme}
      />

      {session.errorMessage && (
        <div
          role="alert"
          data-testid="error-banner"
          className="border-b border-danger-line bg-danger-soft px-4 py-1.5 text-xs text-danger"
        >
          {session.errorMessage}
        </div>
      )}

      {/* Full-Bleed WebGL2 Canvas with Floating Glassmorphic Studio Panels */}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        <WebGLMapCanvas
          ref={canvasHandleRef}
          viewMode={viewMode}
          activeTool={activeTool}
          brushRadiusKm={brushSettings.radiusKm}
          spacePanActive={spacePanActive}
          layer={renderedLayer}
          month={session.loadedRaster?.month ?? null}
          editWidth={session.elevation?.width ?? 0}
          editHeight={session.elevation?.height ?? 0}
          dataWidth={session.loadedRaster?.width ?? 0}
          dataHeight={session.loadedRaster?.height ?? 0}
          elevationBuffer={session.elevation?.bytes ?? null}
          dataBuffer={session.loadedRaster?.bytes ?? null}
          lakeMaskBuffer={session.lakeMask?.bytes ?? null}
          rivers={session.rivers}
          windField={session.windField}
          oceanCurrentField={session.oceanCurrentField}
          overlays={session.overlays}
          pinnedPoint={session.pinnedPoint}
          hudInsetLeftPx={layout.hudInsetLeftPx}
          hudInsetRightPx={layout.hudInsetRightPx}
          hudTransitionDisabled={layout.resizingPanel !== null}
          layerPopoverOpen={layersPopoverOpen}
          layerPopoverContent={layerPopoverElement}
          onToggleLayerPopover={toggleLayersPopover}
          onCloseLayerPopover={closeLayersPopover}
          bottomCenterSlot={timelineElement}
          onHover={handleHover}
          onSelectPoint={handleSelectPoint}
          onBrushStamp={session.handleBrushStamp}
        />

        {/* Floating Overlay Chrome Layer */}
        <div className="pointer-events-none absolute inset-0">
          <div className="absolute top-3 left-3">
            <ToolRail
              viewMode={viewMode}
              activeTool={activeTool}
              layersPopoverOpen={layersPopoverOpen}
              rightPanelOpen={layout.rightPanelOpen}
              onSelectTool={selectTool}
              onToggleLayersPopover={toggleLayersPopover}
              onToggleRightPanel={toggleRightPanel}
              onOpenShortcuts={openShortcuts}
            />
          </div>

          {showBrushBar && (
            <div
              style={{ left: `${layout.hudInsetLeftPx}px`, right: `${layout.hudInsetRightPx}px` }}
              className={`pointer-events-none absolute top-3 flex justify-center ${
                layout.resizingPanel !== null ? "" : "transition-[left,right] duration-150"
              }`}
            >
              <BrushOptionsBar
                brushKind={activeTool}
                settings={brushSettings}
                onChange={setBrushSettings}
                onExitBrush={() => setActiveTool("inspect")}
              />
            </div>
          )}

          {session.simRunning && (
            <div
              style={{ left: `${layout.hudInsetLeftPx}px`, right: `${layout.hudInsetRightPx}px` }}
              className={`pointer-events-none absolute flex justify-center ${
                showBrushBar ? "top-16" : "top-3"
              } ${layout.resizingPanel !== null ? "" : "transition-[left,right] duration-150"}`}
            >
              <SimProgressCard progress={session.simProgress} />
            </div>
          )}

          {layout.rightPanelOpen && (
            <CellInspectorPanel
              widthPx={layout.rightPanelWidth}
              resizing={layout.resizingPanel === "right"}
              tab={layout.rightTab}
              inspection={session.inspection}
              selectedMonth={selectedMonth}
              lastSelectedMonth={session.lastSelectedMonth}
              params={session.params}
              simSummary={session.simSummary}
              rivers={session.rivers}
              onTabChange={layout.setRightTab}
              onClose={closeRightPanel}
              onSelectMonth={handleSelectMonthStopped}
              onUpdateParam={session.updateParam}
              onStartResize={startRightResize}
              onMoveResize={layout.movePanelResize}
              onEndResize={layout.endPanelResize}
              onResetWidth={resetRightWidth}
            />
          )}
        </div>
      </div>

      {toastMessage && (
        <div className="pointer-events-none fixed bottom-20 left-1/2 z-40 -translate-x-1/2 rounded-sm border border-line-strong bg-panel-raised/96 px-3 py-1.5 text-xs text-ink shadow-atlas backdrop-blur-md">
          {toastMessage}
        </div>
      )}

      <TelemetryFooter
        ref={telemetryFooterRef}
        renderedLayer={renderedLayer}
        showBrushBar={showBrushBar}
        meta={session.meta}
        runtimeMode={runtimeMode}
      />

      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
      {welcomeOpen && (
        <WelcomeModal
          open={welcomeOpen}
          busy={session.creatingWorld || session.simRunning}
          engineLabel={
            session.meta ? `${session.meta.engine_id} v${session.meta.engine_version}` : "aether-2.5d"
          }
          showOnStartup={showWelcomeOnStartup}
          recentProjects={session.recentProjects}
          isTauri={runtimeMode === "tauri"}
          onToggleShowOnStartup={handleToggleShowWelcome}
          onClose={() => setWelcomeOpen(false)}
          onOpenNewProject={(initialTab) => {
            setNewWorldInitialTab(initialTab);
            setNewWorldOpen(true);
          }}
          onOpenProject={handleOpenProject}
          onOpenRecentPath={(entry) => void session.handleOpenRecentPath(entry)}
          onLaunchSample={async (spec) => {
            await session.handleCreateWorld(spec, { autoSimulate: true });
          }}
        />
      )}
      {newWorldOpen && (
        <NewWorldModal
          open={newWorldOpen}
          busy={session.creatingWorld}
          initialTab={newWorldInitialTab}
          onClose={() => setNewWorldOpen(false)}
          onOpenProject={handleOpenProject}
          onPreviewTerrain={(req) => bridge.previewTerrain(req)}
          onCreateWorld={session.handleCreateWorld}
          onImportHeightmap={session.handleImportHeightmap}
        />
      )}
      {exportOpen && (
        <ExportModal
          open={exportOpen}
          hasSimulation={hasSimulation}
          activeLayer={session.activeLayer}
          selectedMonth={selectedMonth}
          bookmarks={session.meta?.bookmarks ?? []}
          isTauri={runtimeMode === "tauri"}
          onClose={() => setExportOpen(false)}
          onRunExport={session.handleRunExport}
        />
      )}
    </div>
  );
}

export default App;
