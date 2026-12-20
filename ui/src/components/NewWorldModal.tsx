import { useEffect, useRef, useState } from "react";
import * as Slider from "@radix-ui/react-slider";
import * as Tabs from "@radix-ui/react-tabs";
import { Dices, FolderOpen, ImageUp, Mountain, Sparkles, Waves, X } from "lucide-react";

import { DEFAULT_PLANET_PARAMS, SIM_GRID_PRESETS } from "../bridge";
import type { HeightmapImportConfig, NewWorldSpec, PlanetParams } from "../bridge";

export interface NewProjectOptions {
  autoSimulate: boolean;
  simGrid: { width: number; height: number };
  params: PlanetParams;
}

interface NewWorldModalProps {
  open: boolean;
  busy: boolean;
  initialTab?: "procedural" | "import" | "blank";
  onClose: () => void;
  onOpenProject: () => void;
  onCreateWorld: (spec: NewWorldSpec, options: NewProjectOptions) => Promise<void>;
  onImportHeightmap: (
    pngBytes: ArrayBuffer,
    cfg: HeightmapImportConfig,
    options: NewProjectOptions,
  ) => Promise<void>;
}

const RESOLUTIONS: readonly { width: number; height: number; label: string; hint: string }[] = [
  { width: 1024, height: 512, label: "1024 × 512", hint: "Default · Fast (~2 MB)" },
  { width: 2048, height: 1024, label: "2048 × 1024", hint: "Detailed (~8 MB)" },
  { width: 4096, height: 2048, label: "4096 × 2048", hint: "Ultra (~33 MB)" },
];

type ProceduralArchetype = "procedural" | "cordillera" | "supercontinent" | "archipelago";

const ARCHETYPES: readonly { id: ProceduralArchetype; label: string; desc: string }[] = [
  { id: "procedural", label: "Procedural Seed", desc: "FBM continents + ridged mountain chains" },
  { id: "cordillera", label: "N–S Cordillera", desc: "Continuous alpine spine & rain shadows" },
  { id: "supercontinent", label: "Supercontinent", desc: "Pangea-like landmass & monsoons" },
  { id: "archipelago", label: "Archipelago", desc: "Equatorial volcanic island chains" },
];

interface ClimatePreset {
  id: string;
  label: string;
  desc: string;
  params: PlanetParams;
}

const CLIMATE_PRESETS: readonly ClimatePreset[] = [
  {
    id: "earth",
    label: "Earth-like",
    desc: "0 °C · 23.4° tilt · 1.0× moisture",
    params: DEFAULT_PLANET_PARAMS,
  },
  {
    id: "ice_age",
    label: "Ice Age",
    desc: "-5 °C · -100 m sea · 0.85× moisture",
    params: {
      global_temp_offset_c: -5.0,
      axial_tilt_deg: 22.5,
      sea_level_offset_m: -100.0,
      moisture_factor: 0.85,
    },
  },
  {
    id: "greenhouse",
    label: "Greenhouse",
    desc: "+4.5 °C · +65 m sea · 1.25× moisture",
    params: {
      global_temp_offset_c: 4.5,
      axial_tilt_deg: 23.44,
      sea_level_offset_m: 65.0,
      moisture_factor: 1.25,
    },
  },
  {
    id: "high_tilt",
    label: "High Seasonality",
    desc: "0 °C · 36° axial tilt · extreme summers",
    params: {
      global_temp_offset_c: 0.0,
      axial_tilt_deg: 36.0,
      sea_level_offset_m: 0.0,
      moisture_factor: 1.0,
    },
  },
];

export function NewWorldModal({
  open,
  busy,
  initialTab = "procedural",
  onClose,
  onOpenProject,
  onCreateWorld,
  onImportHeightmap,
}: NewWorldModalProps) {
  const [tab, setTab] = useState<"procedural" | "import" | "blank">(initialTab);
  const [resIdx, setResIdx] = useState(0);
  const [simIdx, setSimIdx] = useState(0);
  const [climatePresetId, setClimatePresetId] = useState<string>("earth");
  const [autoSimulate, setAutoSimulate] = useState(false);

  // Project naming + Procedural state
  const [projectName, setProjectName] = useState(
    initialTab === "blank"
      ? "Blank Ocean"
      : initialTab === "import"
        ? "Imported World"
        : "New Aether World",
  );
  const [nameTouched, setNameTouched] = useState(false);
  const [archetype, setArchetype] = useState<ProceduralArchetype>("procedural");
  const [seed, setSeed] = useState(42_001);

  // Blank ocean state
  const [blankDepthM, setBlankDepthM] = useState(-2500);

  // PNG Heightmap import state
  const [pngBytes, setPngBytes] = useState<ArrayBuffer | null>(null);
  const [pngFilename, setPngFilename] = useState<string | null>(null);
  const [previewBitmap, setPreviewBitmap] = useState<ImageData | null>(null);
  const [seaLevelNorm, setSeaLevelNorm] = useState(0.45);
  const [minElevM, setMinElevM] = useState(-5000);
  const [maxElevM, setMaxElevM] = useState(6000);
  const [autoBathymetry, setAutoBathymetry] = useState(true);
  const [localError, setLocalError] = useState<string | null>(null);

  const previewCanvasRef = useRef<HTMLCanvasElement | null>(null);

  // Re-render live sea-level calibration preview whenever slider or uploaded PNG changes
  useEffect(() => {
    const canvas = previewCanvasRef.current;
    if (!canvas || !previewBitmap) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    canvas.width = previewBitmap.width;
    canvas.height = previewBitmap.height;

    const src = previewBitmap.data;
    const out = ctx.createImageData(previewBitmap.width, previewBitmap.height);
    const dst = out.data;
    const seaByte = seaLevelNorm * 255;

    for (let i = 0; i < src.length; i += 4) {
      const gray = src[i] ?? 0;
      if (gray >= seaByte) {
        const t = Math.min(1, (gray - seaByte) / Math.max(1, 255 - seaByte));
        dst[i] = Math.round(66 + t * 175);
        dst[i + 1] = Math.round(138 + t * 92);
        dst[i + 2] = Math.round(74 + t * 140);
      } else {
        const t = gray / Math.max(1, seaByte);
        dst[i] = Math.round(14 + t * 44);
        dst[i + 1] = Math.round(40 + t * 88);
        dst[i + 2] = Math.round(84 + t * 96);
      }
      dst[i + 3] = 255;
    }
    ctx.putImageData(out, 0, 0);
  }, [previewBitmap, seaLevelNorm]);

  if (!open) return null;

  const selectedRes = RESOLUTIONS[resIdx] ?? RESOLUTIONS[0];
  const width = selectedRes?.width ?? 1024;
  const height = selectedRes?.height ?? 512;

  const selectedSim = SIM_GRID_PRESETS[simIdx] ?? SIM_GRID_PRESETS[0];
  const simGrid = {
    width: selectedSim?.width ?? 180,
    height: selectedSim?.height ?? 90,
  };

  const selectedClimate =
    CLIMATE_PRESETS.find((p) => p.id === climatePresetId) ?? CLIMATE_PRESETS[0];
  const initialParams = selectedClimate?.params ?? DEFAULT_PLANET_PARAMS;

  const handleTabChange = (next: "procedural" | "import" | "blank") => {
    setTab(next);
    if (!nameTouched) {
      if (next === "blank") {
        setProjectName("Blank Ocean");
      } else if (next === "import") {
        setProjectName(pngFilename ? pngFilename.replace(/\.png$/i, "") : "Imported World");
      } else {
        setProjectName("New Aether World");
      }
    }
  };

  const handleFileSelected = async (file: File | undefined) => {
    if (!file) return;
    setLocalError(null);
    try {
      const buf = await file.arrayBuffer();
      setPngBytes(buf);
      setPngFilename(file.name);
      const base = file.name.replace(/\.png$/i, "");
      if (base.length > 0 && !nameTouched) {
        setProjectName(base);
      }

      const blob = new Blob([buf], { type: "image/png" });
      const url = URL.createObjectURL(blob);
      try {
        const img = new Image();
        await new Promise<void>((resolve, reject) => {
          img.onload = () => resolve();
          img.onerror = () => reject(new Error("Could not decode PNG preview"));
          img.src = url;
        });
        const tw = 320;
        const th = 160;
        const off = document.createElement("canvas");
        off.width = tw;
        off.height = th;
        const ctx = off.getContext("2d");
        if (ctx) {
          ctx.drawImage(img, 0, 0, tw, th);
          setPreviewBitmap(ctx.getImageData(0, 0, tw, th));
        }
      } finally {
        URL.revokeObjectURL(url);
      }
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSubmit = async () => {
    setLocalError(null);
    const options: NewProjectOptions = {
      autoSimulate: tab !== "blank" && autoSimulate,
      simGrid,
      params: initialParams,
    };
    const resolvedName = projectName.trim() || (tab === "blank" ? "Blank Ocean" : "Aether World");

    try {
      if (tab === "blank") {
        await onCreateWorld(
          {
            mode: "blank_ocean",
            name: resolvedName,
            width,
            height,
            depth_m: blankDepthM,
            sim_width: simGrid.width,
            sim_height: simGrid.height,
            params: initialParams,
          },
          options,
        );
      } else if (tab === "procedural") {
        if (archetype === "procedural") {
          await onCreateWorld(
            {
              mode: "procedural",
              name: resolvedName,
              width,
              height,
              seed,
              sim_width: simGrid.width,
              sim_height: simGrid.height,
              params: initialParams,
            },
            options,
          );
        } else {
          await onCreateWorld(
            {
              mode: "synthetic",
              preset: archetype,
              name: resolvedName,
              width,
              height,
              seed,
              sim_width: simGrid.width,
              sim_height: simGrid.height,
              params: initialParams,
            },
            options,
          );
        }
      } else {
        if (!pngBytes) {
          setLocalError("Choose an 8-bit or 16-bit PNG heightmap file first.");
          return;
        }
        await onImportHeightmap(
          pngBytes,
          {
            name: resolvedName,
            target_width: width,
            target_height: height,
            min_elevation_m: minElevM,
            max_elevation_m: maxElevM,
            sea_level_norm: seaLevelNorm,
            auto_bathymetry: autoBathymetry,
          },
          options,
        );
      }
      onClose();
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div
      data-testid="new-world-modal"
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="flex max-h-[90vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border border-slate-700/80 bg-slate-900 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-slate-800 px-5 py-3.5">
          <div>
            <h2 className="text-sm font-semibold text-slate-100">New Project</h2>
            <p className="text-[11px] text-slate-400">
              Configure world terrain source, edit/simulation grids, and initial planetary climate.
            </p>
          </div>
          <button
            type="button"
            aria-label="Close modal"
            onClick={onClose}
            className="rounded-md p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Two-Column Studio Dialog Body */}
        <div className="grid min-h-0 flex-1 grid-cols-1 overflow-y-auto md:grid-cols-[1.25fr_0.95fr]">
          {/* Left Column: Terrain Source */}
          <div className="flex flex-col border-b border-slate-800 md:border-r md:border-b-0">
            <Tabs.Root
              value={tab}
              onValueChange={(v) =>
                handleTabChange(v === "import" ? "import" : v === "blank" ? "blank" : "procedural")
              }
              className="flex flex-1 flex-col"
            >
              <Tabs.List className="grid grid-cols-3 gap-1 border-b border-slate-800 bg-slate-950/60 px-4 py-2 text-xs">
                <Tabs.Trigger
                  value="procedural"
                  data-testid="new-world-tab-procedural"
                  className="inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
                >
                  <Mountain className="h-3.5 w-3.5" />
                  <span>Procedural</span>
                </Tabs.Trigger>
                <Tabs.Trigger
                  value="import"
                  data-testid="new-world-tab-import"
                  className="inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
                >
                  <ImageUp className="h-3.5 w-3.5" />
                  <span>Heightmap PNG</span>
                </Tabs.Trigger>
                <Tabs.Trigger
                  value="blank"
                  data-testid="new-world-tab-blank"
                  className="inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
                >
                  <Waves className="h-3.5 w-3.5" />
                  <span>Blank Ocean</span>
                </Tabs.Trigger>
              </Tabs.List>

              <div className="flex flex-1 flex-col gap-3.5 p-4 text-xs">
                <Tabs.Content value="procedural" className="flex flex-col gap-3.5">
                  <div>
                    <div className="mb-1.5 text-[11px] font-medium text-slate-400">
                      Landform Archetype
                    </div>
                    <div className="grid grid-cols-2 gap-2">
                      {ARCHETYPES.map((a) => (
                        <button
                          key={a.id}
                          type="button"
                          onClick={() => setArchetype(a.id)}
                          className={`flex flex-col items-start rounded-lg border px-2.5 py-2 text-left transition ${
                            archetype === a.id
                              ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                              : "border-slate-800 bg-slate-950/60 text-slate-300 hover:border-slate-700"
                          }`}
                        >
                          <span className="font-medium">{a.label}</span>
                          <span className="text-[10px] text-slate-400">{a.desc}</span>
                        </button>
                      ))}
                    </div>
                  </div>

                  <div>
                    <label className="mb-1 block text-[11px] text-slate-400">
                      Deterministic Seed
                    </label>
                    <div className="flex gap-1.5">
                      <input
                        type="number"
                        value={seed}
                        onChange={(e) => setSeed(Math.max(0, Number(e.target.value) || 0))}
                        className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                      />
                      <button
                        type="button"
                        title="Randomize seed"
                        onClick={() => setSeed(Math.floor(Math.random() * 999_999) + 1)}
                        className="rounded-md border border-slate-700 bg-slate-800 px-2.5 text-slate-200 hover:bg-slate-700"
                      >
                        <Dices className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                </Tabs.Content>

                <Tabs.Content value="import" className="flex flex-col gap-3">
                  <div className="flex items-center justify-between gap-2 rounded-lg border border-dashed border-slate-700 bg-slate-950/60 px-3 py-2.5">
                    <div className="min-w-0">
                      <div className="font-medium text-slate-200">
                        {pngFilename ?? "Select 8-bit or 16-bit PNG heightmap"}
                      </div>
                      <div className="text-[10px] text-slate-400">
                        Equirectangular grayscale; bilinear-resampled with seamless ±180° wrap
                      </div>
                    </div>
                    <label className="shrink-0 cursor-pointer rounded-md bg-slate-800 px-3 py-1.5 font-medium text-slate-100 hover:bg-slate-700">
                      <span>Browse…</span>
                      <input
                        type="file"
                        accept="image/png"
                        data-testid="heightmap-file-input"
                        onChange={(e) => void handleFileSelected(e.target.files?.[0])}
                        className="sr-only"
                      />
                    </label>
                  </div>

                  {previewBitmap && (
                    <div className="overflow-hidden rounded-lg border border-slate-800 bg-slate-950">
                      <canvas
                        ref={previewCanvasRef}
                        data-testid="heightmap-preview-canvas"
                        className="block aspect-2/1 w-full object-cover"
                      />
                    </div>
                  )}

                  <div className="grid grid-cols-2 gap-2.5">
                    <div>
                      <label className="mb-1 block text-[11px] text-slate-400">
                        Min Depth (m)
                      </label>
                      <input
                        type="number"
                        value={minElevM}
                        onChange={(e) => setMinElevM(Number(e.target.value) || -5000)}
                        className="w-full rounded-md border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] text-slate-400">
                        Max Peak (m)
                      </label>
                      <input
                        type="number"
                        value={maxElevM}
                        onChange={(e) => setMaxElevM(Number(e.target.value) || 6000)}
                        className="w-full rounded-md border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                      />
                    </div>
                  </div>

                  <div>
                    <div className="mb-1 flex items-center justify-between text-[11px]">
                      <span className="text-slate-400">Sea-Level Calibration Threshold</span>
                      <span className="font-mono text-sky-300">
                        {Math.round(seaLevelNorm * 100)}% gray
                      </span>
                    </div>
                    <Slider.Root
                      className="relative flex h-4 w-full touch-none items-center select-none"
                      value={[seaLevelNorm]}
                      min={0}
                      max={0.95}
                      step={0.01}
                      onValueChange={(vals) => {
                        const next = vals[0];
                        if (next !== undefined) setSeaLevelNorm(next);
                      }}
                    >
                      <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
                        <Slider.Range className="absolute h-full rounded-full bg-sky-500" />
                      </Slider.Track>
                      <Slider.Thumb
                        aria-label="Sea-level threshold"
                        className="block h-3.5 w-3.5 rounded-full border border-sky-300 bg-slate-950 shadow focus:outline-none"
                      />
                    </Slider.Root>
                  </div>

                  <label className="flex cursor-pointer items-center gap-2 rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2 text-[11px] text-slate-300">
                    <input
                      type="checkbox"
                      data-testid="auto-bathymetry-checkbox"
                      checked={autoBathymetry}
                      onChange={(e) => setAutoBathymetry(e.target.checked)}
                      className="h-3.5 w-3.5 rounded accent-sky-500"
                    />
                    <span>
                      <strong className="font-medium text-slate-200">Auto-Bathymetry:</strong>{" "}
                      synthesize continental shelves & abyssal relief from coastlines
                    </span>
                  </label>
                </Tabs.Content>

                <Tabs.Content value="blank" className="flex flex-col gap-3">
                  <div>
                    <label className="mb-1 block text-[11px] text-slate-400">
                      Initial Seabed Depth (m)
                    </label>
                    <input
                      type="number"
                      value={blankDepthM}
                      max={-50}
                      min={-8000}
                      step={250}
                      onChange={(e) => setBlankDepthM(Number(e.target.value) || -2500)}
                      className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                    />
                  </div>
                  <p className="rounded-lg border border-slate-800 bg-slate-950/60 p-3 text-[11px] text-slate-400">
                    Starts with a uniform abyssal ocean canvas ready to sculpt continents, mountain
                    chains, and archipelagos from scratch with brushes{" "}
                    <kbd className="rounded bg-slate-800 px-1 font-mono text-[10px]">1</kbd>–
                    <kbd className="rounded bg-slate-800 px-1 font-mono text-[10px]">6</kbd>.
                  </p>
                </Tabs.Content>
              </div>
            </Tabs.Root>
          </div>

          {/* Right Column: Project, Grid & Planetary Settings */}
          <div className="flex flex-col gap-3.5 bg-slate-950/40 p-4 text-xs">
            <div>
              <label className="mb-1 block text-[11px] font-medium text-slate-400">
                Project Name
              </label>
              <input
                type="text"
                data-testid="project-name-input"
                value={projectName}
                onChange={(e) => {
                  setProjectName(e.target.value);
                  setNameTouched(true);
                }}
                className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-slate-100 focus:border-sky-500 focus:outline-none"
              />
            </div>

            <div>
              <div className="mb-1.5 text-[11px] font-medium text-slate-400">
                Edit Grid Resolution
              </div>
              <div className="grid grid-cols-1 gap-1.5">
                {RESOLUTIONS.map((r, idx) => (
                  <button
                    key={r.label}
                    type="button"
                    data-testid={`res-btn-${r.width}`}
                    onClick={() => setResIdx(idx)}
                    className={`flex items-center justify-between rounded-lg border px-2.5 py-1.5 text-left transition ${
                      resIdx === idx
                        ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                        : "border-slate-800 bg-slate-950/70 text-slate-300 hover:border-slate-700"
                    }`}
                  >
                    <span className="font-mono text-[11px] font-semibold">{r.label}</span>
                    <span className="text-[10px] text-slate-400">{r.hint}</span>
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div className="mb-1.5 text-[11px] font-medium text-slate-400">
                Simulation Grid Resolution
              </div>
              <div className="grid grid-cols-2 gap-1.5">
                {SIM_GRID_PRESETS.map((s, idx) => (
                  <button
                    key={s.id}
                    type="button"
                    data-testid={`new-sim-res-${s.width}`}
                    onClick={() => setSimIdx(idx)}
                    className={`flex flex-col items-start rounded-lg border px-2 py-1.5 text-left transition ${
                      simIdx === idx
                        ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                        : "border-slate-800 bg-slate-950/70 text-slate-300 hover:border-slate-700"
                    }`}
                  >
                    <span className="font-mono text-[10px] font-semibold">
                      {s.width}×{s.height}
                    </span>
                    <span className="text-[9px] text-slate-400">{s.hint}</span>
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div className="mb-1.5 flex items-center gap-1 text-[11px] font-medium text-slate-400">
                <Sparkles className="h-3 w-3 text-sky-400" />
                <span>Planetary Climate Preset</span>
              </div>
              <div className="grid grid-cols-2 gap-1.5">
                {CLIMATE_PRESETS.map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    data-testid={`climate-preset-${preset.id}`}
                    onClick={() => setClimatePresetId(preset.id)}
                    className={`flex flex-col items-start rounded-lg border px-2 py-1.5 text-left transition ${
                      climatePresetId === preset.id
                        ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                        : "border-slate-800 bg-slate-950/70 text-slate-300 hover:border-slate-700"
                    }`}
                  >
                    <span className="text-[11px] font-medium">{preset.label}</span>
                    <span className="text-[9px] text-slate-400">{preset.desc}</span>
                  </button>
                ))}
              </div>
            </div>

            {tab !== "blank" && (
              <label className="mt-auto flex cursor-pointer items-center gap-2 rounded-lg border border-slate-800 bg-slate-950/60 px-2.5 py-2 text-[11px] text-slate-300">
                <input
                  type="checkbox"
                  data-testid="auto-simulate-checkbox"
                  checked={autoSimulate}
                  onChange={(e) => setAutoSimulate(e.target.checked)}
                  className="h-3.5 w-3.5 rounded accent-sky-500"
                />
                <span>Run climate simulation right after creation</span>
              </label>
            )}
          </div>
        </div>

        {localError && (
          <div className="mx-5 mt-3 rounded-md border border-rose-800 bg-rose-950/80 px-3 py-1.5 text-[11px] text-rose-200">
            {localError}
          </div>
        )}

        {/* Footer */}
        <div className="flex items-center justify-between gap-2 border-t border-slate-800 bg-slate-950/60 px-5 py-3">
          <button
            type="button"
            data-testid="open-project-from-modal-btn"
            onClick={() => {
              onClose();
              onOpenProject();
            }}
            className="inline-flex items-center gap-1.5 rounded-md border border-slate-700 bg-slate-800/80 px-3 py-1.5 text-xs font-medium text-slate-200 hover:bg-slate-800"
          >
            <FolderOpen className="h-3.5 w-3.5 text-sky-400" />
            <span>Open .aether…</span>
          </button>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-md border border-slate-700 px-3 py-1.5 text-xs font-medium text-slate-300 hover:bg-slate-800"
            >
              Cancel
            </button>
            <button
              type="button"
              data-testid="create-world-submit-btn"
              disabled={busy}
              onClick={() => void handleSubmit()}
              className="rounded-md bg-sky-500 px-4 py-1.5 text-xs font-semibold text-slate-950 hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {busy ? "Creating..." : tab === "import" ? "Import & Create" : "Create Project"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
