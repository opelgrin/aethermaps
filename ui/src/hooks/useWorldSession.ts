import { useCallback, useEffect, useRef, useState } from "react";

import { DEFAULT_PLANET_PARAMS, ERROR_CODES, errorText, hasErrorCode, LAYER_SPECS } from "../bridge";
import type {
  BrushStroke,
  CellClimateReport,
  DirtyPatch,
  EngineBridge,
  ErosionProgress,
  ExportOutcome,
  ExportRequest,
  GlobalErosionConfig,
  GlobalErosionSummary,
  HeightmapImportConfig,
  LayerId,
  LayerRaster,
  NewWorldSpec,
  PlanetParams,
  PlateEditRequest,
  RealmEdit,
  RealmSettings,
  RealmsProgressCb,
  RegionProgressCb,
  RegionSpec,
  RiverNetwork,
  RuntimeMode,
  SimProgress,
  SimSummary,
  ViewportBookmark,
  WorldBuildProgress,
  WorldMeta,
} from "../bridge";
import type { ImportProjectOptions, NewProjectOptions } from "../components/NewWorldModal";
import type { BrushStampEvent, WebGLMapCanvasHandle } from "../components/WebGLMapCanvas";
import type { RecentProjectEntry } from "../components/WelcomeModal";
import type { ActiveTool, BrushSettings } from "../lib/hotkeys";
import { usePoliticalMap } from "./usePoliticalMap";
import { queueStamp } from "../lib/stampQueue";
import { DEFAULT_OVERLAY_OPTIONS } from "../webgl/types";
import type { OverlayOptions, VectorFieldData } from "../webgl/types";

/** Raster bytes bundled with the exact dimensions the engine encoded (from the wire header). */
export type RasterBufferState = LayerRaster;

export interface LoadedLayerState extends RasterBufferState {
  layer: LayerId;
  month: number | null;
}

export interface SimulateOverrides {
  params?: PlanetParams;
  simGrid?: { width: number; height: number };
  freshMeta?: WorldMeta;
  activeLayer?: LayerId;
  selectedMonth?: number | null;
  pinnedPoint?: { lat: number; lon: number } | null;
}

const RECENT_PROJECTS_STORAGE_KEY = "aethermaps.recentProjects";
const MAX_RECENT_PROJECTS = 5;

function readRecentProjects(): RecentProjectEntry[] {
  try {
    const raw = window.localStorage.getItem(RECENT_PROJECTS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item): item is RecentProjectEntry =>
          typeof item === "object" &&
          item !== null &&
          typeof (item as RecentProjectEntry).name === "string" &&
          typeof (item as RecentProjectEntry).editWidth === "number" &&
          typeof (item as RecentProjectEntry).editHeight === "number" &&
          typeof (item as RecentProjectEntry).updatedAt === "string",
      )
      .slice(0, MAX_RECENT_PROJECTS);
  } catch {
    return [];
  }
}

function writeRecentProjects(entries: readonly RecentProjectEntry[]): void {
  try {
    window.localStorage.setItem(
      RECENT_PROJECTS_STORAGE_KEY,
      JSON.stringify(entries.slice(0, MAX_RECENT_PROJECTS)),
    );
  } catch {
    // Ignore restricted storage environments.
  }
}

/** A superseded simulation: expected whenever a terrain edit lands mid-run, never user-facing. */
function isCancelledError(err: unknown): boolean {
  return hasErrorCode(err, ERROR_CODES.cancelled);
}

/** A message of the engine as a sentence of its own. */
function sentence(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Time each month stays on show while the year plays (`ms`). */
export const MONTH_ON_SHOW_MS = 650;

/** Stamps that one pass through the brush queue sends to the engine, in order. */
interface StampBatch {
  waiting: BrushStroke[];
}

/** How the user stops a build that is under way. */
interface BuildSwitch {
  /** Whether the user did. */
  cancelled: React.RefObject<boolean>;
  stop: () => Promise<void>;
}

interface UseWorldSessionArgs {
  bridge: EngineBridge;
  runtimeMode: RuntimeMode;
  canvasHandleRef: React.RefObject<WebGLMapCanvasHandle | null>;
  activeTool: ActiveTool;
  brushSettings: BrushSettings;
  onOpenInspector: () => void;
  onCloseInspector: () => void;
  onShowToast: (msg: string) => void;
}

export function useWorldSession({
  bridge,
  runtimeMode,
  canvasHandleRef,
  activeTool,
  brushSettings,
  onOpenInspector,
  onCloseInspector,
  onShowToast,
}: UseWorldSessionArgs) {
  const [meta, setMeta] = useState<WorldMeta | null>(null);
  const [params, setParams] = useState<PlanetParams>(DEFAULT_PLANET_PARAMS);
  const [simGrid, setSimGrid] = useState<{ width: number; height: number }>({
    width: 180,
    height: 90,
  });
  const [paramsDirty, setParamsDirty] = useState(false);
  const [terrainDirty, setTerrainDirty] = useState(false);
  const [projectDirty, setProjectDirty] = useState(false);
  const [projectPath, setProjectPath] = useState<string | null>(null);
  const [recentProjects, setRecentProjects] = useState<RecentProjectEntry[]>(() =>
    readRecentProjects(),
  );
  const [creatingWorld, setCreatingWorld] = useState(false);
  const [rebuildingPlates, setRebuildingPlates] = useState(false);
  /** Counts the worlds opened so far, so that work on one can end when another replaces it. */
  const [worldCount, setWorldCount] = useState(0);
  const [canUndo, setCanUndo] = useState(false);
  const [canRedo, setCanRedo] = useState(false);

  const [activeLayer, setActiveLayer] = useState<LayerId>("elevation");
  const [selectedMonth, setSelectedMonth] = useState<number | null>(null);
  const [lastSelectedMonth, setLastSelectedMonth] = useState<number>(0);
  const [timelinePlaying, setTimelinePlaying] = useState(false);
  const [overlays, setOverlays] = useState<OverlayOptions>(DEFAULT_OVERLAY_OPTIONS);

  // Atomic raster buffers bundled with their exact dimensions (zero GL_INVALID_OPERATION)
  const [elevation, setElevation] = useState<RasterBufferState | null>(null);
  const [loadedRaster, setLoadedRaster] = useState<LoadedLayerState | null>(null);
  const [lakeMask, setLakeMask] = useState<RasterBufferState | null>(null);
  const [rivers, setRivers] = useState<RiverNetwork | null>(null);
  const [windField, setWindField] = useState<VectorFieldData | null>(null);
  const [oceanCurrentField, setOceanCurrentField] = useState<VectorFieldData | null>(null);

  const [simRunning, setSimRunning] = useState(false);
  const [simProgress, setSimProgress] = useState<SimProgress | null>(null);
  const [simSummary, setSimSummary] = useState<SimSummary | null>(null);
  const [eroding, setEroding] = useState(false);
  const [worldBuildProgress, setWorldBuildProgress] = useState<WorldBuildProgress | null>(null);
  const [erosionProgress, setErosionProgress] = useState<ErosionProgress | null>(null);
  const [lastErosionSummary, setLastErosionSummary] = useState<GlobalErosionSummary | null>(null);
  const [pinnedPoint, setPinnedPoint] = useState<{ lat: number; lon: number } | null>(null);
  const [inspection, setInspection] = useState<CellClimateReport | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  // Session, request-ordering, queue, and parameter-sync refs
  const worldSessionRef = useRef(0);
  const layerReqIdRef = useRef(0);
  const monthReqIdRef = useRef(0);
  const inspectReqIdRef = useRef(0);
  const simRunningRef = useRef(false);
  /** Settles when the latest simulation run has finished or was cancelled. */
  const simRunRef = useRef<Promise<void>>(Promise.resolve());
  const erodingRef = useRef(false);
  const brushQueueRef = useRef<Promise<void>>(Promise.resolve());
  /** Batch that new stamps join; `null` once it is drained or something else was queued behind it. */
  const openBatchRef = useRef<StampBatch | null>(null);
  // Period whose wind field was last requested: a month, null for the annual mean, or undefined for
  // none (set before awaiting, so concurrent callers dedupe)
  const windRequestedMonthRef = useRef<number | null | undefined>(undefined);
  const oceanLoadedSessionRef = useRef<number>(-1);

  const metaRef = useRef(meta);
  const projectDirtyRef = useRef(projectDirty);
  const paramsRef = useRef(params);
  const simGridRef = useRef(simGrid);
  const activeLayerRef = useRef(activeLayer);
  const selectedMonthRef = useRef(selectedMonth);
  const overlaysRef = useRef(overlays);
  const pinnedPointRef = useRef(pinnedPoint);

  useEffect(() => {
    metaRef.current = meta;
    projectDirtyRef.current = projectDirty;
    paramsRef.current = params;
    simGridRef.current = simGrid;
    activeLayerRef.current = activeLayer;
    selectedMonthRef.current = selectedMonth;
    overlaysRef.current = overlays;
    pinnedPointRef.current = pinnedPoint;
  }, [meta, projectDirty, params, simGrid, activeLayer, selectedMonth, overlays, pinnedPoint]);

  const pendingParamsRef = useRef<{
    params: PlanetParams;
    simGrid: { width: number; height: number };
    seaChanged: boolean;
  } | null>(null);
  const paramsSyncTimerRef = useRef<number | null>(null);

  const reportError = useCallback((err: unknown) => setErrorMessage(errorText(err)), []);
  const politicalMap = usePoliticalMap({
    bridge,
    realms: meta?.realms ?? null,
    worldCount,
    onError: reportError,
  });

  /** Applies authoritative engine metadata (excluding params, which may hold unsynced edits). */
  const applyMeta = useCallback((worldMeta: WorldMeta) => {
    setMeta(worldMeta);
    setSimGrid({ width: worldMeta.sim_width, height: worldMeta.sim_height });
    setCanUndo(worldMeta.undo_depth > 0);
    setCanRedo(worldMeta.redo_depth > 0);
  }, []);

  /** Refetches effective elevation (e.g. after a sea-level change) for the current world session. */
  const reloadElevation = useCallback(
    async (session: number, showAsLayer: boolean) => {
      const elevState = await bridge.fetchLayerBinary("elevation");
      if (session !== worldSessionRef.current) return;
      setElevation(elevState);
      if (showAsLayer) {
        setLoadedRaster({ layer: "elevation", month: null, ...elevState });
      }
    },
    [bridge],
  );

  const recordRecentProject = useCallback((entry: Omit<RecentProjectEntry, "updatedAt">) => {
    const nextEntry: RecentProjectEntry = {
      ...entry,
      updatedAt: new Date().toISOString(),
    };
    setRecentProjects((prev) => {
      const filtered = prev.filter((item) =>
        entry.path ? item.path !== entry.path : item.name !== entry.name,
      );
      const updated = [nextEntry, ...filtered].slice(0, MAX_RECENT_PROJECTS);
      writeRecentProjects(updated);
      return updated;
    });
  }, []);

  const loadLayer = useCallback(
    async (layer: LayerId, month: number | null, metaOverride?: WorldMeta) => {
      const worldMeta = metaOverride ?? metaRef.current;
      if (!worldMeta) return;
      const spec = LAYER_SPECS[layer];
      const effectiveMonth = spec.supportsMonth ? month : null;
      const reqId = ++layerReqIdRef.current;
      const session = worldSessionRef.current;

      const raster = await bridge.fetchLayerBinary(layer, effectiveMonth ?? undefined);
      if (reqId !== layerReqIdRef.current || session !== worldSessionRef.current) {
        return;
      }

      setLoadedRaster({ layer, month: effectiveMonth, ...raster });
      if (layer === "elevation") {
        setElevation(raster);
      }
    },
    [bridge],
  );

  const fetchVectorField = useCallback(
    async (u: LayerId, v: LayerId, month?: number): Promise<VectorFieldData> => {
      const [ur, vr] = await Promise.all([
        bridge.fetchLayerBinary(u, month),
        bridge.fetchLayerBinary(v, month),
      ]);
      return { u: ur.bytes, v: vr.bytes, width: ur.width, height: ur.height };
    },
    [bridge],
  );

  const fetchWindField = useCallback(
    async (month: number | null, session: number) => {
      windRequestedMonthRef.current = month;
      try {
        const field = await fetchVectorField("wind_u", "wind_v", month ?? undefined);
        if (session === worldSessionRef.current && windRequestedMonthRef.current === month) {
          setWindField(field);
        }
      } catch (err) {
        if (windRequestedMonthRef.current === month) {
          windRequestedMonthRef.current = undefined;
        }
        throw err;
      }
    },
    [fetchVectorField],
  );

  const fetchOceanField = useCallback(
    async (session: number) => {
      oceanLoadedSessionRef.current = session;
      try {
        const field = await fetchVectorField("ocean_current_u", "ocean_current_v");
        if (session === worldSessionRef.current) {
          setOceanCurrentField(field);
        }
      } catch (err) {
        oceanLoadedSessionRef.current = -1;
        throw err;
      }
    },
    [fetchVectorField],
  );

  const loadSimOverlays = useCallback(
    async (month: number | null) => {
      const session = worldSessionRef.current;
      const tasks: Promise<void>[] = [
        bridge.fetchLayerBinary("lake_mask").then((lakeRaster) => {
          if (session === worldSessionRef.current) {
            setLakeMask(lakeRaster);
          }
        }),
        bridge.fetchRiverNetwork().then((riverNet) => {
          if (session === worldSessionRef.current) {
            setRivers(riverNet);
          }
        }),
      ];

      // Lazy-load heavy vector streamline fields only when their overlay toggle is enabled
      windRequestedMonthRef.current = undefined;
      oceanLoadedSessionRef.current = -1;
      if (overlaysRef.current.winds) {
        tasks.push(fetchWindField(month, session));
      } else {
        setWindField(null);
      }
      if (overlaysRef.current.oceanCurrents) {
        tasks.push(fetchOceanField(session));
      } else {
        setOceanCurrentField(null);
      }

      await Promise.all(tasks);
    },
    [bridge, fetchOceanField, fetchWindField],
  );

  // Lazy-fetch wind / ocean streamline fields on demand when user toggles those overlays ON
  useEffect(() => {
    if (!meta?.has_simulation) return;
    const session = worldSessionRef.current;

    if (overlays.winds && windRequestedMonthRef.current !== selectedMonth) {
      void fetchWindField(selectedMonth, session).catch(reportError);
    }
    if (overlays.oceanCurrents && oceanLoadedSessionRef.current !== session) {
      void fetchOceanField(session).catch(reportError);
    }
  }, [
    fetchOceanField,
    fetchWindField,
    meta,
    overlays.oceanCurrents,
    overlays.winds,
    reportError,
    selectedMonth,
  ]);

  // Flush any debounced planetary parameter or sim-grid edits to authoritative Rust WorldState
  const flushPendingParams = useCallback(async () => {
    if (paramsSyncTimerRef.current !== null) {
      window.clearTimeout(paramsSyncTimerRef.current);
      paramsSyncTimerRef.current = null;
    }
    const pending = pendingParamsRef.current;
    if (!pending) return;
    pendingParamsRef.current = null;

    const session = worldSessionRef.current;
    const updatedMeta = await bridge.setPlanetParams(pending.params, pending.simGrid);
    if (session !== worldSessionRef.current) return;
    setMeta(updatedMeta);

    if (pending.seaChanged) {
      await reloadElevation(session, activeLayerRef.current === "elevation");
    }
  }, [bridge, reloadElevation]);

  const scheduleParamsSync = useCallback(
    (nextParams: PlanetParams, nextGrid: { width: number; height: number }, seaChanged: boolean) => {
      const prevSea = pendingParamsRef.current?.seaChanged ?? false;
      pendingParamsRef.current = {
        params: nextParams,
        simGrid: nextGrid,
        seaChanged: prevSea || seaChanged,
      };
      if (paramsSyncTimerRef.current !== null) {
        window.clearTimeout(paramsSyncTimerRef.current);
      }
      paramsSyncTimerRef.current = window.setTimeout(() => {
        paramsSyncTimerRef.current = null;
        void flushPendingParams().catch(reportError);
      }, 250);
    },
    [flushPendingParams, reportError],
  );

  // Clean up any pending param sync timer on unmount
  useEffect(() => {
    return () => {
      if (paramsSyncTimerRef.current !== null) {
        window.clearTimeout(paramsSyncTimerRef.current);
      }
    };
  }, []);

  // Bootstrap initial world on mount (metadata and elevation fetched in parallel)
  useEffect(() => {
    let cancelled = false;
    async function bootstrap() {
      try {
        setErrorMessage(null);
        const [worldMeta, elevState] = await Promise.all([
          bridge.getWorldMeta(),
          bridge.fetchLayerBinary("elevation"),
        ]);
        if (cancelled) return;
        ++worldSessionRef.current;
        applyMeta(worldMeta);
        setParams(worldMeta.params);
        setElevation(elevState);
        setLoadedRaster({ layer: "elevation", month: null, ...elevState });

        if (worldMeta.has_simulation) {
          await loadSimOverlays(null);
        }
      } catch (err) {
        if (!cancelled) {
          reportError(err);
        }
      }
    }
    void bootstrap();
    return () => {
      cancelled = true;
    };
  }, [applyMeta, bridge, loadSimOverlays, reportError]);

  const handleSelectLayer = useCallback(
    async (layer: LayerId) => {
      const worldMeta = metaRef.current;
      const spec = LAYER_SPECS[layer];
      if (spec.requiresSimulation && !worldMeta?.has_simulation) {
        return;
      }
      if (spec.requiresRealms && !worldMeta?.realms) return;
      setActiveLayer(layer);
      const monthForLayer = spec.supportsMonth ? selectedMonthRef.current : null;
      try {
        setErrorMessage(null);
        await loadLayer(layer, monthForLayer, worldMeta ?? undefined);
      } catch (err) {
        reportError(err);
      }
    },
    [loadLayer, reportError],
  );

  const handleSelectMonth = useCallback(
    async (month: number | null) => {
      setSelectedMonth(month);
      if (month !== null) {
        setLastSelectedMonth(month);
      }
      const worldMeta = metaRef.current;
      if (!worldMeta?.has_simulation) {
        return;
      }
      const reqId = ++monthReqIdRef.current;
      const session = worldSessionRef.current;
      try {
        setErrorMessage(null);
        const tasks: Promise<void>[] = [];
        const layer = activeLayerRef.current;
        if (LAYER_SPECS[layer].supportsMonth) {
          tasks.push(loadLayer(layer, month, worldMeta));
        }
        if (overlaysRef.current.winds) {
          tasks.push(fetchWindField(month, session));
        }
        await Promise.all(tasks);
      } catch (err) {
        if (reqId === monthReqIdRef.current) {
          reportError(err);
        }
      }
    },
    [fetchWindField, loadLayer, reportError],
  );

  // Recursive setTimeout seasonal playback — waits for previous month fetch to complete
  useEffect(() => {
    if (!timelinePlaying || !meta?.has_simulation) {
      return;
    }
    let cancelled = false;
    let timerId: number | null = null;

    const tick = () => {
      timerId = window.setTimeout(() => {
        if (cancelled) return;
        const cur = selectedMonthRef.current;
        const next = cur === null ? 0 : (cur + 1) % 12;
        void handleSelectMonth(next).finally(() => {
          if (!cancelled) {
            tick();
          }
        });
      }, MONTH_ON_SHOW_MS);
    };
    tick();

    return () => {
      cancelled = true;
      if (timerId !== null) {
        window.clearTimeout(timerId);
      }
    };
  }, [handleSelectMonth, meta?.has_simulation, timelinePlaying]);

  const handleSimulate = useCallback(
    async (overrides?: SimulateOverrides) => {
      const baseMeta = overrides?.freshMeta ?? metaRef.current;
      if (simRunningRef.current || !baseMeta) return;
      // The engine cancels an in-flight erosion pass when a simulation starts. Only a freshly
      // replaced world may do that: its erosion pass belongs to the discarded world.
      if (erodingRef.current && !overrides?.freshMeta) return;

      // Claim the run before the first await, so a second trigger cannot pass the guards.
      const session = worldSessionRef.current;
      simRunningRef.current = true;
      let settle = () => {};
      simRunRef.current = new Promise((resolve) => {
        settle = resolve;
      });
      setSimRunning(true);
      setSimProgress(null);
      setErrorMessage(null);
      try {
        await flushPendingParams();
        if (session !== worldSessionRef.current) return;

        const runParams = overrides?.params ?? paramsRef.current;
        const runGrid = overrides?.simGrid ?? simGridRef.current;
        const targetLayer = overrides?.activeLayer ?? activeLayerRef.current;
        const targetMonth =
          overrides?.selectedMonth !== undefined
            ? overrides.selectedMonth
            : selectedMonthRef.current;
        const targetPin =
          overrides?.pinnedPoint !== undefined ? overrides.pinnedPoint : pinnedPointRef.current;

        const summary = await bridge.runSimulation(
          runParams,
          (progress) => {
            if (session === worldSessionRef.current) {
              setSimProgress(progress);
            }
          },
          runGrid,
        );
        if (session !== worldSessionRef.current) return;

        setSimSummary(summary);
        setParamsDirty(false);
        setTerrainDirty(false);

        const updatedMeta = await bridge.getWorldMeta();
        if (session !== worldSessionRef.current) return;
        applyMeta(updatedMeta);
        // No elevation refetch: simulation never edits terrain, and sea-level changes were already
        // flushed (and the elevation raster reloaded) by flushPendingParams before the run.

        const nextLayer: LayerId = targetLayer === "elevation" ? "biome" : targetLayer;
        setActiveLayer(nextLayer);
        const inspectPinned = async () => {
          if (!targetPin) return;
          const updatedInspect = await bridge.inspectPoint(targetPin.lat, targetPin.lon);
          if (session === worldSessionRef.current) {
            setInspection(updatedInspect);
          }
        };
        await Promise.all([
          loadLayer(
            nextLayer,
            LAYER_SPECS[nextLayer].supportsMonth ? targetMonth : null,
            updatedMeta,
          ),
          loadSimOverlays(targetMonth),
          inspectPinned(),
        ]);
      } catch (err) {
        if (!isCancelledError(err) && session === worldSessionRef.current) {
          reportError(err);
        }
      } finally {
        simRunningRef.current = false;
        settle();
        setSimRunning(false);
      }
    },
    [applyMeta, bridge, flushPendingParams, loadLayer, loadSimOverlays, reportError],
  );

  const handleInspectPoint = useCallback(
    async (lat: number, lon: number) => {
      setPinnedPoint({ lat, lon });
      onOpenInspector();
      const reqId = ++inspectReqIdRef.current;
      const session = worldSessionRef.current;
      try {
        setErrorMessage(null);
        const report = await bridge.inspectPoint(lat, lon);
        if (reqId === inspectReqIdRef.current && session === worldSessionRef.current) {
          setInspection(report);
        }
      } catch (err) {
        if (reqId === inspectReqIdRef.current && session === worldSessionRef.current) {
          reportError(err);
        }
      }
    },
    [bridge, onOpenInspector, reportError],
  );

  const applyPatchResult = useCallback(
    (patch: DirtyPatch) => {
      canvasHandleRef.current?.applyElevationPatch(patch);
      setCanUndo(patch.canUndo);
      setCanRedo(patch.canRedo);
      setTerrainDirty(true);
      setProjectDirty(true);
    },
    [canvasHandleRef],
  );

  const handleBrushStamp = useCallback(
    (stamp: BrushStampEvent) => {
      if (activeTool === "inspect") return;
      const stroke: BrushStroke = {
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
        erosion_mode: activeTool === "erode" ? brushSettings.erosionMode : undefined,
      };

      if (openBatchRef.current) {
        openBatchRef.current.waiting = queueStamp(openBatchRef.current.waiting, stroke);
        return;
      }
      const session = worldSessionRef.current;
      const batch: StampBatch = { waiting: [stroke] };
      openBatchRef.current = batch;
      brushQueueRef.current = brushQueueRef.current
        .then(async () => {
          try {
            while (session === worldSessionRef.current) {
              const next = batch.waiting.shift();
              if (!next) break;
              const patch = await bridge.applyBrush(next);
              if (session === worldSessionRef.current) applyPatchResult(patch);
            }
          } finally {
            // Also after an error, so that the next stamp starts a batch of its own.
            if (openBatchRef.current === batch) openBatchRef.current = null;
          }
        })
        .catch(reportError);
    },
    [activeTool, applyPatchResult, bridge, brushSettings, reportError],
  );

  const enqueueHistoryOp = useCallback(
    (op: "undo" | "redo") => {
      const session = worldSessionRef.current;
      // Stamps from now on belong after this step.
      openBatchRef.current = null;
      brushQueueRef.current = brushQueueRef.current
        .then(async () => {
          if (session !== worldSessionRef.current) return;
          const patch = op === "undo" ? await bridge.undoTerrain() : await bridge.redoTerrain();
          if (session !== worldSessionRef.current) return;
          if (patch) {
            applyPatchResult(patch);
          } else if (op === "undo") {
            setCanUndo(false);
          } else {
            setCanRedo(false);
          }
        })
        .catch(reportError);
    },
    [applyPatchResult, bridge, reportError],
  );

  /**
   * Waits until every stamp and history step has reached the map. Resolves with whether the same
   * world is still open and no engine run has started meanwhile.
   */
  const settleTerrain = useCallback(async (): Promise<boolean> => {
    const session = worldSessionRef.current;
    let queue: Promise<void>;
    do {
      queue = brushQueueRef.current;
      await queue;
    } while (queue !== brushQueueRef.current);
    return session === worldSessionRef.current && !simRunningRef.current && !erodingRef.current;
  }, []);

  const handleUndo = useCallback(() => enqueueHistoryOp("undo"), [enqueueHistoryOp]);
  const handleRedo = useCallback(() => enqueueHistoryOp("redo"), [enqueueHistoryOp]);

  /** Drops everything on show that a simulation of earlier terrain left behind. */
  const clearSimulatedViews = useCallback(() => {
    setActiveLayer("elevation");
    setSelectedMonth(null);
    setSimSummary(null);
    setLakeMask(null);
    setRivers(null);
    setWindField(null);
    setOceanCurrentField(null);
    setPinnedPoint(null);
    setInspection(null);
  }, []);

  const resetWorldSession = useCallback(
    async (newMeta: WorldMeta) => {
      const session = ++worldSessionRef.current;
      openBatchRef.current = null;
      pendingParamsRef.current = null;
      if (paramsSyncTimerRef.current !== null) {
        window.clearTimeout(paramsSyncTimerRef.current);
        paramsSyncTimerRef.current = null;
      }
      windRequestedMonthRef.current = undefined;
      oceanLoadedSessionRef.current = -1;

      setWorldCount((count) => count + 1);
      applyMeta(newMeta);
      setParams(newMeta.params);
      setParamsDirty(false);
      setTerrainDirty(false);
      setProjectDirty(false);
      clearSimulatedViews();
      setTimelinePlaying(false);
      setLastErosionSummary(null);
      setErosionProgress(null);
      onCloseInspector();

      await reloadElevation(session, true);
      if (session === worldSessionRef.current) {
        canvasHandleRef.current?.resetCamera();
      }
    },
    [applyMeta, canvasHandleRef, clearSimulatedViews, onCloseInspector, reloadElevation],
  );

  const confirmDiscardIfDirty = useCallback(
    async (actionDescription: string, hasOtherChanges = false): Promise<boolean> => {
      if (!projectDirtyRef.current && !hasOtherChanges) return true;
      const worldName = metaRef.current?.name ?? "the current world";
      const message = `You have unsaved changes to "${worldName}". Discard them and ${actionDescription}?`;
      if (bridge.confirmDiscardChanges) {
        return bridge.confirmDiscardChanges(message);
      }
      return window.confirm(message);
    },
    [bridge],
  );

  /** Shared create/import flow: guard dirty state, replace the world, reset the session. */
  const replaceWorld = useCallback(
    async (
      create: () => Promise<WorldMeta>,
      verb: string,
      autoSimulate: boolean,
    ): Promise<boolean> => {
      if (!(await confirmDiscardIfDirty("replace the current world"))) {
        return false;
      }
      setCreatingWorld(true);
      setWorldBuildProgress(null);
      try {
        setErrorMessage(null);
        const newMeta = await create();
        setProjectPath(null);
        await resetWorldSession(newMeta);
        onShowToast(`${verb} ${newMeta.name} (${newMeta.edit_width}×${newMeta.edit_height})`);
        if (autoSimulate) {
          // The engine stops the old world's simulation only once the new world is in place.
          await simRunRef.current;
          void handleSimulate({
            params: newMeta.params,
            simGrid: { width: newMeta.sim_width, height: newMeta.sim_height },
            freshMeta: newMeta,
            activeLayer: "elevation",
            selectedMonth: null,
            pinnedPoint: null,
          });
        }
        return true;
      } finally {
        setCreatingWorld(false);
      }
    },
    [confirmDiscardIfDirty, handleSimulate, onShowToast, resetWorldSession],
  );

  const handleCreateWorld = useCallback(
    (spec: NewWorldSpec, options: NewProjectOptions): Promise<boolean> =>
      replaceWorld(
        () => bridge.createWorld(spec, setWorldBuildProgress),
        "Created",
        options.autoSimulate,
      ),
    [bridge, replaceWorld],
  );
  const handleCancelCreateWorld = useCallback(async (): Promise<boolean> => {
    try {
      await bridge.cancelCreateWorld();
      return true;
    } catch (err) {
      reportError(err);
      return false;
    }
  }, [bridge, reportError]);

  const handleImportHeightmap = useCallback(
    (
      pngBytes: ArrayBuffer,
      cfg: HeightmapImportConfig,
      options: ImportProjectOptions,
    ): Promise<boolean> =>
      replaceWorld(
        async () => {
          await bridge.importHeightmap(pngBytes, cfg);
          // Sync chosen climate preset & sim grid immediately so Save persists them even without sim
          return bridge.setPlanetParams(options.params, options.simGrid);
        },
        "Imported",
        options.autoSimulate,
      ),
    [bridge, replaceWorld],
  );

  const handleSaveProject = useCallback(
    async (forceSaveAs = false) => {
      try {
        setErrorMessage(null);
        await flushPendingParams();
        const res = await bridge.saveProject(forceSaveAs ? null : projectPath);
        if (!res) return;
        if (res.path) {
          setProjectPath(res.path);
        }
        setProjectDirty(false);
        const curMeta = metaRef.current;
        if (curMeta) {
          recordRecentProject({
            name: curMeta.name,
            path: res.path,
            editWidth: curMeta.edit_width,
            editHeight: curMeta.edit_height,
          });
        }
        onShowToast(`Saved ${res.filename} (${(res.bytes / 1024).toFixed(0)} KB)`);
      } catch (err) {
        reportError(err);
      }
    },
    [bridge, flushPendingParams, onShowToast, projectPath, recordRecentProject, reportError],
  );

  /** Shared tail of every "open project" flow once the engine has loaded the archive. */
  const adoptLoadedProject = useCallback(
    async (loadedMeta: WorldMeta, path: string | null) => {
      setProjectPath(path);
      await resetWorldSession(loadedMeta);
      recordRecentProject({
        name: loadedMeta.name,
        path,
        editWidth: loadedMeta.edit_width,
        editHeight: loadedMeta.edit_height,
      });
      onShowToast(`Opened ${loadedMeta.name} (${loadedMeta.edit_width}×${loadedMeta.edit_height})`);
    },
    [onShowToast, recordRecentProject, resetWorldSession],
  );

  const handleOpenProject = useCallback(
    async (openFilePicker: () => void) => {
      try {
        setErrorMessage(null);
        if (runtimeMode === "tauri") {
          if (!(await confirmDiscardIfDirty("open another project"))) {
            return;
          }
          const res = await bridge.openProjectDialog();
          if (res) {
            await adoptLoadedProject(res.meta, res.path);
          }
        } else {
          // `handleProjectFilePicked` asks before discarding, once a file has been chosen.
          openFilePicker();
        }
      } catch (err) {
        reportError(err);
      }
    },
    [adoptLoadedProject, bridge, confirmDiscardIfDirty, reportError, runtimeMode],
  );

  const handleOpenProjectPath = useCallback(
    async (path: string) => {
      if (!bridge.loadProjectFromPath) return;
      try {
        setErrorMessage(null);
        if (!(await confirmDiscardIfDirty("open another project"))) {
          return;
        }
        await adoptLoadedProject(await bridge.loadProjectFromPath(path), path);
      } catch (err) {
        reportError(err);
      }
    },
    [adoptLoadedProject, bridge, confirmDiscardIfDirty, reportError],
  );

  const handleOpenRecentPath = useCallback(
    async (entry: RecentProjectEntry) => {
      if (!entry.path) return;
      await handleOpenProjectPath(entry.path);
    },
    [handleOpenProjectPath],
  );

  const handleProjectFilePicked = useCallback(
    async (file: File | undefined, clearInput: () => void) => {
      if (!file) return;
      try {
        setErrorMessage(null);
        if (!(await confirmDiscardIfDirty("open another project"))) {
          return;
        }
        const loadedMeta = await bridge.loadProjectFromBytes(await file.arrayBuffer());
        await adoptLoadedProject(loadedMeta, null);
      } catch (err) {
        reportError(err);
      } finally {
        clearInput();
      }
    },
    [adoptLoadedProject, bridge, confirmDiscardIfDirty, reportError],
  );

  const handleRenameWorld = useCallback(
    async (trimmed: string) => {
      try {
        const updated = await bridge.renameWorld(trimmed);
        setMeta(updated);
        setProjectDirty(true);
      } catch (err) {
        reportError(err);
      }
    },
    [bridge, reportError],
  );

  const handleSaveCurrentBookmark = useCallback(
    async (draftName: string) => {
      const curMeta = metaRef.current;
      if (!curMeta) return;
      const snap = canvasHandleRef.current?.captureCameraSnapshot();
      if (!snap) return;
      const label = draftName.trim() || `View ${(curMeta.bookmarks?.length ?? 0) + 1}`;
      const nextBm: ViewportBookmark = {
        id: `bm-${Date.now()}`,
        name: label,
        center_lat_deg: snap.centerLatDeg,
        center_lon_deg: snap.centerLonDeg,
        zoom: snap.zoom,
        crop_bounds: snap.cropBounds,
      };
      try {
        const updated = await bridge.setBookmarks([...(curMeta.bookmarks ?? []), nextBm]);
        setMeta(updated);
        setProjectDirty(true);
        onShowToast(`Saved view "${label}"`);
      } catch (err) {
        reportError(err);
      }
    },
    [bridge, canvasHandleRef, onShowToast, reportError],
  );

  const handleDeleteBookmark = useCallback(
    async (id: string) => {
      const curMeta = metaRef.current;
      if (!curMeta) return;
      try {
        const next = (curMeta.bookmarks ?? []).filter((b) => b.id !== id);
        const updated = await bridge.setBookmarks(next);
        setMeta(updated);
        setProjectDirty(true);
      } catch (err) {
        reportError(err);
      }
    },
    [bridge, reportError],
  );

  const handleRunGlobalErosion = useCallback(
    async (config: GlobalErosionConfig) => {
      if (erodingRef.current || simRunningRef.current || !metaRef.current) return;

      // Claim the run before the first await, so a second trigger cannot pass the guards.
      const session = worldSessionRef.current;
      erodingRef.current = true;
      setEroding(true);
      setErosionProgress(null);
      setErrorMessage(null);
      try {
        await flushPendingParams();
        if (session !== worldSessionRef.current) return;

        const result = await bridge.runGlobalErosion(config, (progress) => {
          if (session === worldSessionRef.current) {
            setErosionProgress(progress);
          }
        });
        if (session !== worldSessionRef.current) return;

        applyMeta(result.meta);
        setTerrainDirty(true);
        setProjectDirty(true);
        setLastErosionSummary(result.summary);
        await reloadElevation(session, activeLayerRef.current === "elevation");

        const weatherLabel = result.summary.used_simulated_weather ? "simulated weather" : "uniform weather";
        onShowToast(
          `Eroded terrain (${Math.round(result.summary.elapsed_ms)} ms · ${weatherLabel})`,
        );
      } catch (err) {
        if (!isCancelledError(err) && session === worldSessionRef.current) {
          reportError(err);
        }
      } finally {
        erodingRef.current = false;
        setEroding(false);
      }
    },
    [applyMeta, bridge, flushPendingParams, onShowToast, reloadElevation, reportError],
  );

  /** Rebuilds the terrain from edited plates; resolves with whether the world changed. */
  const handleRebuildPlates = useCallback(
    async (request: PlateEditRequest): Promise<boolean> => {
      if (erodingRef.current || simRunningRef.current || !metaRef.current) return false;
      const session = worldSessionRef.current;
      setRebuildingPlates(true);
      setWorldBuildProgress(null);
      setErrorMessage(null);
      try {
        await flushPendingParams();
        const newMeta = await bridge.rebuildPlates(request, setWorldBuildProgress);
        if (session !== worldSessionRef.current) return false;

        applyMeta(newMeta);
        setTerrainDirty(true);
        setProjectDirty(true);
        // The engine drops the climate of the old continents.
        clearSimulatedViews();
        // From here on the edits are part of the world, whether or not the map can show it.
        try {
          await reloadElevation(session, true);
          onShowToast("Built new terrain from the edited plates");
        } catch (err) {
          if (session === worldSessionRef.current) {
            setErrorMessage(`The new terrain was built but could not be shown: ${errorText(err)}`);
          }
        }
        return true;
      } catch (err) {
        if (!isCancelledError(err) && session === worldSessionRef.current) {
          reportError(err);
        }
        return false;
      } finally {
        setRebuildingPlates(false);
      }
    },
    [applyMeta, bridge, clearSimulatedViews, flushPendingParams, onShowToast, reloadElevation, reportError],
  );

  /** Applies a change to the saved regions; resolves with whether the world now has it. */
  const changeRegions = useCallback(
    async (change: () => Promise<WorldMeta>, { opensOnly = false } = {}): Promise<boolean> => {
      const session = worldSessionRef.current;
      setErrorMessage(null);
      try {
        const newMeta = await change();
        if (session !== worldSessionRef.current) return false;
        applyMeta(newMeta);
        if (!opensOnly) setProjectDirty(true);
        return true;
      } catch (err) {
        if (session === worldSessionRef.current) reportError(err);
        return false;
      }
    },
    [applyMeta, reportError],
  );

  /** Runs a cancellable build from the world as the user sees it; resolves with the new world. */
  const runBuild = useCallback(
    async <P>(
      { cancelled, stop }: BuildSwitch,
      build: (onProgress: (progress: P) => void) => Promise<WorldMeta>,
      onProgress: (progress: P) => void,
    ): Promise<WorldMeta | null> => {
      const session = worldSessionRef.current;
      cancelled.current = false;
      setErrorMessage(null);
      try {
        await flushPendingParams();
        if (!(await settleTerrain()) || cancelled.current) return null;
        const newMeta = await build((progress) => {
          // A cancellation sent along with the build can reach the engine first, which has nothing
          // to stop by then. Progress shows that the build has begun, so ask again.
          if (cancelled.current) void stop();
          if (session === worldSessionRef.current) onProgress(progress);
        });
        if (session !== worldSessionRef.current) return null;
        applyMeta(newMeta);
        setProjectDirty(true);
        return newMeta;
      } catch (err) {
        if (!isCancelledError(err) && session === worldSessionRef.current) {
          // Something the user clicked makes no sense there, which leaves nothing broken.
          if (hasErrorCode(err, ERROR_CODES.invalidRealmEdit)) onShowToast(sentence(errorText(err)));
          else reportError(err);
        }
        return null;
      }
    },
    [applyMeta, flushPendingParams, onShowToast, reportError, settleTerrain],
  );

  /** Whether the user cancelled the region build that is under way. */
  const regionCancelledRef = useRef(false);
  /** Whether the user cancelled the political map that is being made. */
  const realmsCancelledRef = useRef(false);

  /** Stops the region build that is under way, whether or not the engine has begun it. */
  const handleCancelRegion = useCallback(async (): Promise<void> => {
    regionCancelledRef.current = true;
    try {
      await bridge.cancelCreateRegion();
    } catch (err) {
      reportError(err);
    }
  }, [bridge, reportError]);

  /** Stops the political map that is being made, whether or not the engine has begun it. */
  const handleCancelRealms = useCallback(async (): Promise<void> => {
    realmsCancelledRef.current = true;
    try {
      await bridge.cancelRealms();
    } catch (err) {
      reportError(err);
    }
  }, [bridge, reportError]);

  /** Loads the realms layer of a map that has changed, and goes to it if `opens`. */
  const refreshRealmsLayer = useCallback(
    async (newMeta: WorldMeta, opens: boolean): Promise<void> => {
      const session = worldSessionRef.current;
      const layer = activeLayerRef.current;
      if (!newMeta.realms) {
        if (layer === "realms") await handleSelectLayer(newMeta.has_simulation ? "biome" : "elevation");
        return;
      }
      if (!opens && layer !== "realms") return;
      setActiveLayer("realms");
      // From here on the map is part of the world, whether or not its layer can be shown.
      try {
        await loadLayer("realms", null, newMeta);
      } catch (err) {
        if (session === worldSessionRef.current) reportError(err);
      }
    },
    [handleSelectLayer, loadLayer, reportError],
  );

  /** Makes a political map and shows it; resolves with whether the world now has it. */
  const buildRealms = useCallback(
    async (
      build: (onProgress: RealmsProgressCb) => Promise<WorldMeta>,
      onProgress: RealmsProgressCb,
      opens = true,
    ): Promise<boolean> => {
      const stops = { cancelled: realmsCancelledRef, stop: handleCancelRealms };
      const newMeta = await runBuild(stops, build, onProgress);
      if (newMeta) await refreshRealmsLayer(newMeta, opens);
      return newMeta !== null;
    },
    [handleCancelRealms, refreshRealmsLayer, runBuild],
  );

  /** Makes a new political map from the current simulation. */
  const handleGenerateRealms = useCallback(
    (settings: RealmSettings, onProgress: RealmsProgressCb) =>
      buildRealms((forward) => bridge.generateRealms(settings, forward), onProgress),
    [bridge, buildRealms],
  );

  /** Redoes the political map on the current simulation, keeping its cities and realms. */
  const handleUpdateRealms = useCallback(
    (onProgress: RealmsProgressCb) =>
      buildRealms((forward) => bridge.updateRealms(forward), onProgress),
    [bridge, buildRealms],
  );

  /** Changes the political map; resolves with whether it took the change. */
  const handleEditRealms = useCallback(
    (edit: RealmEdit, onProgress: RealmsProgressCb) =>
      buildRealms((forward) => bridge.editRealms(edit, forward), onProgress, false),
    [bridge, buildRealms],
  );

  /** Goes through the history of the political map, which is apart from that of the terrain. */
  const stepRealms = useCallback(
    async (step: () => Promise<WorldMeta>): Promise<void> => {
      const session = worldSessionRef.current;
      const hadRealms = Boolean(metaRef.current?.realms);
      setErrorMessage(null);
      try {
        const newMeta = await step();
        if (session !== worldSessionRef.current) return;
        applyMeta(newMeta);
        setProjectDirty(true);
        await refreshRealmsLayer(newMeta, !hadRealms);
        // Another map may have been made for more or fewer people.
        if (activeLayerRef.current === "population") await handleSelectLayer("population");
      } catch (err) {
        if (session === worldSessionRef.current) reportError(err);
      }
    },
    [applyMeta, handleSelectLayer, refreshRealmsLayer, reportError],
  );
  const handleUndoRealms = useCallback(
    () => stepRealms(() => bridge.undoRealms()),
    [bridge, stepRealms],
  );
  const handleRedoRealms = useCallback(
    () => stepRealms(() => bridge.redoRealms()),
    [bridge, stepRealms],
  );

  const buildRegion = useCallback(
    async (
      build: (onProgress: RegionProgressCb) => Promise<WorldMeta>,
      onProgress: RegionProgressCb,
    ): Promise<boolean> => {
      const stops = { cancelled: regionCancelledRef, stop: handleCancelRegion };
      return (await runBuild(stops, build, onProgress)) !== null;
    },
    [handleCancelRegion, runBuild],
  );

  /** Makes a regional map of the open world; resolves with whether the world now holds it. */
  const handleCreateRegion = useCallback(
    (spec: RegionSpec, onProgress: RegionProgressCb) =>
      buildRegion((forward) => bridge.createRegion(spec, forward), onProgress),
    [bridge, buildRegion],
  );

  /** Rebuilds a saved region from the current simulation, keeping its ID and name. */
  const handleUpdateRegion = useCallback(
    (id: string, onProgress: RegionProgressCb) =>
      buildRegion((forward) => bridge.updateRegion(id, forward), onProgress),
    [bridge, buildRegion],
  );

  /** Reopens a saved region by recalculating its rivers, climate, and biomes. */
  const handleOpenRegion = useCallback(
    (id: string) => changeRegions(() => bridge.openRegion(id), { opensOnly: true }),
    [bridge, changeRegions],
  );

  /** Renames a saved region. */
  const handleRenameRegion = useCallback(
    (id: string, name: string) => changeRegions(() => bridge.renameRegion(id, name)),
    [bridge, changeRegions],
  );

  /** Deletes a saved region, closing it if it is open. */
  const handleDeleteRegion = useCallback(
    (id: string) => changeRegions(() => bridge.deleteRegion(id)),
    [bridge, changeRegions],
  );

  const announceExport = useCallback(
    (outcome: ExportOutcome | null) => {
      if (outcome) {
        onShowToast(`Exported ${outcome.label} (${(outcome.bytes / 1024).toFixed(1)} KB)`);
      }
      return outcome;
    },
    [onShowToast],
  );

  const handleRunRegionExport = useCallback(
    async (req: ExportRequest) => announceExport(await bridge.exportRegionInteractive(req)),
    [announceExport, bridge],
  );

  const handleRunExport = useCallback(
    async (req: ExportRequest) => {
      await flushPendingParams();
      return announceExport(await bridge.exportInteractive(req));
    },
    [announceExport, bridge, flushPendingParams],
  );

  const toggleOverlay = useCallback((key: keyof OverlayOptions) => {
    setOverlays((prev) => ({ ...prev, [key]: !prev[key] }));
  }, []);

  const updateParams = useCallback(
    (nextParams: PlanetParams) => {
      const seaChanged = nextParams.sea_level_offset_m !== paramsRef.current.sea_level_offset_m;
      setParams(nextParams);
      setParamsDirty(true);
      setProjectDirty(true);
      scheduleParamsSync(nextParams, simGridRef.current, seaChanged);
    },
    [scheduleParamsSync],
  );

  const updateParam = useCallback(
    <K extends keyof PlanetParams>(key: K, value: PlanetParams[K]) => {
      updateParams({ ...paramsRef.current, [key]: value });
    },
    [updateParams],
  );

  const updateSimGrid = useCallback(
    (nextGrid: { width: number; height: number }) => {
      setSimGrid(nextGrid);
      setParamsDirty(true);
      setProjectDirty(true);
      scheduleParamsSync(paramsRef.current, nextGrid, false);
    },
    [scheduleParamsSync],
  );

  const applyRegionRealmsMeta = useCallback(
    (nextMeta: WorldMeta) => {
      applyMeta(nextMeta);
      setProjectDirty(true);
    },
    [applyMeta],
  );

  const simStale = Boolean(
    meta?.has_simulation && (meta.simulation_stale || paramsDirty || terrainDirty),
  );

  return {
    meta,
    applyRegionRealmsMeta,
    politicalMap,
    realmsOutdated: Boolean(meta?.realms && (meta.realms.outdated || terrainDirty)),
    handleGenerateRealms,
    handleUpdateRealms,
    handleEditRealms,
    handleUndoRealms,
    handleRedoRealms,
    handleCancelRealms,
    params,
    simGrid,
    projectDirty,
    recentProjects,
    creatingWorld,
    rebuildingPlates,
    worldCount,
    worldBuildProgress,
    canUndo,
    canRedo,
    activeLayer,
    selectedMonth,
    lastSelectedMonth,
    timelinePlaying,
    setTimelinePlaying,
    overlays,
    elevation,
    loadedRaster,
    lakeMask,
    rivers,
    windField,
    oceanCurrentField,
    simRunning,
    simProgress,
    simSummary,
    simStale,
    eroding,
    erosionProgress,
    lastErosionSummary,
    pinnedPoint,
    inspection,
    errorMessage,
    handleSelectLayer,
    handleSelectMonth,
    handleSimulate,
    handleRunGlobalErosion,
    handleInspectPoint,
    handleBrushStamp,
    handleUndo,
    handleRedo,
    handleCreateWorld,
    handleCancelCreateWorld,
    handleRebuildPlates,
    handleCreateRegion,
    handleCancelRegion,
    handleOpenRegion,
    handleUpdateRegion,
    handleRenameRegion,
    handleDeleteRegion,
    settleTerrain,
    reportError,
    handleImportHeightmap,
    handleSaveProject,
    handleOpenProject,
    handleOpenProjectPath,
    handleOpenRecentPath,
    handleProjectFilePicked,
    confirmDiscardIfDirty,
    handleRenameWorld,
    handleSaveCurrentBookmark,
    handleDeleteBookmark,
    handleRunExport,
    handleRunRegionExport,
    toggleOverlay,
    updateParam,
    updateParams,
    updateSimGrid,
  };
}

export type WorldSession = ReturnType<typeof useWorldSession>;
