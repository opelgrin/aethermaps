import { useCallback, useEffect, useMemo, useState } from "react";
import * as Slider from "@radix-ui/react-slider";
import {
  Activity,
  Compass,
  Eye,
  Globe2,
  Layers,
  Map as MapIcon,
  MapPin,
  Play,
  SlidersHorizontal,
} from "lucide-react";

import {
  createEngineBridge,
  DEFAULT_PLANET_PARAMS,
  DISPLAY_LAYERS,
  getRuntimeMode,
  LAYER_SPECS,
} from "./bridge";
import type {
  CellClimateReport,
  LayerId,
  PlanetParams,
  RiverNetwork,
  SimProgress,
  SimSummary,
  WorldMeta,
} from "./bridge";
import { WebGLMapCanvas } from "./components/WebGLMapCanvas";
import type { HoverSample } from "./components/WebGLMapCanvas";
import { MONTH_LABELS } from "./lib/colorscales";
import { DEFAULT_OVERLAY_OPTIONS } from "./webgl/types";
import type { OverlayOptions, ViewMode } from "./webgl/types";

interface VectorFieldState {
  u: ArrayBuffer;
  v: ArrayBuffer;
  width: number;
  height: number;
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

  const [meta, setMeta] = useState<WorldMeta | null>(null);
  const [params, setParams] = useState<PlanetParams>(DEFAULT_PLANET_PARAMS);
  const [viewMode, setViewMode] = useState<ViewMode>("2d");
  const [activeLayer, setActiveLayer] = useState<LayerId>("elevation");
  const [selectedMonth, setSelectedMonth] = useState<number | null>(null);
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

  const handleSelectLayer = async (layer: LayerId) => {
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
  };

  const handleSelectMonth = async (month: number | null) => {
    setSelectedMonth(month);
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
  };

  const handleSimulate = async () => {
    setSimRunning(true);
    setErrorMessage(null);
    try {
      const summary = await bridge.runSimulation(params, (progress) => {
        setSimProgress(progress);
      });
      setSimSummary(summary);
      const updatedMeta = await bridge.getWorldMeta();
      setMeta(updatedMeta);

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
  };

  const handleInspectPoint = async (lat: number, lon: number) => {
    setPinnedPoint({ lat, lon });
    try {
      setErrorMessage(null);
      const report = await bridge.inspectPoint(lat, lon);
      setInspection(report);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    }
  };

  const toggleOverlay = (key: keyof OverlayOptions) => {
    setOverlays((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const renderedLayer = loadedRaster?.layer ?? activeLayer;
  const renderedSpec = LAYER_SPECS[renderedLayer];
  const dataWidth =
    renderedSpec.grid === "sim" ? (meta?.sim_width ?? 0) : (meta?.edit_width ?? 0);
  const dataHeight =
    renderedSpec.grid === "sim" ? (meta?.sim_height ?? 0) : (meta?.edit_height ?? 0);

  return (
    <div className="flex h-full w-full flex-col bg-slate-950 text-slate-100">
      {/* Top Toolbar */}
      <header className="flex h-12 shrink-0 items-center justify-between border-b border-slate-800 bg-slate-900/90 px-4">
        <div className="flex items-center gap-3">
          <div className="flex items-center gap-2 font-semibold tracking-tight text-slate-100">
            <Globe2 className="h-5 w-5 text-sky-400" />
            <span>AetherMaps</span>
          </div>
          <span
            data-testid="runtime-badge"
            className="rounded-full border border-slate-700 bg-slate-800 px-2.5 py-0.5 text-[11px] font-medium text-slate-300"
          >
            {runtimeMode === "tauri" ? "Tauri Desktop" : "HTTP Dev Bridge"}
          </span>
          {meta && (
            <span
              data-testid="world-meta-badge"
              className="hidden text-xs text-slate-400 lg:inline"
            >
              {meta.name} · {meta.edit_width}×{meta.edit_height} edit · {meta.sim_width}×
              {meta.sim_height} sim
            </span>
          )}
        </div>

        {/* Center 2D / 3D Globe Toggle */}
        <div className="flex items-center rounded-md border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
          <button
            type="button"
            data-testid="view-mode-2d"
            onClick={() => setViewMode("2d")}
            className={`inline-flex items-center gap-1.5 rounded px-2.5 py-1 font-medium transition ${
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
            onClick={() => setViewMode("3d")}
            className={`inline-flex items-center gap-1.5 rounded px-2.5 py-1 font-medium transition ${
              viewMode === "3d"
                ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <Globe2 className="h-3.5 w-3.5" />
            <span>3D Globe</span>
          </button>
        </div>

        <div className="flex items-center gap-3">
          {simRunning && simProgress && (
            <div
              data-testid="sim-progress"
              className="flex items-center gap-2 text-xs text-sky-300"
            >
              <Activity className="h-3.5 w-3.5 animate-pulse" />
              <span>
                {simProgress.stage_label} ({Math.round(simProgress.fraction * 100)}%)
              </span>
            </div>
          )}
          <button
            type="button"
            data-testid="simulate-button"
            disabled={simRunning || !meta}
            onClick={() => void handleSimulate()}
            className="inline-flex items-center gap-1.5 rounded-md bg-sky-500 px-3 py-1.5 text-xs font-semibold text-slate-950 shadow-xs transition hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
          >
            <Play className="h-3.5 w-3.5 fill-current" />
            {simRunning ? "Simulating..." : "Simulate Climate"}
          </button>
        </div>
      </header>

      {errorMessage && (
        <div
          role="alert"
          data-testid="error-banner"
          className="border-b border-rose-800 bg-rose-950/90 px-4 py-2 text-xs text-rose-200"
        >
          {errorMessage}
        </div>
      )}

      {/* Main Workspace */}
      <div className="flex min-h-0 flex-1">
        {/* Left Sidebar: Layers, Overlays & Planet Params */}
        <aside className="flex w-64 shrink-0 flex-col gap-5 overflow-y-auto border-r border-slate-800 bg-slate-900/60 p-3.5">
          <section>
            <div className="mb-2 flex items-center gap-1.5 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
              <Layers className="h-3.5 w-3.5" />
              <span>Map Layers</span>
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
                    <span className="text-[10px] text-slate-400 uppercase">{layer.grid}</span>
                  </button>
                );
              })}
            </div>
          </section>

          {/* GPU / Vector Overlay Toggles */}
          <section>
            <div className="mb-2 flex items-center gap-1.5 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
              <Eye className="h-3.5 w-3.5" />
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

          {(activeSpec.supportsMonth || overlays.winds) && meta?.has_simulation && (
            <section>
              <div className="mb-2 flex items-center justify-between text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                <span>Season</span>
                <span className="text-sky-300">
                  {selectedMonth === null ? "Annual" : MONTH_LABELS[selectedMonth]}
                </span>
              </div>
              <div className="grid grid-cols-4 gap-1">
                <button
                  type="button"
                  onClick={() => void handleSelectMonth(null)}
                  className={`col-span-4 rounded px-2 py-1 text-[11px] font-medium ${
                    selectedMonth === null
                      ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/50"
                      : "bg-slate-800/70 text-slate-300 hover:bg-slate-800"
                  }`}
                >
                  Annual Mean / Total
                </button>
                {MONTH_LABELS.map((label, idx) => (
                  <button
                    key={label}
                    type="button"
                    data-testid={`month-btn-${idx}`}
                    onClick={() => void handleSelectMonth(idx)}
                    className={`rounded px-1.5 py-1 text-[11px] font-medium ${
                      selectedMonth === idx
                        ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/50"
                        : "bg-slate-800/60 text-slate-400 hover:bg-slate-800 hover:text-slate-200"
                    }`}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </section>
          )}

          <section className="flex flex-col gap-3">
            <div className="flex items-center gap-1.5 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
              <SlidersHorizontal className="h-3.5 w-3.5" />
              <span>Planetary Knobs</span>
            </div>

            <ParamSlider
              label="Temp Offset"
              value={params.global_temp_offset_c}
              min={-8}
              max={8}
              step={0.5}
              unit="°C"
              onChange={(v) => setParams((p) => ({ ...p, global_temp_offset_c: v }))}
            />
            <ParamSlider
              label="Axial Tilt"
              value={params.axial_tilt_deg}
              min={10}
              max={35}
              step={0.5}
              unit="°"
              onChange={(v) => setParams((p) => ({ ...p, axial_tilt_deg: v }))}
            />
            <ParamSlider
              label="Sea Level"
              value={params.sea_level_offset_m}
              min={-500}
              max={500}
              step={25}
              unit="m"
              onChange={(v) => setParams((p) => ({ ...p, sea_level_offset_m: v }))}
            />
            <ParamSlider
              label="Moisture"
              value={params.moisture_factor}
              min={0.5}
              max={1.5}
              step={0.05}
              unit="×"
              onChange={(v) => setParams((p) => ({ ...p, moisture_factor: v }))}
            />
          </section>
        </aside>

        {/* Center WebGL2 Viewport */}
        <main className="min-w-0 flex-1">
          <WebGLMapCanvas
            viewMode={viewMode}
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
            onHover={setHoverSample}
            onSelectPoint={(lat, lon) => void handleInspectPoint(lat, lon)}
          />
        </main>

        {/* Right Inspector */}
        <aside className="flex w-72 shrink-0 flex-col gap-4 overflow-y-auto border-l border-slate-800 bg-slate-900/60 p-3.5">
          <div className="flex items-center gap-1.5 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
            <MapPin className="h-3.5 w-3.5" />
            <span>Cell Inspector</span>
          </div>

          {inspection ? (
            <div data-testid="cell-inspector" className="flex flex-col gap-3 text-xs">
              <div className="grid grid-cols-2 gap-2 rounded-md border border-slate-800 bg-slate-950/70 p-2.5">
                <div>
                  <div className="text-[10px] text-slate-400">Coordinates</div>
                  <div className="font-mono text-slate-200">
                    {inspection.lat_deg.toFixed(1)}°, {inspection.lon_deg.toFixed(1)}°
                  </div>
                </div>
                <div>
                  <div className="text-[10px] text-slate-400">Elevation</div>
                  <div className="font-mono text-slate-200">
                    {Math.round(inspection.elevation_m)} m
                  </div>
                </div>
              </div>

              {inspection.has_simulation ? (
                <>
                  <div className="flex flex-wrap gap-1.5">
                    {inspection.koppen_code && (
                      <span className="rounded bg-sky-500/20 px-2 py-0.5 font-mono text-[11px] text-sky-300">
                        Köppen: {inspection.koppen_code}
                      </span>
                    )}
                    {inspection.biome_code && (
                      <span className="rounded bg-emerald-500/20 px-2 py-0.5 text-[11px] text-emerald-300">
                        {inspection.biome_code}
                      </span>
                    )}
                  </div>

                  <div className="grid grid-cols-2 gap-2 rounded-md border border-slate-800 bg-slate-950/70 p-2.5">
                    <div>
                      <div className="text-[10px] text-slate-400">Mean Temp</div>
                      <div className="font-mono text-slate-200">
                        {inspection.mean_temp_c?.toFixed(1) ?? "—"} °C
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-slate-400">Annual Precip</div>
                      <div className="font-mono text-slate-200">
                        {Math.round(inspection.annual_precip_mm ?? 0)} mm/yr
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-slate-400">Discharge</div>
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
                  </div>
                </>
              ) : (
                <p className="text-slate-400">
                  Run <span className="text-slate-200">Simulate Climate</span> to populate biomes,
                  Köppen classes, rivers, lakes, winds, and ocean currents.
                </p>
              )}
            </div>
          ) : (
            <p className="text-xs text-slate-400">
              Drag to pan (2D) or orbit (3D), scroll to zoom, and click anywhere to inspect cell
              climate and hydrology.
            </p>
          )}

          {simSummary && (
            <div
              data-testid="sim-summary"
              className="mt-auto rounded-md border border-slate-800 bg-slate-950/70 p-2.5 text-xs"
            >
              <div className="mb-1.5 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                Last Simulation
              </div>
              <div className="grid grid-cols-2 gap-y-1 text-[11px] text-slate-300">
                <span className="text-slate-400">Runtime</span>
                <span className="text-right font-mono">{simSummary.elapsed_ms.toFixed(0)} ms</span>
                <span className="text-slate-400">Mean Temp</span>
                <span className="text-right font-mono">{simSummary.temp_mean_c.toFixed(1)} °C</span>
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
        </aside>
      </div>

      {/* Bottom Status Bar */}
      <footer className="flex h-7 shrink-0 items-center justify-between border-t border-slate-800 bg-slate-900/90 px-4 text-[11px] text-slate-400">
        <div className="flex items-center gap-3 font-mono">
          <Compass className="h-3.5 w-3.5 text-slate-500" />
          {hoverSample ? (
            <span>
              {hoverSample.lat.toFixed(1)}°, {hoverSample.lon.toFixed(1)}°
              {hoverSample.elevationM !== null && ` · elev ${Math.round(hoverSample.elevationM)} m`}
              {` · ${renderedSpec.label.toLowerCase()} ${formatSampleValue(renderedLayer, hoverSample.value)}`}
            </span>
          ) : (
            <span>Hover map to inspect coordinates · Drag to pan/orbit · Scroll to zoom</span>
          )}
        </div>
        <div className="font-mono text-slate-500">
          {meta ? `${meta.engine_id} v${meta.engine_version}` : "Connecting to engine..."}
        </div>
      </footer>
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

function formatSampleValue(layer: LayerId, value: number): string {
  const spec = LAYER_SPECS[layer];
  if (spec.dtype === "u8") {
    return `#${value}`;
  }
  return `${value.toFixed(1)} ${spec.unit}`;
}

export default App;
