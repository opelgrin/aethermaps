import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { createEngineBridge, DEFAULT_PLANET_PARAMS, getRuntimeMode } from "./bridge";
import type { BrushKind, ViewportBookmark } from "./bridge";
import { BrushOptionsBar } from "./components/BrushOptionsBar";
import { CellInspectorPanel } from "./components/CellInspectorPanel";
import { ExportModal } from "./components/ExportModal";
import { LayersPlanetPanel } from "./components/LayersPlanetPanel";
import { NewWorldModal } from "./components/NewWorldModal";
import { ShortcutsModal } from "./components/ShortcutsModal";
import { TelemetryFooter } from "./components/TelemetryFooter";
import type { TelemetryFooterHandle } from "./components/TelemetryFooter";
import { TimelineBar } from "./components/TimelineBar";
import { ToolRail } from "./components/ToolRail";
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
  const { setLeftPanelOpen, setRightPanelOpen, toggleZenMode } = layout;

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

  const showToast = useCallback((msg: string) => setToastMessage(msg), []);
  useEffect(() => {
    if (!toastMessage) return;
    const timer = window.setTimeout(() => setToastMessage(null), 2400);
    return () => window.clearTimeout(timer);
  }, [toastMessage]);

  const openInspector = useCallback(() => setRightPanelOpen(true), [setRightPanelOpen]);
  const closeInspector = useCallback(() => setRightPanelOpen(false), [setRightPanelOpen]);

  const session = useWorldSession({
    bridge,
    runtimeMode,
    canvasHandleRef,
    activeTool,
    brushSettings,
    onOpenInspector: openInspector,
    onCloseInspector: closeInspector,
    onShowToast: showToast,
  });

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
    void session.handleOpenProject(() => projectFileInputRef.current?.click());
  }, [session]);

  const handleSaveProject = useCallback(
    (forceSaveAs = false) => {
      setAppMenuOpen(false);
      void session.handleSaveProject(forceSaveAs);
    },
    [session],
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
      session.setTimelinePlaying(false);
      void session.handleSelectMonth(month);
    },
    [session],
  );

  const handleHover = useCallback((sample: HoverSample | null) => {
    telemetryFooterRef.current?.setHoverSample(sample);
  }, []);

  const handleSelectPoint = useCallback(
    (lat: number, lon: number) => {
      void session.handleInspectPoint(lat, lon);
    },
    [session],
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
        toggleLeftPanel: () => setLeftPanelOpen((o) => !o),
        toggleRightPanel: () => setRightPanelOpen((o) => !o),
        toggleViewMode: () => setViewMode((m) => (m === "2d" ? "3d" : "2d")),
        zoomIn: () => canvasHandleRef.current?.zoomIn(),
        zoomOut: () => canvasHandleRef.current?.zoomOut(),
        resetView: () => canvasHandleRef.current?.resetCamera(),
        simulate: isTauri ? noop : () => void session.handleSimulate(),
        undo: isTauri ? noop : session.handleUndo,
        redo: isTauri ? noop : session.handleRedo,
        togglePlayTimeline: () => {
          if (session.meta?.has_simulation) {
            session.setTimelinePlaying((p) => !p);
          }
        },
        stepMonth: (delta) => {
          if (!session.meta?.has_simulation) return;
          session.setTimelinePlaying(false);
          const cur = session.selectedMonth ?? 0;
          const next = (cur + delta + 12) % 12;
          void session.handleSelectMonth(next);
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
    handleSaveProject,
    lastBrush,
    newWorldOpen,
    runtimeMode,
    selectTool,
    session,
    setLeftPanelOpen,
    setRightPanelOpen,
    shortcutsOpen,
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
            session.handleUndo();
          }
          break;
        case "edit.redo":
          if (!forwardMenuEditToTextField("redo", document.activeElement, IS_MAC)) {
            session.handleRedo();
          }
          break;
        case "world.simulate":
          void session.handleSimulate();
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
  }, [handleOpenProject, handleSaveProject, session, toggleZenMode]);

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

  const renderedLayer = session.loadedRaster?.layer ?? session.activeLayer;
  const showBrushBar = activeTool !== "inspect" && viewMode === "2d";

  const timelineElement = useMemo(
    () =>
      session.meta?.has_simulation ? (
        <TimelineBar
          selectedMonth={session.selectedMonth}
          playing={session.timelinePlaying}
          onSelectMonth={handleSelectMonthStopped}
          onTogglePlay={() => session.setTimelinePlaying((p) => !p)}
        />
      ) : null,
    [handleSelectMonthStopped, session],
  );

  return (
    <div
      data-testid="app-shell"
      data-runtime={runtimeMode}
      className="flex h-full w-full flex-col bg-slate-950 text-slate-100"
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
        simProgress={session.simProgress}
        simStale={session.simStale}
        isZen={layout.isZen}
        appMenuOpen={appMenuOpen}
        bookmarksMenuOpen={bookmarksMenuOpen}
        onSetAppMenuOpen={setAppMenuOpen}
        onSetBookmarksMenuOpen={setBookmarksMenuOpen}
        onNewProject={() => {
          setNewWorldInitialTab("procedural");
          setNewWorldOpen(true);
        }}
        onOpenProject={handleOpenProject}
        onSaveProject={handleSaveProject}
        onOpenExport={() => setExportOpen(true)}
        onOpenWelcome={() => setWelcomeOpen(true)}
        onOpenShortcuts={() => setShortcutsOpen(true)}
        onRenameWorld={(name) => void session.handleRenameWorld(name)}
        onUndo={session.handleUndo}
        onRedo={session.handleRedo}
        onSetViewMode={setViewMode}
        onSaveBookmark={session.handleSaveCurrentBookmark}
        onJumpToBookmark={handleJumpToBookmark}
        onDeleteBookmark={(id) => void session.handleDeleteBookmark(id)}
        onChangeSimGrid={session.updateSimGrid}
        onSimulate={() => void session.handleSimulate()}
        onToggleZen={toggleZenMode}
      />

      {session.errorMessage && (
        <div
          role="alert"
          data-testid="error-banner"
          className="border-b border-rose-800 bg-rose-950/90 px-4 py-1.5 text-xs text-rose-200"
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
          elevationBuffer={session.elevation?.buffer ?? null}
          dataBuffer={session.loadedRaster?.buffer ?? null}
          lakeMaskBuffer={session.lakeMask?.buffer ?? null}
          rivers={session.rivers}
          windField={session.windField}
          oceanCurrentField={session.oceanCurrentField}
          overlays={session.overlays}
          pinnedPoint={session.pinnedPoint}
          hudInsetLeftPx={layout.hudInsetLeftPx}
          hudInsetRightPx={layout.hudInsetRightPx}
          hudTransitionDisabled={layout.resizingPanel !== null}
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
              leftPanelOpen={layout.leftPanelOpen}
              rightPanelOpen={layout.rightPanelOpen}
              onSelectTool={selectTool}
              onToggleLeftPanel={() => setLeftPanelOpen((o) => !o)}
              onToggleRightPanel={() => setRightPanelOpen((o) => !o)}
              onOpenShortcuts={() => setShortcutsOpen(true)}
            />
          </div>

          {layout.leftPanelOpen && (
            <LayersPlanetPanel
              widthPx={layout.leftPanelWidth}
              resizing={layout.resizingPanel === "left"}
              tab={layout.leftTab}
              hasSimulation={Boolean(session.meta?.has_simulation)}
              activeLayer={session.activeLayer}
              overlays={session.overlays}
              params={session.params}
              simSummary={session.simSummary}
              rivers={session.rivers}
              onTabChange={layout.setLeftTab}
              onClose={() => setLeftPanelOpen(false)}
              onSelectLayer={(layer) => void session.handleSelectLayer(layer)}
              onToggleOverlay={session.toggleOverlay}
              onUpdateParam={session.updateParam}
              onStartResize={(e) => layout.startPanelResize("left", e)}
              onMoveResize={layout.movePanelResize}
              onEndResize={layout.endPanelResize}
              onResetWidth={() => layout.resetPanelWidth("left")}
            />
          )}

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

          {layout.rightPanelOpen && (
            <CellInspectorPanel
              widthPx={layout.rightPanelWidth}
              resizing={layout.resizingPanel === "right"}
              inspection={session.inspection}
              selectedMonth={session.selectedMonth}
              lastSelectedMonth={session.lastSelectedMonth}
              simSummary={session.simSummary}
              rivers={session.rivers}
              onClose={() => setRightPanelOpen(false)}
              onSelectMonth={handleSelectMonthStopped}
              onStartResize={(e) => layout.startPanelResize("right", e)}
              onMoveResize={layout.movePanelResize}
              onEndResize={layout.endPanelResize}
              onResetWidth={() => layout.resetPanelWidth("right")}
            />
          )}
        </div>
      </div>

      {toastMessage && (
        <div className="pointer-events-none fixed bottom-20 left-1/2 z-40 -translate-x-1/2 rounded-lg border border-slate-700 bg-slate-900/95 px-3 py-1.5 text-xs text-slate-200 shadow-xl backdrop-blur-md">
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
            await session.handleCreateWorld(spec, {
              autoSimulate: true,
              simGrid: { width: 180, height: 90 },
              params: DEFAULT_PLANET_PARAMS,
            });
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
          onCreateWorld={session.handleCreateWorld}
          onImportHeightmap={session.handleImportHeightmap}
        />
      )}
      {exportOpen && (
        <ExportModal
          open={exportOpen}
          hasSimulation={Boolean(session.meta?.has_simulation)}
          activeLayer={session.activeLayer}
          selectedMonth={session.selectedMonth}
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
