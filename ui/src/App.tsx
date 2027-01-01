import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { createEngineBridge, DEFAULT_GLOBAL_EROSION_CONFIG, getRuntimeMode } from "./bridge";
import type {
  BrushKind,
  GlobalErosionConfig,
  LayoutPreviewRequest,
  LayerId,
  RegionFrame,
  TerrainPreviewRequest,
  ViewportBookmark,
} from "./bridge";
import { BrushOptionsBar } from "./components/BrushOptionsBar";
import { CellInspectorPanel } from "./components/CellInspectorPanel";
import { ErosionPopover } from "./components/ErosionPopover";
import { ExportModal } from "./components/ExportModal";
import { LayerSwitcherPopover } from "./components/LayerSwitcherPopover";
import { NewWorldModal } from "./components/NewWorldModal";
import { PLATE_PANEL_WIDTH_PX, PlateInfoPanel } from "./components/plates/PlateInfoPanel";
import { PlateModeBar } from "./components/plates/PlateModeBar";
import { PlateModeDialog } from "./components/plates/PlateModeDialog";
import { PlateToolRail } from "./components/plates/PlateToolRail";
import { platesOverlays, usePlateCanvasView } from "./components/plates/usePlateCanvasView";
import { PreferencesModal } from "./components/PreferencesModal";
import type { RegionCanvasHandle } from "./components/regions/RegionMapCanvas";
import { REGION_PANEL_WIDTH_PX, RegionSetupPanel } from "./components/regions/RegionSetupPanel";
import { RealmsOptionsBar } from "./components/realms/RealmsOptionsBar";
import { REALMS_PANEL_WIDTH_PX, RealmsPanel } from "./components/realms/RealmsPanel";
import { RealmsToolRail } from "./components/realms/RealmsToolRail";
import {
  locatePick,
  pickedProvinces,
  type RealmsPick,
  type RegionalPick,
} from "./lib/realmSelection";
import { RegionView } from "./components/regions/RegionView";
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
import { useActiveHistory, usePlateMode } from "./hooks/usePlateMode";
import { usePlateSnapshot } from "./hooks/usePlateSnapshot";
import { usePanelLayout } from "./hooks/usePanelLayout";
import { useRealmsMode } from "./hooks/useRealmsMode";
import { useRegionMap } from "./hooks/useRegionMap";
import { useRegionMode } from "./hooks/useRegionMode";
import { useTheme } from "./hooks/useTheme";
import { UnitSystemContext, useUnitSystemState } from "./hooks/useUnitSystem";
import { useUnsavedChangesWarning } from "./hooks/useUnsavedChangesWarning";
import { useGlobalHotkeys } from "./hooks/useGlobalHotkeys";
import { useNativeMenu, type AppCommands } from "./hooks/useNativeMenu";
import { useWorldSession } from "./hooks/useWorldSession";
import { BRUSH_RADIUS_KM, DEFAULT_BRUSH_SETTINGS } from "./lib/hotkeys";
import type { ActiveTool, BrushSettings, HotkeyHandlers, ToolHotkeys } from "./lib/hotkeys";
import { listenUntilCleanup } from "./lib/listenUntilCleanup";
import { readRenderPreferences, saveRenderPreferences } from "./lib/renderQuality";
import type { ViewMode } from "./webgl/types";

const noop = () => {};
/** Overrides that leave commands to the native menu, which would otherwise run them twice. */
const MENU_ONLY_COMMANDS = {
  simulate: noop,
  undo: noop,
  redo: noop,
  preferences: undefined,
  newProject: undefined,
  openProject: undefined,
  saveProject: undefined,
  saveProjectAs: undefined,
  exportPack: undefined,
} satisfies Partial<HotkeyHandlers>;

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
  const regionCanvasRef = useRef<RegionCanvasHandle | null>(null);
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
  const {
    handleOpenProject: openProjectInSession,
    handleOpenProjectPath: openProjectPathInSession,
    handleSaveProject: saveProjectInSession,
    confirmDiscardIfDirty,
    handleSelectMonth,
    handleInspectPoint,
    handleSimulate,
    handleRunGlobalErosion,
    handleSelectLayer,
    handleRenameWorld,
    handleDeleteBookmark,
    setTimelinePlaying,
  } = session;
  const hasSimulation = Boolean(session.meta?.has_simulation);
  const { creatingWorld, selectedMonth, timelinePlaying } = session;

  const putDownBrush = useCallback(() => setActiveTool("inspect"), []);
  const putDownTools = useCallback(() => {
    setErosionPopoverOpen(false);
    closeLayersPopover();
    setTimelinePlaying(false);
    putDownBrush();
  }, [closeLayersPopover, putDownBrush, setTimelinePlaying]);
  const regions = useRegionMode({
    bridge,
    session,
    onShowToast: showToast,
    onLeaveTools: putDownTools,
  });
  const { viewed: viewedRegion, picking: pickingRegion, leave: leaveRegions } = regions;
  const { blocks: regionBlocks, blocksWorld: regionBlocksWorld } = regions;
  const regionMap = useRegionMap({
    bridge,
    region: viewedRegion,
    worldCount: session.worldCount,
    worldLayer: session.activeLayer,
    worldRealmsRevision: session.meta?.realms?.revision ?? 0,
    worldPolitical: session.politicalMap,
    onApplyMeta: session.applyRegionRealmsMeta,
    onEditWorldRealm: (edit) => session.handleEditRealms(edit, () => {}),
    onOpenInspector: openInspectorPanel,
    onError: session.reportError,
  });
  const handleSelectPoint = useCallback(
    (lat: number, lon: number) => {
      void handleInspectPoint(lat, lon);
    },
    [handleInspectPoint],
  );
  const [platesLayerActive, setPlatesLayerActive] = useState(false);
  const realms = useRealmsMode({
    bridge,
    session,
    onShowToast: showToast,
    onLeaveTools: putDownTools,
    onOpenInspector: openInspectorPanel,
    onInspectCell: handleSelectPoint,
    suppressPoliticalLayer: platesLayerActive,
  });
  const { active: realmsOpen, leave: leaveRealms, toggle: toggleRealmsMode, clearInspected: clearInspectedRealm } = realms;
  const realmsBlock = realms.blocks;
  /** Goes back to the tools of the world map; `false` while something is made from it. */
  const leaveTasks = useCallback(
    (): boolean => leaveRegions() && leaveRealms(),
    [leaveRealms, leaveRegions],
  );
  const toggleRegionPicking = regions.toggle;
  const toggleRegionTool = useCallback(() => {
    if (leaveRealms()) toggleRegionPicking();
  }, [leaveRealms, toggleRegionPicking]);
  const toggleRealms = useCallback(() => {
    setPlatesLayerActive(false);
    if (leaveRegions()) toggleRealmsMode();
  }, [leaveRegions, toggleRealmsMode]);
  const leaveTerrain = useCallback(() => {
    leaveTasks();
    putDownTools();
  }, [leaveTasks, putDownTools]);
  const plates = usePlateMode({
    bridge,
    session,
    onShowToast: showToast,
    onLeaveTerrain: leaveTerrain,
    onPutDownBrush: putDownBrush,
  });
  const { active: editingPlates, blocks: plateEditsBlock, editor: plateEditor } = plates;
  const plateMap = usePlateCanvasView(plateEditor, plates.rebuilding);
  const worldHistory = useActiveHistory(plates, realms.history, session);
  const history = viewedRegion ? regionMap.history : worldHistory;
  /** Holds back actions on the whole project while something is being made from it. */
  const projectBlocked = useCallback(
    () => plateEditsBlock() || regionBlocks() || realmsBlock(),
    [plateEditsBlock, realmsBlock, regionBlocks],
  );

  /** Holds back work on the world while it is out of sight or something is being made from it. */
  const worldBlocked = useCallback(
    () => plateEditsBlock() || regionBlocksWorld() || realmsBlock(),
    [plateEditsBlock, realmsBlock, regionBlocksWorld],
  );
  /** Something at work keeps the plates from being edited. */
  const platesBusy = plates.busy || regions.busy || realms.busy;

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
    if (projectBlocked()) return;
    void openProjectInSession(() => projectFileInputRef.current?.click());
  }, [openProjectInSession, projectBlocked]);

  const handleSaveProject = useCallback(
    (forceSaveAs = false) => {
      setAppMenuOpen(false);
      if (projectBlocked()) return;
      void saveProjectInSession(forceSaveAs);
    },
    [projectBlocked, saveProjectInSession],
  );

  /** Takes up a tool, or puts it down if it is already in hand. */
  const selectTool = useCallback(
    (tool: ActiveTool) => {
      if (!leaveTasks()) return;
      setActiveTool((current) => (current === tool ? "inspect" : tool));
      if (tool !== "inspect") setLastBrush(tool);
    },
    [leaveTasks],
  );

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

  // Stable handlers for memoized chrome (inline arrows would defeat their React.memo)
  const openNewProject = useCallback(() => {
    if (projectBlocked()) return;
    setNewWorldInitialTab("tectonic");
    setNewWorldOpen(true);
  }, [projectBlocked]);
  const previewTerrain = useCallback(
    (req: TerrainPreviewRequest) => bridge.previewTerrain(req),
    [bridge],
  );
  const previewLayout = useCallback(
    (req: LayoutPreviewRequest) => bridge.previewLayout(req),
    [bridge],
  );
  const openExport = useCallback(() => {
    // An open regional map is exported in place of the world.
    if (!projectBlocked()) setExportOpen(true);
  }, [projectBlocked]);
  const openWelcome = useCallback(() => {
    if (!projectBlocked()) setWelcomeOpen(true);
  }, [projectBlocked]);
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
    if (!worldBlocked()) void handleSimulate();
  }, [handleSimulate, worldBlocked]);
  const runGlobalErosion = useCallback(
    (cfg: GlobalErosionConfig) => void handleRunGlobalErosion(cfg),
    [handleRunGlobalErosion],
  );
  const toggleErosionPopover = useCallback(() => {
    if (!leaveTasks()) return;
    setErosionPopoverOpen((open) => {
      const next = !open;
      if (next) closeLayersPopover();
      return next;
    });
  }, [closeLayersPopover, leaveTasks]);
  const closeErosionPopover = useCallback(() => setErosionPopoverOpen(false), []);
  const handleToggleLayersPopover = useCallback(() => {
    setErosionPopoverOpen(false);
    toggleLayersPopover();
  }, [toggleLayersPopover]);
  const selectLayer = useCallback(
    (layer: LayerId) => {
      setPlatesLayerActive(false);
      void handleSelectLayer(layer);
    },
    [handleSelectLayer],
  );
  const selectPlatesLayer = useCallback(() => {
    clearInspectedRealm();
    setPlatesLayerActive(true);
  }, [clearInspectedRealm]);
  const plateSnapshot = usePlateSnapshot({
    bridge,
    worldCount: session.worldCount,
    hasPlates: plates.available,
    rebuilding: plates.rebuilding,
    enabled: !editingPlates && (platesLayerActive || session.overlays.plateBoundaries),
    onError: session.reportError,
  });
  const viewingPlatesLayer =
    !editingPlates && plates.available && platesLayerActive && plateSnapshot !== null;
  const plateOverlay = useMemo(() => {
    if (editingPlates || !plates.available || !plateSnapshot) return null;
    const showBoundaries = session.overlays.plateBoundaries;
    if (!platesLayerActive && !showBoundaries) return null;
    return {
      lut: platesLayerActive ? plateSnapshot.lut : null,
      boundaries: showBoundaries ? plateSnapshot.boundaries : null,
      plates: plateSnapshot.preview.plates,
      showBoundaryKey: showBoundaries,
    };
  }, [editingPlates, plateSnapshot, plates.available, platesLayerActive, session.overlays.plateBoundaries]);

  const handleJumpToBookmark = useCallback((bm: ViewportBookmark) => {
    setViewMode("2d");
    canvasHandleRef.current?.jumpToBookmark(bm);
  }, []);

  const showFrame = useCallback(
    (frame: RegionFrame) => canvasHandleRef.current?.showFrame(frame),
    [],
  );
  const locateRealmPick = useCallback(
    (pick: RealmsPick) => {
      if (!realms.guide) return;
      const target = locatePick(realms.guide, pick);
      if (target) canvasHandleRef.current?.jumpToBookmark(target);
    },
    [realms.guide],
  );
  const locateInRegion = useCallback(
    (pick: RegionalPick) => {
      const provinces =
        regionMap.guide && pick.kind !== "settlement" ? pickedProvinces(regionMap.guide, pick) : [];
      regionCanvasRef.current?.locate(pick, provinces);
    },
    [regionMap.guide],
  );
  const editRealmOnWorld = realms.edit;
  const editOnWorldMap = useCallback(
    (pick: RealmsPick) => {
      if (!leaveRegions()) return;
      setPlatesLayerActive(false);
      editRealmOnWorld(pick);
      locateRealmPick(pick);
    },
    [editRealmOnWorld, leaveRegions, locateRealmPick],
  );
  /** A task whose panel takes the place of the inspector. */
  const taskPanelOpen = pickingRegion || realmsOpen;
  const toggleInspector = useCallback(() => {
    if (!taskPanelOpen) toggleRightPanel();
    else if (leaveTasks()) openInspectorPanel();
  }, [leaveTasks, openInspectorPanel, taskPanelOpen, toggleRightPanel]);

  const terrainHotkeys: ToolHotkeys = {
    selectTool,
    editPlates: plates.available && !platesBusy ? () => void plates.start() : undefined,
    toggleRegionTool: regions.available ? toggleRegionTool : undefined,
    toggleRealms: realms.available ? toggleRealms : undefined,
    toggleLastBrush: () => {
      if (leaveTasks()) setActiveTool((prev) => (prev === "inspect" ? lastBrush : "inspect"));
    },
    adjustBrushRadius: (scale) =>
      setBrushSettings((prev) => ({
        ...prev,
        radiusKm: Math.max(
          BRUSH_RADIUS_KM.min,
          Math.min(BRUSH_RADIUS_KM.max, Math.round((prev.radiusKm * scale) / 10) * 10),
        ),
      })),
    toggleZenMode,
    toggleErosionPopover,
    toggleLayersPopover: handleToggleLayersPopover,
    toggleRightPanel: toggleInspector,
    togglePlayTimeline: () => {
      if (hasSimulation) toggleTimelinePlaying();
    },
    stepMonth: (delta) => {
      if (hasSimulation) handleSelectMonthStopped(((selectedMonth ?? 0) + delta + 12) % 12);
    },
  };
  const regionHotkeys: ToolHotkeys = {
    selectTool: noop,
    toggleRegionTool: leaveRegions,
    toggleRealms: session.politicalMap ? regionMap.toggleEditRealms : undefined,
    selectRealmTool: regionMap.editingRealms
      ? (tool) => {
          if (tool === "select") regionMap.setTool("inspect");
          else if (tool === "add")
            regionMap.setTool(regionMap.tool === "add_town" ? "inspect" : "add_town");
          else if (tool === "hand_over")
            regionMap.setTool(regionMap.tool === "add_village" ? "inspect" : "add_village");
          else if (tool === "move")
            regionMap.setTool(regionMap.tool === "move" ? "inspect" : "move");
        }
      : undefined,
    toggleLastBrush: noop,
    adjustBrushRadius: noop,
    toggleZenMode,
    toggleErosionPopover: noop,
    toggleLayersPopover,
    toggleRightPanel: () => {
      if (regionMap.editingRealms) {
        regionMap.leaveEditRealms();
        openInspectorPanel();
      } else {
        toggleRightPanel();
      }
    },
    togglePlayTimeline: regionMap.togglePlaying,
    stepMonth: (delta) => regionMap.pickMonth(((regionMap.month ?? 0) + delta + 12) % 12),
  };
  const worldHotkeys = realms.hotkeysOver(terrainHotkeys) ?? terrainHotkeys;
  const toolHotkeys = plates.hotkeys ?? (viewedRegion ? regionHotkeys : worldHotkeys);

  /** Closes the topmost of whatever is open, or puts down what is in hand. */
  const stepBack = () => {
    if (welcomeOpen) setWelcomeOpen(false);
    else if (exportOpen) setExportOpen(false);
    else if (newWorldOpen) {
      // A world being created is cancelled with its own button, not by accident.
      if (!creatingWorld) setNewWorldOpen(false);
    } else if (shortcutsOpen) setShortcutsOpen(false);
    else if (appMenuOpen) setAppMenuOpen(false);
    else if (bookmarksMenuOpen) setBookmarksMenuOpen(false);
    else if (plates.escape()) return;
    else if (erosionPopoverOpen) setErosionPopoverOpen(false);
    else if (layersPopoverOpen) closeLayersPopover();
    else if (viewedRegion && regionMap.escape()) return;
    else if (regions.escape()) return;
    // A brush in hand goes first; while editing realms, there is none.
    else if (showBrushBar) putDownBrush();
    else realms.escape();
  };

  const commands: AppCommands = {
    preferences: openPreferences,
    newProject: openNewProject,
    openProject: handleOpenProject,
    saveProject: () => handleSaveProject(false),
    saveProjectAs: () => handleSaveProject(true),
    exportPack: openExport,
    undo: history.undo,
    redo: history.redo,
    simulate,
    toggleViewMode: () => {
      if (!viewedRegion) setViewMode((m) => (m === "2d" ? "3d" : "2d"));
    },
  };
  const shownCanvas = () => (viewedRegion ? regionCanvasRef.current : canvasHandleRef.current);
  const spacePanActive = useGlobalHotkeys(
    {
      ...commands,
      // On the desktop, the accelerators of the native menu handle every `shortcuts.json` entry.
      ...(runtimeMode === "tauri" ? MENU_ONLY_COMMANDS : {}),
      ...toolHotkeys,
      zoomIn: () => shownCanvas()?.zoomIn(),
      zoomOut: () => shownCanvas()?.zoomOut(),
      resetView: () => shownCanvas()?.resetCamera(),
      toggleShortcutsHelp: () => setShortcutsOpen((o) => !o),
      closeModals: stepBack,
    },
    !preferencesOpen,
  );
  useNativeMenu(
    bridge,
    { ...commands, toggleZenMode: toolHotkeys.toggleZenMode, showShortcuts: openShortcuts },
    !preferencesOpen,
  );

  const hasPlateChanges = plates.hasChanges;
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

  // The listener below must not start over when such work begins or ends: it would open the last
  // file the OS asked for once more.
  const projectBlockedRef = useRef(projectBlocked);
  useEffect(() => {
    projectBlockedRef.current = projectBlocked;
  }, [projectBlocked]);

  // Handle `.aether` OS file-association opens (cold-launch CLI arg + warm macOS open-with).
  useEffect(
    () =>
      listenUntilCleanup((isActive) => {
        const openOsPath = (path: string) => {
          if (!isActive() || projectBlockedRef.current()) return;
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

  const worldLayer = session.loadedRaster?.layer ?? session.activeLayer;
  const renderedLayer = viewedRegion ? (regionMap.raster?.layer ?? regionMap.layer) : worldLayer;
  const showBrushBar = activeTool !== "inspect";

  const timelineElement = useMemo(
    () =>
      hasSimulation && !editingPlates && !viewedRegion ? (
        <TimelineBar
          selectedMonth={selectedMonth}
          playing={timelinePlaying}
          onSelectMonth={handleSelectMonthStopped}
          onTogglePlay={toggleTimelinePlaying}
        />
      ) : null,
    [editingPlates, handleSelectMonthStopped, hasSimulation, selectedMonth, timelinePlaying, toggleTimelinePlaying, viewedRegion],
  );

  const hasRealms = Boolean(session.meta?.realms);

  const layerPopoverElement = useMemo(
    () => (
      <LayerSwitcherPopover
        hasSimulation={hasSimulation}
        activeLayer={session.activeLayer}
        overlays={session.overlays}
        hasRealms={hasRealms}
        hasPlates={plates.available}
        platesLayerActive={platesLayerActive && plates.available}
        onSelectPlatesLayer={selectPlatesLayer}
        onSelectLayer={selectLayer}
        onToggleOverlay={session.toggleOverlay}
        onClose={closeLayersPopover}
      />
    ),
    [
      closeLayersPopover,
      hasRealms,
      hasSimulation,
      plates.available,
      platesLayerActive,
      selectLayer,
      selectPlatesLayer,
      session.activeLayer,
      session.overlays,
      session.toggleOverlay,
    ],
  );

  // Not on `plateMap` itself: that changes with every drag, and new overlays redraw the whole map.
  const showsPlates = plateMap !== null;
  const mapOverlays = useMemo(
    () => (showsPlates ? platesOverlays(session.overlays) : session.overlays),
    [showsPlates, session.overlays],
  );
  const topInsetRightPx = editingPlates
    ? PLATE_PANEL_WIDTH_PX + 2 * PANEL_GAP_PX
    : pickingRegion
      ? REGION_PANEL_WIDTH_PX + 2 * PANEL_GAP_PX
      : realmsOpen
        ? REALMS_PANEL_WIDTH_PX + 2 * PANEL_GAP_PX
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
        canUndo={history.canUndo}
        canRedo={history.canRedo}
        viewMode={viewMode}
        simGrid={session.simGrid}
        simRunning={session.simRunning}
        eroding={session.eroding}
        editingPlates={editingPlates}
        regionName={viewedRegion?.name ?? null}
        regionOutdated={viewedRegion?.outdated ?? false}
        onLeaveRegion={leaveRegions}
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
        showsHistory={!viewedRegion || regionMap.editingRealms}
        onUndo={history.undo}
        onRedo={history.redo}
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
        {/* The world map stays loaded while a regional map takes its place. */}
        <div className={`h-full w-full ${viewedRegion ? "invisible" : ""}`}>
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
            layer={worldLayer}
            month={session.loadedRaster?.month ?? null}
            editWidth={plateMap?.width ?? session.elevation?.width ?? 0}
            editHeight={plateMap?.height ?? session.elevation?.height ?? 0}
            dataWidth={
              plateMap?.width ??
              (viewingPlatesLayer && plateSnapshot ? plateSnapshot.preview.width : (session.loadedRaster?.width ?? 0))
            }
            dataHeight={
              plateMap?.height ??
              (viewingPlatesLayer && plateSnapshot ? plateSnapshot.preview.height : (session.loadedRaster?.height ?? 0))
            }
            elevationBuffer={plateMap?.elevation ?? session.elevation?.bytes ?? null}
            dataBuffer={
              plateMap?.classIds ??
              (viewingPlatesLayer && plateSnapshot ? plateSnapshot.classIds : (session.loadedRaster?.bytes ?? null))
            }
            lakeMaskBuffer={plateMap ? null : (session.lakeMask?.bytes ?? null)}
            plateView={plateMap?.view}
            plateOverlay={plateOverlay}
            regionView={regions.canvasView}
            realmsView={realms.canvasView}
            rivers={session.rivers}
            windField={session.windField}
            oceanCurrentField={session.oceanCurrentField}
            politicalMap={showsPlates ? null : session.politicalMap}
            overlays={mapOverlays}
            pinnedPoint={
              editingPlates || pickingRegion || realmsOpen || realms.inspected
                ? null
                : session.pinnedPoint
            }
            hudInsetLeftPx={layout.hudInsetLeftPx}
            hudInsetRightPx={
              realmsOpen
                ? topInsetRightPx
                : editingPlates || pickingRegion
                  ? PANEL_GAP_PX
                  : layout.hudInsetRightPx
            }
            hudTransitionDisabled={layout.resizing}
            layerPopoverOpen={layersPopoverOpen && !viewedRegion}
            layerPopoverContent={layerPopoverElement}
            onToggleLayerPopover={handleToggleLayersPopover}
            onCloseLayerPopover={closeLayersPopover}
            bottomCenterSlot={timelineElement}
            onHover={handleHover}
            onSelectPoint={handleSelectPoint}
            onBrushStamp={session.handleBrushStamp}
          />
        </div>

        {viewedRegion && (
          <RegionView
            canvasRef={regionCanvasRef}
            region={viewedRegion}
            map={regionMap}
            worldPolitical={session.politicalMap}
            layout={layout}
            overlays={session.overlays}
            theme={theme}
            rendering={rendering}
            onToggleOverlay={session.toggleOverlay}
            onHover={handleHover}
            onLeave={leaveRegions}
            onLocate={locateInRegion}
            onEditOnWorldMap={editOnWorldMap}
            onOpenShortcuts={openShortcuts}
          />
        )}

        {/* Floating Overlay Chrome Layer */}
        {!viewedRegion && (
          <div className="pointer-events-none absolute inset-0">
            <div className="absolute top-3 left-3 z-20 flex items-start gap-2">
              {editingPlates ? (
                <PlateToolRail
                  tool={plateEditor.tool}
                  disabled={plates.rebuilding}
                  onToggleTool={plateEditor.toggleTool}
                  onOpenShortcuts={openShortcuts}
                />
              ) : realmsOpen && realms.saved ? (
                <RealmsToolRail
                  editor={realms.editor}
                  disabled={realms.busy}
                  layersPopoverOpen={layersPopoverOpen}
                  onToggleLayersPopover={handleToggleLayersPopover}
                  onOpenShortcuts={openShortcuts}
                />
              ) : (
                <ToolRail
                  viewMode={viewMode}
                  activeTool={activeTool}
                  erosionPopoverOpen={erosionPopoverOpen}
                  layersPopoverOpen={layersPopoverOpen}
                  rightPanelOpen={layout.rightPanelOpen && !taskPanelOpen}
                  onSelectTool={selectTool}
                  onToggleErosionPopover={toggleErosionPopover}
                  onToggleLayersPopover={handleToggleLayersPopover}
                  onToggleRightPanel={toggleInspector}
                  pickingRegion={pickingRegion}
                  regionDisabled={!regions.available}
                  onToggleRegionTool={toggleRegionTool}
                  realmsOpen={realmsOpen}
                  realmsDisabled={!realms.available}
                  realmsOutdated={realms.isOutdated}
                  onToggleRealms={toggleRealms}
                  onOpenShortcuts={openShortcuts}
                  onEditPlates={plates.available ? plates.start : undefined}
                  editPlatesDisabled={platesBusy}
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
              {editingPlates && (
                <PlateModeBar
                  mode={plates}
                  buildProgress={session.worldBuildProgress}
                  onCancelBuild={session.handleCancelCreateWorld}
                />
              )}
              {realmsOpen && realms.saved && (
                <RealmsOptionsBar
                  editor={realms.editor}
                  guide={realms.guide}
                  selection={realms.selection}
                  disabled={realms.busy}
                  onDone={realms.leave}
                />
              )}
              {session.simRunning && <SimProgressCard progress={session.simProgress} />}
            </div>

            {editingPlates && (
              <PlateInfoPanel
                painting={
                  plateEditor.tool === "continent" && !plates.rebuilding ? plateEditor.geology : null
                }
                selected={plateEditor.selected}
                boundary={plateEditor.boundary}
                isBlank={plateEditor.isBlank}
                onJoin={plateEditor.joinPlates}
                editable={!plates.rebuilding}
                onEdit={plateEditor.apply}
                onRemoveContinent={plateEditor.removeContinent}
              />
            )}
            {pickingRegion && (
              <RegionSetupPanel mode={regions} onShowFrame={showFrame} />
            )}
            {realmsOpen && (
              <RealmsPanel mode={realms} onLocate={locateRealmPick} />
            )}
            {layout.rightPanelOpen && !editingPlates && !taskPanelOpen && (
              <CellInspectorPanel
                widthPx={layout.rightPanelWidth}
                resizing={layout.resizing}
                tab={layout.rightTab}
                inspection={session.inspection}
                political={
                  realms.guide && realms.inspected
                    ? {
                        guide: realms.guide,
                        selection: realms.inspected,
                        climate: realms.climate,
                        onSelect: realms.selectInspected,
                        onLocate: locateRealmPick,
                        onEditRealms: toggleRealms,
                        onCreateRegion: (focus, label) => {
                          if (leaveRealms()) void regions.startFromFocus(focus, label, showFrame);
                        },
                      }
                    : null
                }
                selectedMonth={selectedMonth}
                lastSelectedMonth={session.lastSelectedMonth}
                params={session.params}
                simSummary={session.simSummary}
                rivers={session.rivers}
                onTabChange={layout.setRightTab}
                onClose={closeRightPanel}
                onSelectMonth={handleSelectMonthStopped}
                onUpdateParam={session.updateParam}
                onUpdateParams={session.updateParams}
                onStartResize={startRightResize}
                onMoveResize={layout.movePanelResize}
                onEndResize={layout.endPanelResize}
                onResetWidth={resetRightWidth}
              />
            )}
          </div>
        )}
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
        editingPlates={showsPlates}
        viewingPlates={viewingPlatesLayer}
        region={viewedRegion ? "view" : pickingRegion ? "pick" : null}
        showsRealms={realmsOpen}
        realmTool={realmsOpen && realms.saved ? realms.editor.tool : null}
        meta={session.meta}
        politicalMap={session.politicalMap}
        provinceOf={viewedRegion ? regionMap.provinceOf : null}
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
      <PlateModeDialog mode={plates} />
      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
      {welcomeOpen && (
        <WelcomeModal
          open={welcomeOpen}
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
          activeLayer={viewedRegion ? regionMap.layer : session.activeLayer}
          selectedMonth={viewedRegion ? regionMap.month : selectedMonth}
          bookmarks={session.meta?.bookmarks ?? []}
          region={viewedRegion}
          isTauri={runtimeMode === "tauri"}
          onClose={() => setExportOpen(false)}
          onRunExport={viewedRegion ? session.handleRunRegionExport : session.handleRunExport}
        />
      )}
      </div>
    </UnitSystemContext>
  );
}

export default App;
