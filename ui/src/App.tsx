import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { createEngineBridge, DEFAULT_GLOBAL_EROSION_CONFIG, getRuntimeMode } from "./bridge";
import type {
  BrushKind,
  GlobalErosionConfig,
  LayoutPreviewRequest,
  LayerId,
  TerrainPreviewRequest,
  ViewportBookmark,
  WorldBuildProgress,
} from "./bridge";
import { BrushOptionsBar } from "./components/BrushOptionsBar";
import { CellInspectorPanel } from "./components/CellInspectorPanel";
import { ErosionPopover } from "./components/ErosionPopover";
import { ExportModal } from "./components/ExportModal";
import { LayerSwitcherPopover } from "./components/LayerSwitcherPopover";
import { NewWorldModal } from "./components/NewWorldModal";
import { PlateConfirmDialog } from "./components/plates/PlateConfirmDialog";
import { PLATE_PANEL_WIDTH_PX, PlateInfoPanel } from "./components/plates/PlateInfoPanel";
import { PlateOptionsBar } from "./components/plates/PlateOptionsBar";
import { PlateToolRail } from "./components/plates/PlateToolRail";
import { platesOverlays, usePlateCanvasView } from "./components/plates/usePlateCanvasView";
import { BuildProgressFooter } from "./components/new-world/BuildProgressFooter";
import { PreferencesModal } from "./components/PreferencesModal";
import { ShortcutsModal } from "./components/ShortcutsModal";
import { TelemetryFooter } from "./components/TelemetryFooter";
import type { TelemetryFooterHandle } from "./components/TelemetryFooter";
import { TimelineBar } from "./components/TimelineBar";
import { ToolRail } from "./components/ToolRail";
import { SimProgressCard } from "./components/SimProgressCard";
import { TopBar } from "./components/TopBar";
import { WebGLMapCanvas } from "./components/WebGLMapCanvas";
import type { GraphicsInfo, HoverSample, WebGLMapCanvasHandle } from "./components/WebGLMapCanvas";
import { WelcomeModal } from "./components/WelcomeModal";
import { usePlateEditor, type PlateTool } from "./hooks/usePlateEditor";
import { usePanelLayout } from "./hooks/usePanelLayout";
import { useTheme } from "./hooks/useTheme";
import { UnitSystemContext, useUnitSystemState } from "./hooks/useUnitSystem";
import { useUnsavedChangesWarning } from "./hooks/useUnsavedChangesWarning";
import { useWorldSession } from "./hooks/useWorldSession";
import {
  BRUSH_RADIUS_KM,
  DEFAULT_BRUSH_SETTINGS,
  dispatchHotkey,
  forwardMenuEditToTextField,
  isEditableEventTarget,
} from "./lib/hotkeys";
import type { ActiveTool, BrushSettings } from "./lib/hotkeys";
import { listenUntilCleanup } from "./lib/listenUntilCleanup";
import { PLATFORM } from "./lib/platform";
import { readRenderPreferences, saveRenderPreferences } from "./lib/renderQuality";
import type { ViewMode } from "./webgl/types";

/** Shown until the engine reports the first stage of building terrain. */
const STARTING_BUILD: WorldBuildProgress = {
  stage: "layout",
  stage_label: "Starting",
  step: 1,
  steps: 1,
  fraction: 0,
  message: "",
};
/** Gap between floating panels and the edge of the map. */
const PANEL_GAP_PX = 12;

const SHOW_WELCOME_STORAGE_KEY = "aethermaps.showWelcome";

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
  const [preferencesOpen, setPreferencesOpen] = useState(false);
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
    "tectonic" | "procedural" | "import" | "blank"
  >("tectonic");
  const [exportOpen, setExportOpen] = useState(false);
  const [erosionPopoverOpen, setErosionPopoverOpen] = useState(false);
  const [erosionConfig, setErosionConfig] = useState<GlobalErosionConfig>(
    DEFAULT_GLOBAL_EROSION_CONFIG,
  );
  const [appMenuOpen, setAppMenuOpen] = useState(false);
  const [bookmarksMenuOpen, setBookmarksMenuOpen] = useState(false);

  const [viewMode, setViewMode] = useState<ViewMode>("2d");
  const [activeTool, setActiveTool] = useState<ActiveTool>("inspect");
  const [lastBrush, setLastBrush] = useState<BrushKind>("raise");
  const [brushSettings, setBrushSettings] = useState<BrushSettings>(DEFAULT_BRUSH_SETTINGS);
  const [spacePanActive, setSpacePanActive] = useState(false);
  const [toastMessage, setToastMessage] = useState<string | null>(null);
  const { theme, preference, changeTheme } = useTheme();
  const { unitSystem, changeUnitSystem } = useUnitSystemState();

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
  const plates = usePlateEditor({ bridge, worldId: session.worldCount, onShowToast: showToast });
  const plateMap = usePlateCanvasView(plates, session.rebuildingPlates);
  const [plateDialog, setPlateDialog] = useState<"replace" | "discard" | null>(null);
  const {
    active: editingPlates,
    start: startPlateEditor,
    stop: stopPlateEditor,
    changeCount: plateChangeCount,
    request: plateRequest,
    escape: escapePlates,
    undo: undoPlates,
    redo: redoPlates,
    toggleTool: togglePlateTool,
    tool: plateTool,
    widthKm: strokeWidthKm,
    setWidthKm: setStrokeWidthKm,
  } = plates;
  const { rebuildingPlates, handleRebuildPlates, settleTerrain } = session;

  const {
    handleOpenProject: openProjectInSession,
    handleOpenProjectPath: openProjectPathInSession,
    handleSaveProject: saveProjectInSession,
    confirmDiscardIfDirty,
    handleSelectMonth,
    handleInspectPoint,
    handleSimulate,
    handleRunGlobalErosion,
    handleUndo: undoTerrain,
    handleRedo: redoTerrain,
    handleSelectLayer,
    handleRenameWorld,
    handleDeleteBookmark,
    setTimelinePlaying,
  } = session;
  const hasSimulation = Boolean(session.meta?.has_simulation);
  const { creatingWorld, selectedMonth, timelinePlaying } = session;

  /** Holds back actions on the whole project while plate changes are neither built nor dropped. */
  const plateEditsBlock = useCallback((): boolean => {
    if (editingPlates) showToast("Build the terrain or cancel your plate changes first");
    return editingPlates;
  }, [editingPlates, showToast]);

  const cancelPlates = useCallback(() => {
    if (plateChangeCount > 0) setPlateDialog("discard");
    else stopPlateEditor();
  }, [plateChangeCount, stopPlateEditor]);

  const buildPlates = useCallback(async () => {
    setPlateDialog(null);
    if (plateRequest && (await handleRebuildPlates(plateRequest))) stopPlateEditor();
  }, [handleRebuildPlates, plateRequest, stopPlateEditor]);

  const replacesSculpting = plates.preview?.sculpted ?? false;
  const requestBuildPlates = useCallback(() => {
    if (replacesSculpting) setPlateDialog("replace");
    else void buildPlates();
  }, [buildPlates, replacesSculpting]);

  const handleUndo = useCallback(() => {
    if (!editingPlates) undoTerrain();
    else if (!rebuildingPlates) undoPlates();
  }, [editingPlates, rebuildingPlates, undoPlates, undoTerrain]);
  const handleRedo = useCallback(() => {
    if (!editingPlates) redoTerrain();
    else if (!rebuildingPlates) redoPlates();
  }, [editingPlates, rebuildingPlates, redoPlates, redoTerrain]);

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
    if (plateEditsBlock()) return;
    void openProjectInSession(() => projectFileInputRef.current?.click());
  }, [openProjectInSession, plateEditsBlock]);

  const handleSaveProject = useCallback(
    (forceSaveAs = false) => {
      setAppMenuOpen(false);
      if (plateEditsBlock()) return;
      void saveProjectInSession(forceSaveAs);
    },
    [plateEditsBlock, saveProjectInSession],
  );

  /** Takes up a tool, or puts it down if it is already in hand. */
  const selectTool = useCallback((tool: ActiveTool) => {
    setActiveTool((current) => (current === tool ? "inspect" : tool));
    if (tool !== "inspect") setLastBrush(tool);
  }, []);

  const putDownBrush = useCallback(() => setActiveTool("inspect"), []);
  const putDownPlateTool = useCallback(() => togglePlateTool("select"), [togglePlateTool]);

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
    if (plateEditsBlock()) return;
    setNewWorldInitialTab("tectonic");
    setNewWorldOpen(true);
  }, [plateEditsBlock]);
  const previewTerrain = useCallback(
    (req: TerrainPreviewRequest) => bridge.previewTerrain(req),
    [bridge],
  );
  const previewLayout = useCallback(
    (req: LayoutPreviewRequest) => bridge.previewLayout(req),
    [bridge],
  );
  const openExport = useCallback(() => {
    if (!plateEditsBlock()) setExportOpen(true);
  }, [plateEditsBlock]);
  const openWelcome = useCallback(() => {
    if (!plateEditsBlock()) setWelcomeOpen(true);
  }, [plateEditsBlock]);
  const openPreferences = useCallback(() => {
    setAppMenuOpen(false);
    setBookmarksMenuOpen(false);
    setPreferencesOpen(true);
  }, []);
  const [graphicsInfo, setGraphicsInfo] = useState<GraphicsInfo | null>(null);
  const [rendering, setRendering] = useState(readRenderPreferences);
  useEffect(() => saveRenderPreferences(rendering), [rendering]);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  const renameWorld = useCallback(
    (name: string) => void handleRenameWorld(name),
    [handleRenameWorld],
  );
  const deleteBookmark = useCallback(
    (id: string) => void handleDeleteBookmark(id),
    [handleDeleteBookmark],
  );
  const simulate = useCallback(() => {
    if (!plateEditsBlock()) void handleSimulate();
  }, [handleSimulate, plateEditsBlock]);
  const runGlobalErosion = useCallback(
    (cfg: GlobalErosionConfig) => void handleRunGlobalErosion(cfg),
    [handleRunGlobalErosion],
  );
  const toggleErosionPopover = useCallback(() => {
    setErosionPopoverOpen((open) => {
      const next = !open;
      if (next) closeLayersPopover();
      return next;
    });
  }, [closeLayersPopover]);
  const canEditPlates = Boolean(session.meta?.has_plates);
  const plateEditorBusy = session.eroding || session.simRunning || creatingWorld;
  const startEditingPlates = useCallback(async () => {
    setErosionPopoverOpen(false);
    closeLayersPopover();
    setTimelinePlaying(false);
    setActiveTool("inspect");
    setPlateDialog(null);
    // The preview takes the place of the terrain on the map, so brush stamps have to land first.
    if (!(await settleTerrain())) return;
    setActiveTool("inspect");
    startPlateEditor();
  }, [closeLayersPopover, setTimelinePlaying, settleTerrain, startPlateEditor]);
  const closeErosionPopover = useCallback(() => setErosionPopoverOpen(false), []);
  const handleToggleLayersPopover = useCallback(() => {
    setErosionPopoverOpen(false);
    toggleLayersPopover();
  }, [toggleLayersPopover]);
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
      if (preferencesOpen) return;
      if (event.code === "Space" && !isEditableEventTarget(event.target)) {
        event.preventDefault();
        setSpacePanActive(true);
        return;
      }

      // In Tauri desktop, native OS menu accelerators handle every `shortcuts.json` entry directly.
      const noop = () => {};
      // Tools for finished terrain rest while plates are being edited.
      const onTerrain = <Args extends unknown[]>(action: (...args: Args) => void) =>
        editingPlates ? noop : action;
      const plateToolKey = (tool: PlateTool) =>
        editingPlates && !rebuildingPlates ? () => togglePlateTool(tool) : undefined;
      const handled = dispatchHotkey(event, {
        selectTool: (tool) => {
          if (!editingPlates) selectTool(tool);
          else if (tool === "inspect" && plateTool !== "select") togglePlateTool("select");
        },
        editPlates:
          canEditPlates && !editingPlates && !plateEditorBusy ? startEditingPlates : undefined,
        addOceanPlate: plateToolKey("add"),
        paintContinent: plateToolKey("continent"),
        splitPlate: plateToolKey("split"),
        joinPlates: plateToolKey("join"),
        toggleLastBrush: onTerrain(() => {
          setActiveTool((prev) => (prev === "inspect" ? lastBrush : "inspect"));
        }),
        adjustBrushRadius: (scale: number) => {
          if (editingPlates) {
            if (plateTool === "continent") setStrokeWidthKm(strokeWidthKm * scale);
            return;
          }
          setBrushSettings((prev) => ({
            ...prev,
            radiusKm: Math.max(
              BRUSH_RADIUS_KM.min,
              Math.min(BRUSH_RADIUS_KM.max, Math.round((prev.radiusKm * scale) / 10) * 10),
            ),
          }));
        },
        toggleZenMode: onTerrain(toggleZenMode),
        toggleErosionPopover: onTerrain(toggleErosionPopover),
        toggleLayersPopover: onTerrain(handleToggleLayersPopover),
        toggleRightPanel: onTerrain(toggleRightPanel),
        toggleViewMode: () => setViewMode((m) => (m === "2d" ? "3d" : "2d")),
        zoomIn: () => canvasHandleRef.current?.zoomIn(),
        zoomOut: () => canvasHandleRef.current?.zoomOut(),
        resetView: () => canvasHandleRef.current?.resetCamera(),
        simulate: isTauri ? noop : simulate,
        undo: isTauri ? noop : handleUndo,
        redo: isTauri ? noop : handleRedo,
        togglePlayTimeline: onTerrain(() => {
          if (hasSimulation) {
            toggleTimelinePlaying();
          }
        }),
        stepMonth: onTerrain((delta: -1 | 1) => {
          if (!hasSimulation) return;
          setTimelinePlaying(false);
          const cur = selectedMonth ?? 0;
          const next = (cur + delta + 12) % 12;
          void handleSelectMonth(next);
        }),
        preferences: isTauri ? undefined : openPreferences,
        toggleShortcutsHelp: () => setShortcutsOpen((o) => !o),
        newProject: isTauri ? undefined : openNewProject,
        openProject: isTauri ? undefined : handleOpenProject,
        saveProject: isTauri ? undefined : () => handleSaveProject(false),
        saveProjectAs: isTauri ? undefined : () => handleSaveProject(true),
        exportPack: isTauri ? undefined : openExport,
        closeModals: () => {
          if (welcomeOpen) {
            setWelcomeOpen(false);
          } else if (exportOpen) {
            setExportOpen(false);
          } else if (newWorldOpen) {
            // A world being created is cancelled with its own button, not by accident.
            if (!creatingWorld) setNewWorldOpen(false);
          } else if (shortcutsOpen) {
            setShortcutsOpen(false);
          } else if (appMenuOpen) {
            setAppMenuOpen(false);
          } else if (bookmarksMenuOpen) {
            setBookmarksMenuOpen(false);
          } else if (plateDialog) {
            setPlateDialog(null);
          } else if (editingPlates) {
            if (!rebuildingPlates && !escapePlates()) cancelPlates();
          } else if (erosionPopoverOpen) {
            setErosionPopoverOpen(false);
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
    canEditPlates,
    cancelPlates,
    creatingWorld,
    editingPlates,
    escapePlates,
    openExport,
    openNewProject,
    plateDialog,
    plateEditorBusy,
    plateTool,
    rebuildingPlates,
    setStrokeWidthKm,
    startEditingPlates,
    strokeWidthKm,
    togglePlateTool,
    erosionPopoverOpen,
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
    preferencesOpen,
    openPreferences,
    simulate,
    closeLayersPopover,
    handleToggleLayersPopover,
    toggleErosionPopover,
    toggleRightPanel,
    toggleTimelinePlaying,
    toggleZenMode,
    welcomeOpen,
  ]);

  // Single-subscription native OS menu handler in Tauri desktop (latest handler synced in effect)
  const menuActionHandlerRef = useRef<(actionId: string) => void>(() => {});
  useEffect(() => {
    menuActionHandlerRef.current = (actionId: string) => {
      if (preferencesOpen) return;
      switch (actionId) {
        case "app.preferences":
          openPreferences();
          break;
        case "file.new":
          openNewProject();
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
          openExport();
          break;
        case "edit.undo":
          if (!forwardMenuEditToTextField("undo", document.activeElement, PLATFORM === "macos")) {
            handleUndo();
          }
          break;
        case "edit.redo":
          if (!forwardMenuEditToTextField("redo", document.activeElement, PLATFORM === "macos")) {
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
          if (!editingPlates) toggleZenMode();
          break;
        case "help.shortcuts":
          setShortcutsOpen(true);
          break;
        default:
          break;
      }
    };
  }, [editingPlates, handleOpenProject, handleRedo, handleSaveProject, handleUndo, openExport, openNewProject, openPreferences, preferencesOpen, simulate, toggleZenMode]);

  useEffect(
    () =>
      listenUntilCleanup((isActive) =>
        bridge.onNativeMenuAction?.((actionId) => {
          if (isActive()) menuActionHandlerRef.current(actionId);
        }),
      ),
    [bridge],
  );

  const hasPlateChanges = editingPlates && plateChangeCount > 0;
  useUnsavedChangesWarning(session.projectDirty || hasPlateChanges);

  useEffect(
    () =>
      listenUntilCleanup(() =>
        bridge.onCloseRequested?.(() =>
          confirmDiscardIfDirty("close AetherMaps", hasPlateChanges),
        ),
      ),
    [bridge, confirmDiscardIfDirty, hasPlateChanges],
  );

  // The listener below must not start over when plate editing begins or ends: it would open the last
  // file the OS asked for once more.
  const plateEditsBlockRef = useRef(plateEditsBlock);
  useEffect(() => {
    plateEditsBlockRef.current = plateEditsBlock;
  }, [plateEditsBlock]);

  // Handle `.aether` OS file-association opens (cold-launch CLI arg + warm macOS open-with).
  useEffect(
    () =>
      listenUntilCleanup((isActive) => {
        const openOsPath = (path: string) => {
          if (!isActive() || plateEditsBlockRef.current()) return;
          setWelcomeOpen(false);
          void openProjectPathInSession(path);
        };
        void bridge.takeLaunchOpenPath?.().then((launchPath) => {
          if (launchPath) openOsPath(launchPath);
        });
        return bridge.onOpenFileRequest?.(openOsPath);
      }),
    [bridge, openProjectPathInSession],
  );

  const renderedLayer = session.loadedRaster?.layer ?? session.activeLayer;
  const showBrushBar = activeTool !== "inspect";

  const timelineElement = useMemo(
    () =>
      hasSimulation && !editingPlates ? (
        <TimelineBar
          selectedMonth={selectedMonth}
          playing={timelinePlaying}
          onSelectMonth={handleSelectMonthStopped}
          onTogglePlay={toggleTimelinePlaying}
        />
      ) : null,
    [editingPlates, handleSelectMonthStopped, hasSimulation, selectedMonth, timelinePlaying, toggleTimelinePlaying],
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

  const mapOverlays = useMemo(
    () => (plateMap ? platesOverlays(session.overlays) : session.overlays),
    [plateMap, session.overlays],
  );
  const topInsetRightPx = editingPlates
    ? PLATE_PANEL_WIDTH_PX + 2 * PANEL_GAP_PX
    : layout.hudInsetRightPx;

  return (
    <UnitSystemContext value={unitSystem}>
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
        canUndo={editingPlates ? plates.canUndo && !rebuildingPlates : session.canUndo}
        canRedo={editingPlates ? plates.canRedo && !rebuildingPlates : session.canRedo}
        viewMode={viewMode}
        simGrid={session.simGrid}
        simRunning={session.simRunning}
        eroding={session.eroding}
        editingPlates={editingPlates}
        simStale={session.simStale}
        isZen={layout.isZen}
        onOpenPreferences={openPreferences}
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
          theme={theme}
          rendering={rendering}
          timelinePlaying={timelinePlaying}
          onGraphicsInfo={preferencesOpen ? setGraphicsInfo : undefined}
          activeTool={activeTool}
          brushRadiusKm={brushSettings.radiusKm}
          spacePanActive={spacePanActive}
          layer={renderedLayer}
          month={session.loadedRaster?.month ?? null}
          editWidth={plateMap?.width ?? session.elevation?.width ?? 0}
          editHeight={plateMap?.height ?? session.elevation?.height ?? 0}
          dataWidth={plateMap?.width ?? session.loadedRaster?.width ?? 0}
          dataHeight={plateMap?.height ?? session.loadedRaster?.height ?? 0}
          elevationBuffer={plateMap?.elevation ?? session.elevation?.bytes ?? null}
          dataBuffer={plateMap?.classIds ?? session.loadedRaster?.bytes ?? null}
          lakeMaskBuffer={plateMap ? null : (session.lakeMask?.bytes ?? null)}
          plateView={plateMap?.view}
          rivers={session.rivers}
          windField={session.windField}
          oceanCurrentField={session.oceanCurrentField}
          overlays={mapOverlays}
          pinnedPoint={editingPlates ? null : session.pinnedPoint}
          hudInsetLeftPx={layout.hudInsetLeftPx}
          hudInsetRightPx={editingPlates ? PANEL_GAP_PX : layout.hudInsetRightPx}
          hudTransitionDisabled={layout.resizing}
          layerPopoverOpen={layersPopoverOpen}
          layerPopoverContent={layerPopoverElement}
          onToggleLayerPopover={handleToggleLayersPopover}
          onCloseLayerPopover={closeLayersPopover}
          bottomCenterSlot={timelineElement}
          onHover={handleHover}
          onSelectPoint={handleSelectPoint}
          onBrushStamp={session.handleBrushStamp}
        />

        {/* Floating Overlay Chrome Layer */}
        <div className="pointer-events-none absolute inset-0">
          <div className="absolute top-3 left-3 z-20 flex items-start gap-2">
            {editingPlates ? (
              <PlateToolRail
                tool={plateTool}
                disabled={rebuildingPlates}
                onToggleTool={togglePlateTool}
                onOpenShortcuts={openShortcuts}
              />
            ) : (
              <ToolRail
                viewMode={viewMode}
                activeTool={activeTool}
                erosionPopoverOpen={erosionPopoverOpen}
                layersPopoverOpen={layersPopoverOpen}
                rightPanelOpen={layout.rightPanelOpen}
                onSelectTool={selectTool}
                onToggleErosionPopover={toggleErosionPopover}
                onToggleLayersPopover={handleToggleLayersPopover}
                onToggleRightPanel={toggleRightPanel}
                onOpenShortcuts={openShortcuts}
                onEditPlates={canEditPlates ? startEditingPlates : undefined}
                editPlatesDisabled={plateEditorBusy}
              />
            )}
            {erosionPopoverOpen && (
              <ErosionPopover
                config={erosionConfig}
                hasSimulation={hasSimulation}
                simStale={session.simStale}
                simRunning={session.simRunning}
                eroding={session.eroding}
                progress={session.erosionProgress}
                lastSummary={session.lastErosionSummary}
                onChangeConfig={setErosionConfig}
                onRunErosion={runGlobalErosion}
                onResimulate={simulate}
                onClose={closeErosionPopover}
              />
            )}
          </div>

          <div
            style={{
              left: `${layout.hudInsetLeftPx + (erosionPopoverOpen ? 296 : 0)}px`,
              right: `${topInsetRightPx}px`,
            }}
            className={`@container pointer-events-none absolute top-3 flex flex-col items-center gap-2 ${
              layout.resizing ? "" : "transition-[left,right] duration-150"
            }`}
          >
            {showBrushBar && (
              <BrushOptionsBar
                brushKind={activeTool}
                settings={brushSettings}
                onChange={setBrushSettings}
                onExitBrush={putDownBrush}
              />
            )}
            {editingPlates &&
              (rebuildingPlates ? (
                <div className="pointer-events-auto w-120 max-w-full overflow-hidden rounded-md border border-line-strong/80 shadow-atlas">
                  <BuildProgressFooter
                    progress={session.worldBuildProgress ?? STARTING_BUILD}
                    onCancel={session.handleCancelCreateWorld}
                  />
                </div>
              ) : (
                <PlateOptionsBar
                  selected={plates.selected}
                  tool={plateTool}
                  geology={plates.geology}
                  widthKm={strokeWidthKm}
                  hasBoundary={plates.boundary !== null}
                  isBlank={plates.isBlank}
                  oceanFraction={plates.preview?.ocean_fraction ?? null}
                  originalOceanFraction={plates.preview?.original_ocean_fraction ?? null}
                  keepOceanShare={plates.keepOceanShare}
                  changeCount={plateChangeCount}
                  onKeepOceanShare={plates.setKeepOceanShare}
                  onGeology={plates.setGeology}
                  onWidth={setStrokeWidthKm}
                  onPutDownTool={putDownPlateTool}
                  onCancel={cancelPlates}
                  onBuild={requestBuildPlates}
                />
              ))}
            {session.simRunning && <SimProgressCard progress={session.simProgress} />}
          </div>

          {editingPlates && (
            <PlateInfoPanel
              painting={plateTool === "continent" && !rebuildingPlates ? plates.geology : null}
              selected={plates.selected}
              boundary={plates.boundary}
              isBlank={plates.isBlank}
              onJoin={rebuildingPlates ? null : plates.joinPlates}
              editable={!rebuildingPlates}
              onEdit={plates.apply}
              onRemoveContinent={plates.removeContinent}
            />
          )}
          {layout.rightPanelOpen && !editingPlates && (
            <CellInspectorPanel
              widthPx={layout.rightPanelWidth}
              resizing={layout.resizing}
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
        editingPlates={plateMap !== null}
        meta={session.meta}
        runtimeMode={runtimeMode}
      />

      {preferencesOpen && (
        <PreferencesModal
          onClose={() => setPreferencesOpen(false)}
          theme={preference}
          onTheme={changeTheme}
          units={unitSystem}
          onUnits={changeUnitSystem}
          showWelcome={showWelcomeOnStartup}
          onWelcome={handleToggleShowWelcome}
          rememberWidth={layout.rememberWidth}
          onRememberWidth={layout.changeRememberWidth}
          resetWidth={resetRightWidth}
          rendering={rendering}
          onRendering={setRendering}
          graphicsInfo={graphicsInfo}
        />
      )}
      {editingPlates && plateDialog && (
        <PlateConfirmDialog
          {...(plateDialog === "replace"
            ? {
                title: "Replace your terrain edits?",
                text: "Building from plates makes new terrain for the whole world, so what you sculpted or eroded will be gone. You can undo it afterwards.",
                confirmLabel: "Build terrain",
                onConfirm: () => void buildPlates(),
              }
            : {
                title: "Discard your plate changes?",
                text: "The world stays as it was before you started editing plates.",
                confirmLabel: "Discard changes",
                onConfirm: () => {
                  setPlateDialog(null);
                  stopPlateEditor();
                },
              })}
          onClose={() => setPlateDialog(null)}
        />
      )}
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
          buildProgress={session.worldBuildProgress}
          onCancelBuild={session.handleCancelCreateWorld}
          onPreviewTerrain={previewTerrain}
          onPreviewLayout={previewLayout}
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
    </UnitSystemContext>
  );
}

export default App;
