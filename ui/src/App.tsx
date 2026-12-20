import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as Slider from "@radix-ui/react-slider";
import * as Tabs from "@radix-ui/react-tabs";
import {
  Activity,
  Calendar,
  ChevronLeft,
  ChevronRight,
  Compass,
  Eye,
  FilePlus2,
  Globe2,
  Layers,
  Map as MapIcon,
  MapPin,
  Maximize2,
  Play,
  Redo2,
  SlidersHorizontal,
  Undo2,
  X,
} from "lucide-react";

import {
  createEngineBridge,
  DEFAULT_PLANET_PARAMS,
  DISPLAY_LAYERS,
  getRuntimeMode,
  LAYER_SPECS,
} from "./bridge";
import type {
  BrushKind,
  CellClimateReport,
  DirtyPatch,
  HeightmapImportConfig,
  LayerId,
  NewWorldSpec,
  PlanetParams,
  RiverNetwork,
  SimProgress,
  SimSummary,
  WorldMeta,
} from "./bridge";
import { BrushOptionsBar } from "./components/BrushOptionsBar";
import { Climograph } from "./components/Climograph";
import { NewWorldModal } from "./components/NewWorldModal";
import { ShortcutsModal } from "./components/ShortcutsModal";
import { TimelineBar } from "./components/TimelineBar";
import { ToolRail } from "./components/ToolRail";
import { WebGLMapCanvas } from "./components/WebGLMapCanvas";
import type {
  BrushStampEvent,
  HoverSample,
  WebGLMapCanvasHandle,
} from "./components/WebGLMapCanvas";
import { MONTH_LABELS } from "./lib/colorscales";
import {
  DEFAULT_BRUSH_SETTINGS,
  dispatchHotkey,
  isEditableEventTarget,
} from "./lib/hotkeys";
import type { ActiveTool, BrushSettings } from "./lib/hotkeys";
import { DEFAULT_OVERLAY_OPTIONS } from "./webgl/types";
import type { OverlayOptions, ViewMode } from "./webgl/types";

interface VectorFieldState {
  u: ArrayBuffer;
  v: ArrayBuffer;
  width: number;
  height: number;
}

const LEFT_PANEL_DEFAULT_PX = 240;
const LEFT_PANEL_MIN_PX = 216;
const LEFT_PANEL_MAX_PX = 380;
const RIGHT_PANEL_DEFAULT_PX = 288;
const RIGHT_PANEL_MIN_PX = 256;
const RIGHT_PANEL_MAX_PX = 480;
const MIN_CENTER_CANVAS_PX = 320;

const LEFT_PANEL_STORAGE_KEY = "aethermaps.leftPanelWidthPx";
const RIGHT_PANEL_STORAGE_KEY = "aethermaps.rightPanelWidthPx";

function readStoredWidth(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return fallback;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) return fallback;
    return Math.round(Math.max(min, Math.min(max, parsed)));
  } catch {
    return fallback;
  }
}

function writeStoredWidth(key: string, widthPx: number): void {
  try {
    window.localStorage.setItem(key, String(Math.round(widthPx)));
  } catch {
    // Ignore restricted storage environments.
  }
}

const OVERLAY_TOGGLES: readonly {
  key: keyof OverlayOptions;
  label: string;
  requiresSimulation: boolean;
}[] = [
  { key: "hillshade", label: "Hillshade", requiresSimulation: false },
  { key: "coastlines", label: "Coastlines", requiresSimulation: false },
  { key: "isolines", label: "Isolines", requiresSimulation: false },
  { key: "graticule", label: "Graticule", requiresSimulation: false },
  { key: "lakes", label: "Lakes", requiresSimulation: true },
  { key: "rivers", label: "Rivers", requiresSimulation: true },
  { key: "winds", label: "Wind Flow", requiresSimulation: true },
  { key: "oceanCurrents", label: "Ocean Gyres", requiresSimulation: true },
];

export function App() {
  const bridge = useMemo(() => createEngineBridge(), []);
  const runtimeMode = useMemo(() => getRuntimeMode(), []);
  const canvasHandleRef = useRef<WebGLMapCanvasHandle | null>(null);

  const [meta, setMeta] = useState<WorldMeta | null>(null);
  const [params, setParams] = useState<PlanetParams>(DEFAULT_PLANET_PARAMS);
  const [paramsDirty, setParamsDirty] = useState(false);

  // Floating studio panel state (collapsible + resizable)
  const [leftPanelOpen, setLeftPanelOpen] = useState(true);
  const [rightPanelOpen, setRightPanelOpen] = useState(false);
  const [leftPanelWidth, setLeftPanelWidth] = useState<number>(() =>
    readStoredWidth(
      LEFT_PANEL_STORAGE_KEY,
      LEFT_PANEL_DEFAULT_PX,
      LEFT_PANEL_MIN_PX,
      LEFT_PANEL_MAX_PX,
    ),
  );
  const [rightPanelWidth, setRightPanelWidth] = useState<number>(() =>
    readStoredWidth(
      RIGHT_PANEL_STORAGE_KEY,
      RIGHT_PANEL_DEFAULT_PX,
      RIGHT_PANEL_MIN_PX,
      RIGHT_PANEL_MAX_PX,
    ),
  );
  const [resizingPanel, setResizingPanel] = useState<"left" | "right" | null>(null);
  const resizeSessionRef = useRef<{
    side: "left" | "right";
    startX: number;
    startWidth: number;
    pointerId: number;
  } | null>(null);
  const [leftTab, setLeftTab] = useState<"layers" | "planet">("layers");
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [newWorldOpen, setNewWorldOpen] = useState(false);
  const [creatingWorld, setCreatingWorld] = useState(false);
  const savedPanelsRef = useRef<{ left: boolean; right: boolean }>({ left: true, right: false });

  // Tool, brush & undo/redo state
  const [viewMode, setViewMode] = useState<ViewMode>("2d");
  const [activeTool, setActiveTool] = useState<ActiveTool>("inspect");
  const [lastBrush, setLastBrush] = useState<BrushKind>("raise");
  const [brushSettings, setBrushSettings] = useState<BrushSettings>(DEFAULT_BRUSH_SETTINGS);
  const [spacePanActive, setSpacePanActive] = useState(false);
  const [canUndo, setCanUndo] = useState(false);
  const [canRedo, setCanRedo] = useState(false);
  const [terrainDirty, setTerrainDirty] = useState(false);
  const [toastMessage, setToastMessage] = useState<string | null>(null);
  const brushQueueRef = useRef<Promise<void>>(Promise.resolve());

  // Layer, timeline & overlay state
  const [activeLayer, setActiveLayer] = useState<LayerId>("elevation");
  const [selectedMonth, setSelectedMonth] = useState<number | null>(null);
  const [lastSelectedMonth, setLastSelectedMonth] = useState<number>(0);
  const [timelinePlaying, setTimelinePlaying] = useState(false);
  const [overlays, setOverlays] = useState<OverlayOptions>(DEFAULT_OVERLAY_OPTIONS);

  const [elevationBuffer, setElevationBuffer] = useState<ArrayBuffer | null>(null);
  const [loadedRaster, setLoadedRaster] = useState<{
    layer: LayerId;
    month: number | null;
    buffer: ArrayBuffer;
  } | null>(null);
  const [lakeMaskBuffer, setLakeMaskBuffer] = useState<ArrayBuffer | null>(null);
  const [rivers, setRivers] = useState<RiverNetwork | null>(null);
  const [windField, setWindField] = useState<VectorFieldState | null>(null);
  const [oceanCurrentField, setOceanCurrentField] = useState<VectorFieldState | null>(null);

  const [simRunning, setSimRunning] = useState(false);
  const [simProgress, setSimProgress] = useState<SimProgress | null>(null);
  const [simSummary, setSimSummary] = useState<SimSummary | null>(null);
  const [hoverSample, setHoverSample] = useState<HoverSample | null>(null);
  const [pinnedPoint, setPinnedPoint] = useState<{ lat: number; lon: number } | null>(null);
  const [inspection, setInspection] = useState<CellClimateReport | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const activeSpec = LAYER_SPECS[activeLayer];
  const showBrushBar = activeTool !== "inspect" && viewMode === "2d";

  const showToast = useCallback((msg: string) => {
    setToastMessage(msg);
  }, []);

  useEffect(() => {
    if (!toastMessage) return;
    const timer = window.setTimeout(() => setToastMessage(null), 2400);
    return () => window.clearTimeout(timer);
  }, [toastMessage]);

  const loadLayer = useCallback(
    async (layer: LayerId, month: number | null) => {
      const spec = LAYER_SPECS[layer];
      const effectiveMonth = spec.supportsMonth ? month : null;
      const buf = await bridge.fetchLayerBinary(layer, effectiveMonth ?? undefined);
      setLoadedRaster({ layer, month: effectiveMonth, buffer: buf });
      if (layer === "elevation") {
        setElevationBuffer(buf);
      }
    },
    [bridge],
  );

  const loadSimOverlays = useCallback(
    async (worldMeta: WorldMeta, month: number | null) => {
      const windMonth = month ?? 0;
      const [lakeBuf, riverNet, wu, wv, ou, ov] = await Promise.all([
        bridge.fetchLayerBinary("lake_mask"),
        bridge.fetchRiverNetwork(600),
        bridge.fetchLayerBinary("wind_u", windMonth),
        bridge.fetchLayerBinary("wind_v", windMonth),
        bridge.fetchLayerBinary("ocean_current_u"),
        bridge.fetchLayerBinary("ocean_current_v"),
      ]);
      setLakeMaskBuffer(lakeBuf);
      setRivers(riverNet);
      setWindField({
        u: wu,
        v: wv,
        width: worldMeta.sim_width,
        height: worldMeta.sim_height,
      });
      setOceanCurrentField({
        u: ou,
        v: ov,
        width: worldMeta.sim_width,
        height: worldMeta.sim_height,
      });
    },
    [bridge],
  );

  useEffect(() => {
    let cancelled = false;
    async function bootstrap() {
      try {
        setErrorMessage(null);
        const worldMeta = await bridge.getWorldMeta();
        if (cancelled) return;
        setMeta(worldMeta);
        setParams(worldMeta.params);
        setCanUndo(worldMeta.undo_depth > 0);
        setCanRedo(worldMeta.redo_depth > 0);

        const elevBuf = await bridge.fetchLayerBinary("elevation");
        if (cancelled) return;
        setElevationBuffer(elevBuf);
        setLoadedRaster({ layer: "elevation", month: null, buffer: elevBuf });

        if (worldMeta.has_simulation) {
          await loadSimOverlays(worldMeta, null);
        }
      } catch (err) {
        if (!cancelled) {
          setErrorMessage(err instanceof Error ? err.message : String(err));
        }
      }
    }
    void bootstrap();
    return () => {
      cancelled = true;
    };
  }, [bridge, loadSimOverlays]);

  const handleSelectLayer = useCallback(
    async (layer: LayerId) => {
      const spec = LAYER_SPECS[layer];
      if (spec.requiresSimulation && !meta?.has_simulation) {
        return;
      }
      setActiveLayer(layer);
      const monthForLayer = spec.supportsMonth ? selectedMonth : null;
      try {
        setErrorMessage(null);
        await loadLayer(layer, monthForLayer);
      } catch (err) {
        setErrorMessage(err instanceof Error ? err.message : String(err));
      }
    },
    [loadLayer, meta?.has_simulation, selectedMonth],
  );

  const handleSelectMonth = useCallback(
    async (month: number | null) => {
      setSelectedMonth(month);
      if (month !== null) {
        setLastSelectedMonth(month);
      }
      if (!meta?.has_simulation) {
        return;
      }
      try {
        setErrorMessage(null);
        const tasks: Promise<void>[] = [];
        if (activeSpec.supportsMonth) {
          tasks.push(loadLayer(activeLayer, month));
        }
        const windMonth = month ?? 0;
        tasks.push(
          Promise.all([
            bridge.fetchLayerBinary("wind_u", windMonth),
            bridge.fetchLayerBinary("wind_v", windMonth),
          ]).then(([wu, wv]) => {
            setWindField({
              u: wu,
              v: wv,
              width: meta.sim_width,
              height: meta.sim_height,
            });
          }),
        );
        await Promise.all(tasks);
      } catch (err) {
        setErrorMessage(err instanceof Error ? err.message : String(err));
      }
    },
    [activeLayer, activeSpec.supportsMonth, bridge, loadLayer, meta],
  );

  // Seasonal playback timer when TimelineBar play button is active
  useEffect(() => {
    if (!timelinePlaying || !meta?.has_simulation) {
      return;
    }
    const timer = window.setInterval(() => {
      const next = selectedMonth === null ? 0 : (selectedMonth + 1) % 12;
      void handleSelectMonth(next);
    }, 650);
    return () => window.clearInterval(timer);
  }, [handleSelectMonth, meta?.has_simulation, selectedMonth, timelinePlaying]);

  const handleSimulate = useCallback(async () => {
    if (simRunning || !meta) return;
    setSimRunning(true);
    setErrorMessage(null);
    try {
      const summary = await bridge.runSimulation(params, (progress) => {
        setSimProgress(progress);
      });
      setSimSummary(summary);
      setParamsDirty(false);
      setTerrainDirty(false);
      const updatedMeta = await bridge.getWorldMeta();
      setMeta(updatedMeta);
      setCanUndo(updatedMeta.undo_depth > 0);
      setCanRedo(updatedMeta.redo_depth > 0);

      const elevBuf = await bridge.fetchLayerBinary("elevation");
      setElevationBuffer(elevBuf);

      const nextLayer: LayerId = activeLayer === "elevation" ? "biome" : activeLayer;
      setActiveLayer(nextLayer);
      await Promise.all([
        loadLayer(nextLayer, LAYER_SPECS[nextLayer].supportsMonth ? selectedMonth : null),
        loadSimOverlays(updatedMeta, selectedMonth),
      ]);

      if (pinnedPoint) {
        const updatedInspect = await bridge.inspectPoint(pinnedPoint.lat, pinnedPoint.lon);
        setInspection(updatedInspect);
      }
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setSimRunning(false);
    }
  }, [
    activeLayer,
    bridge,
    loadLayer,
    loadSimOverlays,
    meta,
    params,
    pinnedPoint,
    selectedMonth,
    simRunning,
  ]);

  const handleInspectPoint = useCallback(
    async (lat: number, lon: number) => {
      setPinnedPoint({ lat, lon });
      setRightPanelOpen(true);
      try {
        setErrorMessage(null);
        const report = await bridge.inspectPoint(lat, lon);
        setInspection(report);
      } catch (err) {
        setErrorMessage(err instanceof Error ? err.message : String(err));
      }
    },
    [bridge],
  );

  const applyPatchResult = useCallback((patch: DirtyPatch) => {
    canvasHandleRef.current?.applyElevationPatch(patch);
    setCanUndo(patch.canUndo);
    setCanRedo(patch.canRedo);
    setTerrainDirty(true);
  }, []);

  const handleBrushStamp = useCallback(
    (stamp: BrushStampEvent) => {
      if (activeTool === "inspect") return;
      const stroke = {
        kind: activeTool,
        lat_deg: stamp.lat,
        lon_deg: stamp.lon,
        radius_km: brushSettings.radiusKm,
        strength: brushSettings.strength,
        falloff: brushSettings.falloff,
        target_elevation_m:
          activeTool === "set_altitude"
            ? brushSettings.targetElevationM
            : activeTool === "flatten" && stamp.flattenAnchorM !== null
              ? stamp.flattenAnchorM
              : undefined,
        lock: brushSettings.lock,
        stroke_id: stamp.strokeId,
      };
      // Serialize brush IPC stamps cleanly in order so fast drags never race
      brushQueueRef.current = brushQueueRef.current
        .then(async () => {
          const patch = await bridge.applyBrush(stroke);
          applyPatchResult(patch);
        })
        .catch((err) => {
          setErrorMessage(err instanceof Error ? err.message : String(err));
        });
    },
    [activeTool, applyPatchResult, bridge, brushSettings],
  );

  const handleUndo = useCallback(async () => {
    try {
      await brushQueueRef.current;
      const patch = await bridge.undoTerrain();
      if (patch) {
        applyPatchResult(patch);
      } else {
        setCanUndo(false);
      }
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    }
  }, [applyPatchResult, bridge]);

  const handleRedo = useCallback(async () => {
    try {
      await brushQueueRef.current;
      const patch = await bridge.redoTerrain();
      if (patch) {
        applyPatchResult(patch);
      } else {
        setCanRedo(false);
      }
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    }
  }, [applyPatchResult, bridge]);

  const resetWorldSession = useCallback(
    async (newMeta: WorldMeta) => {
      setMeta(newMeta);
      setParams(newMeta.params);
      setParamsDirty(false);
      setTerrainDirty(false);
      setCanUndo(newMeta.undo_depth > 0);
      setCanRedo(newMeta.redo_depth > 0);
      setActiveLayer("elevation");
      setSelectedMonth(null);
      setTimelinePlaying(false);
      setSimSummary(null);
      setLakeMaskBuffer(null);
      setRivers(null);
      setWindField(null);
      setOceanCurrentField(null);
      setPinnedPoint(null);
      setInspection(null);
      setRightPanelOpen(false);
      const elevBuf = await bridge.fetchLayerBinary("elevation");
      setElevationBuffer(elevBuf);
      setLoadedRaster({ layer: "elevation", month: null, buffer: elevBuf });
      canvasHandleRef.current?.resetCamera();
    },
    [bridge],
  );

  const handleCreateWorld = useCallback(
    async (spec: NewWorldSpec) => {
      setCreatingWorld(true);
      try {
        setErrorMessage(null);
        const newMeta = await bridge.createWorld(spec);
        await resetWorldSession(newMeta);
        showToast(`Created ${newMeta.name} (${newMeta.edit_width}×${newMeta.edit_height})`);
      } finally {
        setCreatingWorld(false);
      }
    },
    [bridge, resetWorldSession, showToast],
  );

  const handleImportHeightmap = useCallback(
    async (pngBytes: ArrayBuffer, cfg: HeightmapImportConfig) => {
      setCreatingWorld(true);
      try {
        setErrorMessage(null);
        const newMeta = await bridge.importHeightmap(pngBytes, cfg);
        await resetWorldSession(newMeta);
        showToast(`Imported ${newMeta.name} (${newMeta.edit_width}×${newMeta.edit_height})`);
      } finally {
        setCreatingWorld(false);
      }
    },
    [bridge, resetWorldSession, showToast],
  );

  const selectTool = useCallback((tool: ActiveTool) => {
    setActiveTool(tool);
    if (tool !== "inspect") {
      setLastBrush(tool);
      setViewMode("2d");
    }
  }, []);

  const toggleZenMode = useCallback(() => {
    if (leftPanelOpen || rightPanelOpen) {
      savedPanelsRef.current = { left: leftPanelOpen, right: rightPanelOpen };
      setLeftPanelOpen(false);
      setRightPanelOpen(false);
    } else {
      const prev = savedPanelsRef.current;
      setLeftPanelOpen(prev.left || !prev.right);
      setRightPanelOpen(prev.right);
    }
  }, [leftPanelOpen, rightPanelOpen]);

  // Global creative-studio hotkeys + Spacebar temporary pan override
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code === "Space" && !isEditableEventTarget(event.target)) {
        event.preventDefault();
        setSpacePanActive(true);
        return;
      }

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
        simulate: () => void handleSimulate(),
        undo: () => void handleUndo(),
        redo: () => void handleRedo(),
        togglePlayTimeline: () => {
          if (meta?.has_simulation) {
            setTimelinePlaying((p) => !p);
          }
        },
        stepMonth: (delta) => {
          if (!meta?.has_simulation) return;
          setTimelinePlaying(false);
          const cur = selectedMonth ?? 0;
          const next = (cur + delta + 12) % 12;
          void handleSelectMonth(next);
        },
        toggleShortcutsHelp: () => setShortcutsOpen((o) => !o),
        closeModals: () => {
          if (newWorldOpen) {
            setNewWorldOpen(false);
          } else if (shortcutsOpen) {
            setShortcutsOpen(false);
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
    handleRedo,
    handleSelectMonth,
    handleSimulate,
    handleUndo,
    lastBrush,
    meta?.has_simulation,
    newWorldOpen,
    selectedMonth,
    selectTool,
    shortcutsOpen,
    toggleZenMode,
  ]);

  const toggleOverlay = (key: keyof OverlayOptions) => {
    setOverlays((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const updateParam = <K extends keyof PlanetParams>(key: K, value: PlanetParams[K]) => {
    setParams((prev) => ({ ...prev, [key]: value }));
    setParamsDirty(true);
  };

  const renderedLayer = loadedRaster?.layer ?? activeLayer;
  const renderedSpec = LAYER_SPECS[renderedLayer];
  const dataWidth =
    renderedSpec.grid === "sim" ? (meta?.sim_width ?? 0) : (meta?.edit_width ?? 0);
  const dataHeight =
    renderedSpec.grid === "sim" ? (meta?.sim_height ?? 0) : (meta?.edit_height ?? 0);

  const isZen = !leftPanelOpen && !rightPanelOpen;
  const simStale = Boolean(
    meta?.has_simulation && (meta.simulation_stale || paramsDirty || terrainDirty),
  );

  // Clear floating panels cleanly so canvas legend, timeline & zoom controls never overlap them
  const hudInsetLeftPx = leftPanelOpen ? 64 + leftPanelWidth + 12 : 68;
  const hudInsetRightPx = rightPanelOpen ? 12 + rightPanelWidth + 12 : 12;

  const startPanelResize = useCallback(
    (side: "left" | "right", event: React.PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      event.currentTarget.setPointerCapture(event.pointerId);
      resizeSessionRef.current = {
        side,
        startX: event.clientX,
        startWidth: side === "left" ? leftPanelWidth : rightPanelWidth,
        pointerId: event.pointerId,
      };
      setResizingPanel(side);
    },
    [leftPanelWidth, rightPanelWidth],
  );

  const movePanelResize = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      const session = resizeSessionRef.current;
      if (!session || session.pointerId !== event.pointerId) return;
      const dx = event.clientX - session.startX;
      const viewportW = window.innerWidth;
      if (session.side === "left") {
        const rightOccupied = rightPanelOpen ? rightPanelWidth + 24 : 12;
        const maxAvailable = Math.max(
          LEFT_PANEL_MIN_PX,
          Math.min(LEFT_PANEL_MAX_PX, viewportW - 64 - rightOccupied - MIN_CENTER_CANVAS_PX),
        );
        const nextW = Math.round(
          Math.max(LEFT_PANEL_MIN_PX, Math.min(maxAvailable, session.startWidth + dx)),
        );
        setLeftPanelWidth(nextW);
      } else {
        const leftOccupied = leftPanelOpen ? 64 + leftPanelWidth + 12 : 68;
        const maxAvailable = Math.max(
          RIGHT_PANEL_MIN_PX,
          Math.min(RIGHT_PANEL_MAX_PX, viewportW - leftOccupied - 12 - MIN_CENTER_CANVAS_PX),
        );
        const nextW = Math.round(
          Math.max(RIGHT_PANEL_MIN_PX, Math.min(maxAvailable, session.startWidth - dx)),
        );
        setRightPanelWidth(nextW);
      }
    },
    [leftPanelOpen, leftPanelWidth, rightPanelOpen, rightPanelWidth],
  );

  const endPanelResize = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      const session = resizeSessionRef.current;
      if (!session || session.pointerId !== event.pointerId) return;
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      if (session.side === "left") {
        writeStoredWidth(LEFT_PANEL_STORAGE_KEY, leftPanelWidth);
      } else {
        writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, rightPanelWidth);
      }
      resizeSessionRef.current = null;
      setResizingPanel(null);
    },
    [leftPanelWidth, rightPanelWidth],
  );

  const resetPanelWidth = useCallback((side: "left" | "right") => {
    if (side === "left") {
      setLeftPanelWidth(LEFT_PANEL_DEFAULT_PX);
      writeStoredWidth(LEFT_PANEL_STORAGE_KEY, LEFT_PANEL_DEFAULT_PX);
    } else {
      setRightPanelWidth(RIGHT_PANEL_DEFAULT_PX);
      writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, RIGHT_PANEL_DEFAULT_PX);
    }
  }, []);

  // Derived seasonal metrics for the inspected cell
  const seasonalMetrics = useMemo(() => {
    const temps = inspection?.monthly_temp_c;
    const precips = inspection?.monthly_precip_mm;
    if (!temps || !precips || temps.length !== 12 || precips.length !== 12) {
      return null;
    }
    const minT = Math.min(...temps);
    const maxT = Math.max(...temps);
    const rangeT = maxT - minT;
    const monthTemp = selectedMonth !== null ? (temps[selectedMonth] ?? null) : null;
    const monthPrecip = selectedMonth !== null ? (precips[selectedMonth] ?? null) : null;
    const meanT = inspection.mean_temp_c ?? 0;
    const totalP = inspection.annual_precip_mm ?? precips.reduce((a, b) => a + b, 0);
    return {
      minT,
      maxT,
      rangeT,
      monthTemp,
      monthTempDelta: monthTemp !== null ? monthTemp - meanT : null,
      monthPrecip,
      monthPrecipSharePct:
        monthPrecip !== null && totalP > 1 ? Math.round((monthPrecip / totalP) * 100) : null,
    };
  }, [inspection, selectedMonth]);

  const timelineElement = meta?.has_simulation ? (
    <TimelineBar
      selectedMonth={selectedMonth}
      playing={timelinePlaying}
      onSelectMonth={(m) => {
        setTimelinePlaying(false);
        void handleSelectMonth(m);
      }}
      onTogglePlay={() => setTimelinePlaying((p) => !p)}
    />
  ) : null;

  return (
    <div data-testid="app-shell" className="flex h-full w-full flex-col bg-slate-950 text-slate-100">
      {/* Slim Studio Top Bar */}
      <header className="flex h-11 shrink-0 items-center justify-between border-b border-slate-800 bg-slate-900/95 px-3">
        <div className="flex items-center gap-2.5">
          <div className="flex items-center gap-1.5 font-semibold tracking-tight text-slate-100">
            <Globe2 className="h-4 w-4 text-sky-400" />
            <span className="text-sm">AetherMaps</span>
          </div>
          <span
            data-testid="runtime-badge"
            className="hidden rounded-full border border-slate-700/80 bg-slate-800/80 px-2 py-0.5 text-[10px] font-medium text-slate-300 xl:inline"
          >
            {runtimeMode === "tauri" ? "Tauri Desktop" : "HTTP Dev Bridge"}
          </span>
          {meta && (
            <span
              data-testid="world-meta-badge"
              className="hidden text-xs text-slate-400 lg:inline"
            >
              {meta.name} · {meta.edit_width}×{meta.edit_height} edit
            </span>
          )}
          <div className="ml-1 flex items-center gap-1 border-l border-slate-800 pl-2">
            <button
              type="button"
              data-testid="new-world-btn"
              title="Create new world or import PNG heightmap"
              onClick={() => setNewWorldOpen(true)}
              className="inline-flex items-center gap-1 rounded-md border border-slate-700/80 bg-slate-800/70 px-2 py-0.5 text-[11px] font-medium text-slate-200 transition hover:bg-slate-800 hover:text-white"
            >
              <FilePlus2 className="h-3 w-3 text-sky-400" />
              <span>New</span>
            </button>
            <button
              type="button"
              data-testid="undo-btn"
              disabled={!canUndo}
              title="Undo terrain edit (⌘Z)"
              onClick={() => void handleUndo()}
              className="rounded p-1 text-slate-300 transition hover:bg-slate-800 hover:text-white disabled:cursor-not-allowed disabled:text-slate-600 disabled:hover:bg-transparent"
            >
              <Undo2 className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              data-testid="redo-btn"
              disabled={!canRedo}
              title="Redo terrain edit (⇧⌘Z)"
              onClick={() => void handleRedo()}
              className="rounded p-1 text-slate-300 transition hover:bg-slate-800 hover:text-white disabled:cursor-not-allowed disabled:text-slate-600 disabled:hover:bg-transparent"
            >
              <Redo2 className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {/* Center 2D / 3D Globe Toggle */}
        <div className="flex items-center rounded-md border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
          <button
            type="button"
            data-testid="view-mode-2d"
            title="2D Equirectangular Map (G)"
            onClick={() => setViewMode("2d")}
            className={`inline-flex items-center gap-1.5 rounded px-2.5 py-0.5 font-medium transition ${
              viewMode === "2d"
                ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <MapIcon className="h-3.5 w-3.5" />
            <span>2D Map</span>
          </button>
          <button
            type="button"
            data-testid="view-mode-3d"
            title="3D Globe Preview (G)"
            onClick={() => setViewMode("3d")}
            className={`inline-flex items-center gap-1.5 rounded px-2.5 py-0.5 font-medium transition ${
              viewMode === "3d"
                ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <Globe2 className="h-3.5 w-3.5" />
            <span>3D Globe</span>
          </button>
        </div>

        {/* Right Actions: Zen Focus + Simulate */}
        <div className="flex items-center gap-2">
          {simRunning && simProgress && (
            <div
              data-testid="sim-progress"
              className="flex items-center gap-1.5 text-xs text-sky-300"
            >
              <Activity className="h-3.5 w-3.5 animate-pulse" />
              <span className="hidden md:inline">
                {simProgress.stage_label} ({Math.round(simProgress.fraction * 100)}%)
              </span>
            </div>
          )}
          <button
            type="button"
            data-testid="zen-mode-btn"
            title="Toggle Zen Focus Mode (Tab)"
            onClick={toggleZenMode}
            className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-xs font-medium transition ${
              isZen
                ? "border-sky-500/50 bg-sky-500/20 text-sky-300"
                : "border-slate-700/80 bg-slate-800/70 text-slate-300 hover:bg-slate-800"
            }`}
          >
            <Maximize2 className="h-3 w-3" />
            <span className="hidden sm:inline">{isZen ? "Panels" : "Zen"}</span>
          </button>
          <button
            type="button"
            data-testid="simulate-button"
            title="Run climate & hydrology simulation (⌘↵)"
            disabled={simRunning || !meta}
            onClick={() => void handleSimulate()}
            className="relative inline-flex items-center gap-1.5 rounded-md bg-sky-500 px-3 py-1 text-xs font-semibold text-slate-950 shadow-xs transition hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {simStale && (
              <span
                title="Parameters or terrain changed since last simulation"
                className="h-2 w-2 rounded-full bg-amber-950 ring-2 ring-amber-300"
              />
            )}
            <Play className="h-3 w-3 fill-current" />
            <span>{simRunning ? "Simulating..." : "Simulate"}</span>
          </button>
        </div>
      </header>

      {errorMessage && (
        <div
          role="alert"
          data-testid="error-banner"
          className="border-b border-rose-800 bg-rose-950/90 px-4 py-1.5 text-xs text-rose-200"
        >
          {errorMessage}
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
          month={loadedRaster?.month ?? null}
          editWidth={meta?.edit_width ?? 0}
          editHeight={meta?.edit_height ?? 0}
          dataWidth={dataWidth}
          dataHeight={dataHeight}
          elevationBuffer={elevationBuffer}
          dataBuffer={loadedRaster?.buffer ?? null}
          lakeMaskBuffer={lakeMaskBuffer}
          rivers={rivers}
          windField={windField}
          oceanCurrentField={oceanCurrentField}
          overlays={overlays}
          pinnedPoint={pinnedPoint}
          hudInsetLeftPx={hudInsetLeftPx}
          hudInsetRightPx={hudInsetRightPx}
          hudTransitionDisabled={resizingPanel !== null}
          bottomCenterSlot={timelineElement}
          onHover={setHoverSample}
          onSelectPoint={(lat, lon) => void handleInspectPoint(lat, lon)}
          onBrushStamp={handleBrushStamp}
        />

        {/* Floating Overlay Chrome Layer */}
        <div className="pointer-events-none absolute inset-0">
          {/* Floating Left Tool Rail */}
          <div className="absolute top-3 left-3">
            <ToolRail
              viewMode={viewMode}
              activeTool={activeTool}
              leftPanelOpen={leftPanelOpen}
              rightPanelOpen={rightPanelOpen}
              onSelectTool={selectTool}
              onToggleLeftPanel={() => setLeftPanelOpen((o) => !o)}
              onToggleRightPanel={() => setRightPanelOpen((o) => !o)}
              onOpenShortcuts={() => setShortcutsOpen(true)}
            />
          </div>

          {/* Floating Collapsible & Resizable Left Panel (Layers | Planet) */}
          {leftPanelOpen && (
            <aside
              data-testid="left-panel"
              style={{ width: `${leftPanelWidth}px` }}
              className="pointer-events-auto absolute top-3 bottom-3 left-16 flex flex-col overflow-hidden rounded-xl border border-slate-700/70 bg-slate-950/82 shadow-2xl backdrop-blur-md"
            >
              <Tabs.Root
                value={leftTab}
                onValueChange={(v) => setLeftTab(v === "planet" ? "planet" : "layers")}
                className="flex h-full flex-col"
              >
                <div className="flex items-center justify-between border-b border-slate-800/90 px-2.5 py-2">
                  <Tabs.List className="flex items-center gap-1 rounded-md bg-slate-900/90 p-0.5 text-[11px]">
                    <Tabs.Trigger
                      value="layers"
                      data-testid="tab-layers"
                      className="inline-flex items-center gap-1 rounded px-2 py-1 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
                    >
                      <Layers className="h-3 w-3" />
                      <span>Layers</span>
                    </Tabs.Trigger>
                    <Tabs.Trigger
                      value="planet"
                      data-testid="tab-planet"
                      className="inline-flex items-center gap-1 rounded px-2 py-1 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
                    >
                      <SlidersHorizontal className="h-3 w-3" />
                      <span>Planet</span>
                    </Tabs.Trigger>
                  </Tabs.List>
                  <button
                    type="button"
                    title="Collapse panel (L)"
                    onClick={() => setLeftPanelOpen(false)}
                    className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>

                <Tabs.Content
                  value="layers"
                  className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3"
                >
                  <section>
                    <div className="mb-1.5 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                      Data Layer
                    </div>
                    <div className="flex flex-col gap-1">
                      {DISPLAY_LAYERS.map((layer) => {
                        const disabled = layer.requiresSimulation && !meta?.has_simulation;
                        const active = activeLayer === layer.id;
                        return (
                          <button
                            key={layer.id}
                            type="button"
                            data-testid={`layer-btn-${layer.id}`}
                            disabled={disabled}
                            onClick={() => void handleSelectLayer(layer.id)}
                            className={`flex items-center justify-between rounded-md px-2.5 py-1.5 text-left text-xs font-medium transition ${
                              active
                                ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/50"
                                : "text-slate-300 hover:bg-slate-800/80"
                            } disabled:cursor-not-allowed disabled:opacity-40`}
                          >
                            <span>{layer.label}</span>
                            <span className="text-[10px] text-slate-400 uppercase">
                              {layer.grid}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </section>

                  <section>
                    <div className="mb-1.5 flex items-center gap-1 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                      <Eye className="h-3 w-3" />
                      <span>Overlays</span>
                    </div>
                    <div className="grid grid-cols-2 gap-1.5">
                      {OVERLAY_TOGGLES.map((item) => {
                        const disabled = item.requiresSimulation && !meta?.has_simulation;
                        const enabled = overlays[item.key] && !disabled;
                        return (
                          <button
                            key={item.key}
                            type="button"
                            data-testid={`overlay-btn-${item.key}`}
                            disabled={disabled}
                            onClick={() => toggleOverlay(item.key)}
                            className={`rounded-md px-2 py-1 text-left text-[11px] font-medium transition ${
                              enabled
                                ? "bg-emerald-500/20 text-emerald-300 ring-1 ring-emerald-500/40"
                                : "bg-slate-800/60 text-slate-400 hover:bg-slate-800 hover:text-slate-200"
                            } disabled:cursor-not-allowed disabled:opacity-40`}
                          >
                            {item.label}
                          </button>
                        );
                      })}
                    </div>
                  </section>
                </Tabs.Content>

                <Tabs.Content
                  value="planet"
                  className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3"
                >
                  <section className="flex flex-col gap-3.5">
                    <div className="text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                      Planetary Knobs
                    </div>
                    <ParamSlider
                      label="Temp Offset"
                      value={params.global_temp_offset_c}
                      min={-8}
                      max={8}
                      step={0.5}
                      unit="°C"
                      onChange={(v) => updateParam("global_temp_offset_c", v)}
                    />
                    <ParamSlider
                      label="Axial Tilt"
                      value={params.axial_tilt_deg}
                      min={10}
                      max={35}
                      step={0.5}
                      unit="°"
                      onChange={(v) => updateParam("axial_tilt_deg", v)}
                    />
                    <ParamSlider
                      label="Sea Level"
                      value={params.sea_level_offset_m}
                      min={-500}
                      max={500}
                      step={25}
                      unit="m"
                      onChange={(v) => updateParam("sea_level_offset_m", v)}
                    />
                    <ParamSlider
                      label="Moisture"
                      value={params.moisture_factor}
                      min={0.5}
                      max={1.5}
                      step={0.05}
                      unit="×"
                      onChange={(v) => updateParam("moisture_factor", v)}
                    />
                  </section>

                  {simSummary && (
                    <div
                      data-testid="sim-summary"
                      className="mt-auto rounded-lg border border-slate-800 bg-slate-950/70 p-2.5 text-xs"
                    >
                      <div className="mb-1.5 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                        Last Simulation
                      </div>
                      <div className="grid grid-cols-2 gap-y-1 text-[11px] text-slate-300">
                        <span className="text-slate-400">Runtime</span>
                        <span className="text-right font-mono">
                          {simSummary.elapsed_ms.toFixed(0)} ms
                        </span>
                        <span className="text-slate-400">Mean Temp</span>
                        <span className="text-right font-mono">
                          {simSummary.temp_mean_c.toFixed(1)} °C
                        </span>
                        <span className="text-slate-400">Mean Precip</span>
                        <span className="text-right font-mono">
                          {Math.round(simSummary.global_mean_precip_mm_yr)} mm/yr
                        </span>
                        <span className="text-slate-400">Lakes (F/E)</span>
                        <span className="text-right font-mono">
                          {simSummary.freshwater_lake_count} / {simSummary.endorheic_lake_count}
                        </span>
                        <span className="text-slate-400">Rivers</span>
                        <span className="text-right font-mono">
                          {rivers ? `${rivers.polylines.length} segs` : "—"}
                        </span>
                      </div>
                    </div>
                  )}
                </Tabs.Content>
              </Tabs.Root>

              {/* Inner-edge drag handle to resize Left Panel (double-click to reset) */}
              <div
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize left panel"
                title="Drag to resize · Double-click to reset"
                data-testid="resize-left-panel"
                onPointerDown={(e) => startPanelResize("left", e)}
                onPointerMove={movePanelResize}
                onPointerUp={endPanelResize}
                onPointerCancel={endPanelResize}
                onDoubleClick={() => resetPanelWidth("left")}
                className="group absolute top-0 right-0 bottom-0 z-10 w-2 cursor-col-resize touch-none"
              >
                <div
                  className={`ml-auto h-full w-0.5 transition-colors ${
                    resizingPanel === "left"
                      ? "bg-sky-400"
                      : "bg-transparent group-hover:bg-sky-400/60"
                  }`}
                />
              </div>
            </aside>
          )}

          {/* Floating Top-Center Contextual Brush Options Pill */}
          {showBrushBar && (
            <div
              style={{ left: `${hudInsetLeftPx}px`, right: `${hudInsetRightPx}px` }}
              className={`pointer-events-none absolute top-3 flex justify-center ${
                resizingPanel !== null ? "" : "transition-[left,right] duration-150"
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

          {/* Floating Collapsible & Resizable Right Cell Inspector + Interactive Climograph */}
          {rightPanelOpen && (
            <aside
              data-testid="right-panel"
              style={{ width: `${rightPanelWidth}px` }}
              className="pointer-events-auto absolute top-3 right-3 bottom-3 flex flex-col overflow-hidden rounded-xl border border-slate-700/70 bg-slate-950/82 shadow-2xl backdrop-blur-md"
            >
              {/* Inner-edge drag handle to resize Right Inspector (double-click to reset) */}
              <div
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize right inspector"
                title="Drag to resize · Double-click to reset"
                data-testid="resize-right-panel"
                onPointerDown={(e) => startPanelResize("right", e)}
                onPointerMove={movePanelResize}
                onPointerUp={endPanelResize}
                onPointerCancel={endPanelResize}
                onDoubleClick={() => resetPanelWidth("right")}
                className="group absolute top-0 bottom-0 left-0 z-10 w-2 cursor-col-resize touch-none"
              >
                <div
                  className={`mr-auto h-full w-0.5 transition-colors ${
                    resizingPanel === "right"
                      ? "bg-sky-400"
                      : "bg-transparent group-hover:bg-sky-400/60"
                  }`}
                />
              </div>
              <div className="flex items-center justify-between border-b border-slate-800/90 px-3 py-2.5">
                <div className="flex items-center gap-1.5 text-[11px] font-semibold tracking-wider text-slate-300 uppercase">
                  <MapPin className="h-3.5 w-3.5 text-amber-400" />
                  <span>Cell Inspector</span>
                </div>
                <button
                  type="button"
                  title="Collapse inspector (I)"
                  onClick={() => setRightPanelOpen(false)}
                  className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>

              <div
                style={{ scrollbarGutter: "stable" }}
                className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3"
              >
                {inspection ? (
                  <div data-testid="cell-inspector" className="flex flex-col gap-2.5 text-xs">
                    {/* Coordinates & Elevation */}
                    <div className="grid grid-cols-2 gap-2 rounded-lg border border-slate-800 bg-slate-950/70 p-2.5">
                      <div>
                        <div className="text-[10px] text-slate-400">Coordinates</div>
                        <div className="font-mono text-slate-200">
                          {inspection.lat_deg.toFixed(1)}°, {inspection.lon_deg.toFixed(1)}°
                        </div>
                      </div>
                      <div>
                        <div className="text-[10px] text-slate-400">
                          {inspection.is_land ? "Elevation" : "Bathymetry"}
                        </div>
                        <div className="font-mono text-slate-200">
                          {Math.round(inspection.elevation_m)} m
                        </div>
                      </div>
                    </div>

                    {inspection.has_simulation ? (
                      <>
                        {/* Classification & Water Badges */}
                        <div className="flex flex-wrap gap-1.5">
                          {inspection.koppen_code && (
                            <span className="rounded bg-sky-500/20 px-2 py-0.5 font-mono text-[11px] text-sky-300">
                              Köppen: {inspection.koppen_code}
                            </span>
                          )}
                          {inspection.biome_code && (
                            <span className="rounded bg-emerald-500/20 px-2 py-0.5 text-[11px] text-emerald-300">
                              {formatCodeLabel(inspection.biome_code)}
                            </span>
                          )}
                          {inspection.lake_kind && inspection.lake_kind !== "none" && (
                            <span className="rounded bg-cyan-500/20 px-2 py-0.5 text-[11px] text-cyan-300 capitalize">
                              {inspection.lake_kind} Lake
                            </span>
                          )}
                        </div>

                        {/* Persistent Annual / Month Period Switcher */}
                        <div
                          data-testid="inspector-period-bar"
                          className="flex items-center justify-between gap-2 rounded-lg border border-slate-800 bg-slate-950/75 px-2 py-1.5"
                        >
                          <div className="flex items-center rounded-md bg-slate-900 p-0.5 text-[10px]">
                            <button
                              type="button"
                              data-testid="inspector-period-annual"
                              onClick={() => {
                                setTimelinePlaying(false);
                                void handleSelectMonth(null);
                              }}
                              className={`rounded px-2 py-0.5 font-medium transition ${
                                selectedMonth === null
                                  ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                                  : "text-slate-400 hover:text-slate-200"
                              }`}
                            >
                              Annual
                            </button>
                            <button
                              type="button"
                              data-testid="inspector-period-month"
                              onClick={() => {
                                setTimelinePlaying(false);
                                void handleSelectMonth(selectedMonth ?? lastSelectedMonth);
                              }}
                              className={`rounded px-2 py-0.5 font-medium transition ${
                                selectedMonth !== null
                                  ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                                  : "text-slate-400 hover:text-slate-200"
                              }`}
                            >
                              Month
                            </button>
                          </div>

                          {selectedMonth !== null ? (
                            <div className="flex items-center gap-0.5">
                              <button
                                type="button"
                                title="Previous month (,)"
                                data-testid="inspector-month-prev"
                                onClick={() => {
                                  setTimelinePlaying(false);
                                  void handleSelectMonth((selectedMonth + 11) % 12);
                                }}
                                className="rounded p-0.5 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                              >
                                <ChevronLeft className="h-3.5 w-3.5" />
                              </button>
                              <span
                                data-testid="inspector-month-label"
                                className="w-7 text-center font-mono text-[11px] font-semibold text-sky-300"
                              >
                                {MONTH_LABELS[selectedMonth]}
                              </span>
                              <button
                                type="button"
                                title="Next month (.)"
                                data-testid="inspector-month-next"
                                onClick={() => {
                                  setTimelinePlaying(false);
                                  void handleSelectMonth((selectedMonth + 1) % 12);
                                }}
                                className="rounded p-0.5 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                              >
                                <ChevronRight className="h-3.5 w-3.5" />
                              </button>
                            </div>
                          ) : (
                            <span className="text-[10px] text-slate-500">12-month mean</span>
                          )}
                        </div>

                        {/* Selected Month Highlight Card (when a specific month is active) */}
                        {selectedMonth !== null &&
                          seasonalMetrics?.monthTemp !== null &&
                          seasonalMetrics?.monthPrecip !== null &&
                          seasonalMetrics && (
                            <div
                              data-testid="inspector-selected-month"
                              className="rounded-lg border border-sky-500/35 bg-sky-950/35 p-2.5"
                            >
                              <div className="mb-1.5 flex items-center gap-1 text-[10px] font-semibold tracking-wider text-sky-300 uppercase">
                                <Calendar className="h-3 w-3" />
                                <span>{MONTH_LABELS[selectedMonth]} Detail</span>
                              </div>
                              <div className="grid grid-cols-2 gap-2">
                                <div>
                                  <div className="text-[10px] text-slate-400">
                                    {inspection.is_land ? "Surface Temp" : "SST"}
                                  </div>
                                  <div className="font-mono text-slate-100">
                                    {seasonalMetrics.monthTemp.toFixed(1)} °C
                                    {seasonalMetrics.monthTempDelta !== null && (
                                      <span
                                        title={`Difference from annual mean (${(inspection.mean_temp_c ?? 0).toFixed(1)} °C)`}
                                        className="ml-1 cursor-help text-[10px] text-slate-400 underline decoration-slate-600 decoration-dotted underline-offset-2"
                                      >
                                        ({seasonalMetrics.monthTempDelta >= 0 ? "+" : ""}
                                        {seasonalMetrics.monthTempDelta.toFixed(1)}°)
                                      </span>
                                    )}
                                  </div>
                                </div>
                                <div>
                                  <div className="text-[10px] text-slate-400">Precipitation</div>
                                  <div className="font-mono text-slate-100">
                                    {Math.round(seasonalMetrics.monthPrecip)} mm
                                    {seasonalMetrics.monthPrecipSharePct !== null && (
                                      <span
                                        title={`Share of annual precipitation (${Math.round(inspection.annual_precip_mm ?? 0)} mm/yr)`}
                                        className="ml-1 cursor-help text-[10px] text-slate-400 underline decoration-slate-600 decoration-dotted underline-offset-2"
                                      >
                                        ({seasonalMetrics.monthPrecipSharePct}%)
                                      </span>
                                    )}
                                  </div>
                                </div>
                              </div>
                            </div>
                          )}

                        {/* Annual Climate & Hydrology Readout */}
                        <div className="grid grid-cols-2 gap-2 rounded-lg border border-slate-800 bg-slate-950/70 p-2.5">
                          <div>
                            <div className="text-[10px] text-slate-400">Mean Temp</div>
                            <div className="font-mono text-slate-200">
                              {inspection.mean_temp_c?.toFixed(1) ?? "—"} °C
                            </div>
                          </div>
                          <div>
                            <div className="text-[10px] text-slate-400">Seasonal Swing</div>
                            <div
                              title="Warmest month minus coldest month temperature"
                              className="cursor-help font-mono text-slate-200 underline decoration-slate-700 decoration-dotted underline-offset-2"
                            >
                              {seasonalMetrics ? `Δ${seasonalMetrics.rangeT.toFixed(1)} °C` : "—"}
                            </div>
                          </div>
                          <div>
                            <div className="text-[10px] text-slate-400">Annual Precip</div>
                            <div className="font-mono text-slate-200">
                              {Math.round(inspection.annual_precip_mm ?? 0)} mm/yr
                            </div>
                          </div>
                          <div>
                            <div className="text-[10px] text-slate-400">Annual Runoff</div>
                            <div className="font-mono text-slate-200">
                              {inspection.is_land
                                ? `${Math.round(inspection.annual_runoff_mm ?? 0)} mm/yr`
                                : "—"}
                            </div>
                          </div>
                          {inspection.is_land && (
                            <>
                              <div>
                                <div className="text-[10px] text-slate-400">River Discharge</div>
                                <div className="font-mono text-slate-200">
                                  {Math.round(inspection.discharge_m3ps ?? 0)} m³/s
                                </div>
                              </div>
                              <div>
                                <div className="text-[10px] text-slate-400">Soil Moisture</div>
                                <div className="font-mono text-slate-200">
                                  {((inspection.mean_soil_moisture ?? 0) * 100).toFixed(0)}%
                                </div>
                              </div>
                            </>
                          )}
                        </div>

                        {/* Interactive Annual Walter-Lieth Climograph */}
                        {inspection.monthly_temp_c && inspection.monthly_precip_mm && (
                          <Climograph
                            monthlyTempC={inspection.monthly_temp_c}
                            monthlyPrecipMm={inspection.monthly_precip_mm}
                            selectedMonth={selectedMonth}
                            isLand={inspection.is_land}
                            onSelectMonth={(m) => {
                              setTimelinePlaying(false);
                              void handleSelectMonth(m);
                            }}
                          />
                        )}
                      </>
                    ) : (
                      <p className="text-slate-400">
                        Press{" "}
                        <kbd className="rounded bg-slate-800 px-1 py-0.5 font-mono text-[10px]">
                          ⌘↵
                        </kbd>{" "}
                        or click <span className="text-slate-200">Simulate</span> to compute biomes,
                        rivers, lakes, and the 12-month climograph.
                      </p>
                    )}
                  </div>
                ) : (
                  <p className="text-xs text-slate-400">
                    Click anywhere on the map with the Inspect tool (
                    <kbd className="rounded bg-slate-800 px-1 font-mono text-[10px]">V</kbd>) to pin
                    cell climate, hydrology, and the annual climograph.
                  </p>
                )}

                {simSummary && (
                  <div
                    data-testid="sim-summary-inspector"
                    className="mt-auto rounded-lg border border-slate-800 bg-slate-950/70 p-2.5 text-[11px]"
                  >
                    <div className="mb-1 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                      World Summary
                    </div>
                    <div className="grid grid-cols-2 gap-y-0.5 text-slate-300">
                      <span className="text-slate-400">Runtime</span>
                      <span className="text-right font-mono">
                        {simSummary.elapsed_ms.toFixed(0)} ms
                      </span>
                      <span className="text-slate-400">Mean Temp</span>
                      <span className="text-right font-mono">
                        {simSummary.temp_mean_c.toFixed(1)} °C
                      </span>
                      <span className="text-slate-400">Mean Precip</span>
                      <span className="text-right font-mono">
                        {Math.round(simSummary.global_mean_precip_mm_yr)} mm/yr
                      </span>
                      <span className="text-slate-400">Lakes / Rivers</span>
                      <span className="text-right font-mono">
                        {simSummary.freshwater_lake_count + simSummary.endorheic_lake_count} /{" "}
                        {rivers?.polylines.length ?? 0}
                      </span>
                    </div>
                  </div>
                )}
              </div>
            </aside>
          )}
        </div>
      </div>

      {/* Subtle Toast Banner */}
      {toastMessage && (
        <div className="pointer-events-none fixed bottom-10 left-1/2 z-40 -translate-x-1/2 rounded-lg border border-slate-700 bg-slate-900/95 px-3 py-1.5 text-xs text-slate-200 shadow-xl backdrop-blur-md">
          {toastMessage}
        </div>
      )}

      {/* Slim Bottom Telemetry & Hotkey Hint Strip */}
      <footer className="flex h-7 shrink-0 items-center justify-between border-t border-slate-800 bg-slate-900/95 px-3.5 text-[11px] text-slate-400">
        <div className="flex items-center gap-2.5 font-mono">
          <Compass className="h-3.5 w-3.5 text-slate-500" />
          {hoverSample ? (
            <span>
              {hoverSample.lat.toFixed(1)}°, {hoverSample.lon.toFixed(1)}°
              {hoverSample.elevationM !== null && ` · elev ${Math.round(hoverSample.elevationM)} m`}
              {` · ${renderedSpec.label.toLowerCase()} ${formatSampleValue(renderedLayer, hoverSample.value)}`}
            </span>
          ) : (
            <span>Hover map to inspect coordinates</span>
          )}
        </div>
        <div className="hidden items-center gap-3 text-[11px] text-slate-500 md:flex">
          {showBrushBar ? (
            <span>Space+drag pan · [ ] radius · V inspect · Tab zen</span>
          ) : (
            <span>Drag pan/orbit · Click inspect · 1–6 brushes · Tab zen · ? hotkeys</span>
          )}
          {meta && (
            <span className="border-l border-slate-800 pl-3 font-mono">
              {meta.engine_id} v{meta.engine_version}
            </span>
          )}
        </div>
      </footer>

      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
      <NewWorldModal
        open={newWorldOpen}
        busy={creatingWorld}
        onClose={() => setNewWorldOpen(false)}
        onCreateWorld={handleCreateWorld}
        onImportHeightmap={handleImportHeightmap}
      />
    </div>
  );
}

interface ParamSliderProps {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  unit: string;
  onChange: (value: number) => void;
}

function ParamSlider({ label, value, min, max, step, unit, onChange }: ParamSliderProps) {
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between text-xs">
        <span className="text-slate-300">{label}</span>
        <span className="font-mono text-[11px] text-sky-300">
          {value.toFixed(step < 0.1 ? 2 : step < 1 ? 1 : 0)}
          {unit}
        </span>
      </div>
      <Slider.Root
        className="relative flex h-4 w-full touch-none items-center select-none"
        value={[value]}
        min={min}
        max={max}
        step={step}
        onValueChange={(vals) => {
          const next = vals[0];
          if (next !== undefined) {
            onChange(next);
          }
        }}
      >
        <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
          <Slider.Range className="absolute h-full rounded-full bg-sky-500" />
        </Slider.Track>
        <Slider.Thumb
          aria-label={label}
          className="block h-3.5 w-3.5 rounded-full border border-sky-300 bg-slate-950 shadow focus:ring-2 focus:ring-sky-400 focus:outline-none"
        />
      </Slider.Root>
    </div>
  );
}

function formatCodeLabel(code: string): string {
  return code
    .toLowerCase()
    .split("_")
    .map((part) => (part.length > 0 ? part.charAt(0).toUpperCase() + part.slice(1) : part))
    .join(" ");
}

function formatSampleValue(layer: LayerId, value: number): string {
  const spec = LAYER_SPECS[layer];
  if (spec.dtype === "u8") {
    return `#${value}`;
  }
  return `${value.toFixed(1)} ${spec.unit}`;
}

export default App;
