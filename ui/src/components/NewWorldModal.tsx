import { useEffect, useMemo, useRef, useState } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import {
  ChevronDown,
  ChevronUp,
  Dices,
  FolderOpen,
  Globe,
  ImageUp,
  Mountain,
  RotateCcw,
  SlidersHorizontal,
  Sparkles,
  Waves,
  X,
} from "lucide-react";

import {
  CUSTOM_TERRAIN_BOUNDS,
  DEFAULT_CUSTOM_TERRAIN_PARAMS,
  DEFAULT_PLANET_PARAMS,
  ERROR_CODES,
  errorText,
  hasErrorCode,
  PLANET_PARAM_BOUNDS,
  rasterAsFloat32,
  SIM_GRID_PRESETS,
} from "../bridge";
import type {
  CustomTerrainParams,
  HeightmapImportConfig,
  LayerRaster,
  LayoutPreview,
  LayoutPreviewRequest,
  NewWorldSpec,
  NewWorldTerrain,
  PlanetParams,
  TerrainPreviewRequest,
  WorldBuildProgress,
} from "../bridge";
import { BuildProgressFooter } from "./new-world/BuildProgressFooter";
import { renderElevationPreview } from "./new-world/elevationPreview";
import type { PreviewStats } from "./new-world/elevationPreview";
import { labelRuggedness, labelShelfWidth } from "./new-world/labels";
import { TectonicPanel } from "./new-world/TectonicPanel";
import { TectonicPreview } from "./new-world/TectonicPreview";
import { INITIAL_TECTONIC_PARAMS, tectonicParamsOf } from "./new-world/tectonics";
import type { TectonicForm } from "./new-world/tectonics";
import { ModalDialog } from "./ui/ModalDialog";
import { useUnitSystem } from "../hooks/useUnitSystem";
import {
  elevationToDisplay,
  elevationUnit,
  formatElevation,
  formatElevationInput,
  formatTempDelta,
  parseElevationInput,
  type UnitSystem,
} from "../lib/units";
import { StudioSlider } from "./ui/StudioSlider";

export interface NewProjectOptions {
  autoSimulate: boolean;
}

/** Heightmap import also carries the climate preset & sim grid (not part of the import config). */
export interface ImportProjectOptions extends NewProjectOptions {
  simGrid: { width: number; height: number };
  params: PlanetParams;
}

type NewWorldTab = "procedural" | "tectonic" | "import" | "blank";

/** Defaults and accepted limits of the elevation form fields, in metres. */
const BLANK_DEPTH_M = { initial: -2500, min: -9500, max: -1 };
const HEIGHTMAP_MIN_M = { initial: -5000, min: -10000, max: -10 };
const HEIGHTMAP_MAX_M = { initial: 6000, min: 10, max: 10000 };

function defaultProjectName(tab: NewWorldTab, pngFilename: string | null = null): string {
  if (tab === "blank") return "Blank Ocean";
  if (tab === "import") return pngFilename ? pngFilename.replace(/\.png$/i, "") : "Imported World";
  return "New Aether World";
}

interface NewWorldModalProps {
  open: boolean;
  busy: boolean;
  initialTab?: NewWorldTab;
  onClose: () => void;
  onOpenProject: () => void;
  /** Progress of the world being created, once the engine has started on it. */
  buildProgress: WorldBuildProgress | null;
  onCancelBuild: () => void;
  onPreviewTerrain?: (req: TerrainPreviewRequest) => Promise<LayerRaster>;
  onPreviewLayout: (req: LayoutPreviewRequest) => Promise<LayoutPreview>;
  onCreateWorld: (spec: NewWorldSpec, options: NewProjectOptions) => Promise<void>;
  onImportHeightmap: (
    pngBytes: ArrayBuffer,
    cfg: HeightmapImportConfig,
    options: ImportProjectOptions,
  ) => Promise<void>;
}

const RESOLUTIONS: readonly { width: number; height: number; label: string; hint: string }[] = [
  { width: 1024, height: 512, label: "1024 × 512", hint: "Default · Fast (~2 MB)" },
  { width: 2048, height: 1024, label: "2048 × 1024", hint: "Detailed (~8 MB)" },
  { width: 4096, height: 2048, label: "4096 × 2048", hint: "Ultra (~33 MB)" },
];

type ProceduralArchetype = "procedural" | "cordillera" | "supercontinent" | "archipelago" | "custom";

const ARCHETYPES: readonly { id: Exclude<ProceduralArchetype, "custom">; label: string; desc: string }[] = [
  { id: "procedural", label: "Procedural Seed", desc: "FBM continents + ridged mountain chains" },
  { id: "cordillera", label: "N–S Cordillera", desc: "Continuous alpine spine & rain shadows" },
  { id: "supercontinent", label: "Supercontinent", desc: "Pangea-like landmass & monsoons" },
  { id: "archipelago", label: "Archipelago", desc: "Equatorial volcanic island chains" },
];

interface CustomTerrainPreset {
  id: string;
  label: string;
  params: CustomTerrainParams;
}

const CUSTOM_TERRAIN_PRESETS: readonly CustomTerrainPreset[] = [
  {
    id: "earth",
    label: "Earth-like",
    params: { ...DEFAULT_CUSTOM_TERRAIN_PARAMS, ocean_fraction: 0.7 },
  },
  {
    id: "pangaea",
    label: "Pangaea",
    params: {
      ocean_fraction: 0.64,
      fragmentation: 0.05,
      coastline_ruggedness: 0.35,
      mountain_height_m: 5800,
      mountain_coverage: 0.4,
      latitude_bias: 0.0,
      shelf_width: 0.35,
    },
  },
  {
    id: "water_world",
    label: "Water World",
    params: {
      ocean_fraction: 0.87,
      fragmentation: 0.88,
      coastline_ruggedness: 0.65,
      mountain_height_m: 4400,
      mountain_coverage: 0.55,
      latitude_bias: 0.35,
      shelf_width: 0.7,
    },
  },
  {
    id: "alpine",
    label: "Alpine",
    params: {
      ocean_fraction: 0.55,
      fragmentation: 0.25,
      coastline_ruggedness: 0.7,
      mountain_height_m: 7600,
      mountain_coverage: 0.85,
      latitude_bias: 0.0,
      shelf_width: 0.2,
    },
  },
  {
    id: "polar_ring",
    label: "Polar Ring",
    params: {
      ocean_fraction: 0.68,
      fragmentation: 0.3,
      coastline_ruggedness: 0.5,
      mountain_height_m: 5000,
      mountain_coverage: 0.45,
      latitude_bias: -0.85,
      shelf_width: 0.55,
    },
  },
];

/** Terrain source for a procedural-tab selection; shared so the preview matches the created world. */
function terrainForArchetype(
  archetype: ProceduralArchetype,
  seed: number,
  custom: CustomTerrainParams,
  name: string,
): NewWorldTerrain {
  if (archetype === "custom") return { mode: "procedural", name, seed, custom };
  if (archetype === "procedural") return { mode: "procedural", name, seed };
  return { mode: "synthetic", preset: archetype, name, seed };
}

function labelFragmentation(v: number): string {
  if (v < 0.18) return "Supercontinent";
  if (v < 0.42) return "Continents";
  if (v < 0.65) return "Broken";
  if (v < 0.84) return "Islands";
  return "Archipelago";
}

function labelMountainCoverage(v: number): string {
  if (v < 0.2) return "Rare ranges";
  if (v < 0.4) return "Sparse";
  if (v < 0.6) return "Balanced";
  if (v < 0.8) return "Mountainous";
  return "Alpine world";
}

function labelLatitudeBias(v: number): string {
  if (v <= -0.6) return "Polar continents";
  if (v <= -0.2) return "High-latitude";
  if (v < 0.2) return "Uniform";
  if (v < 0.6) return "Tropical";
  return "Equatorial belt";
}

interface ClimatePreset {
  id: string;
  label: string;
  params: PlanetParams;
  /** Text shown after the temperature offset. */
  detail: (params: PlanetParams, unitSystem: UnitSystem) => string;
}

function formatClimatePresetDesc(preset: ClimatePreset, unitSystem: UnitSystem): string {
  const offsetC = preset.params.global_temp_offset_c;
  const temp = formatTempDelta(offsetC, unitSystem, {
    decimals: Number.isInteger(offsetC) ? 0 : 1,
    signed: offsetC !== 0,
  });
  return `${temp} · ${preset.detail(preset.params, unitSystem)}`;
}

function seaLevelDetail(params: PlanetParams, unitSystem: UnitSystem): string {
  const sea = formatElevation(params.sea_level_offset_m, unitSystem, { signed: true });
  return `${sea} sea · ${params.moisture_factor.toFixed(2)}× moisture`;
}

const CLIMATE_PRESETS: readonly ClimatePreset[] = [
  {
    id: "earth",
    label: "Earth-like",
    params: DEFAULT_PLANET_PARAMS,
    detail: (p) => `${p.axial_tilt_deg.toFixed(1)}° tilt · ${p.moisture_factor.toFixed(1)}× moisture`,
  },
  {
    id: "ice_age",
    label: "Ice Age",
    params: {
      global_temp_offset_c: -5.0,
      axial_tilt_deg: 22.5,
      sea_level_offset_m: -100.0,
      moisture_factor: 0.85,
    },
    detail: seaLevelDetail,
  },
  {
    id: "greenhouse",
    label: "Greenhouse",
    params: {
      ...DEFAULT_PLANET_PARAMS,
      global_temp_offset_c: 4.5,
      sea_level_offset_m: 65.0,
      moisture_factor: 1.25,
    },
    detail: seaLevelDetail,
  },
  {
    id: "high_tilt",
    label: "High Seasonality",
    params: {
      ...DEFAULT_PLANET_PARAMS,
      axial_tilt_deg: PLANET_PARAM_BOUNDS.axial_tilt_deg.max,
    },
    detail: (p) => `${p.axial_tilt_deg}° axial tilt · extreme summers`,
  },
];

export function NewWorldModal({
  open,
  busy,
  initialTab = "procedural",
  buildProgress,
  onClose: closeDialog,
  onCancelBuild,
  onOpenProject,
  onPreviewTerrain,
  onPreviewLayout,
  onCreateWorld,
  onImportHeightmap,
}: NewWorldModalProps) {
  // Closing mid-way would hide a world that is about to replace the open one.
  const onClose = () => {
    if (!busy) closeDialog();
  };
  const unitSystem = useUnitSystem();
  const elevUnit = elevationUnit(unitSystem);
  const [tab, setTab] = useState<NewWorldTab>(initialTab);
  const [resIdx, setResIdx] = useState(0);
  const [simIdx, setSimIdx] = useState(0);
  const [climatePresetId, setClimatePresetId] = useState<string>("earth");
  const [autoSimulate, setAutoSimulate] = useState(false);

  // Project naming + Procedural state
  const [projectName, setProjectName] = useState(() => defaultProjectName(initialTab));
  const [nameTouched, setNameTouched] = useState(false);
  const [archetype, setArchetype] = useState<ProceduralArchetype>("procedural");
  const [seedText, setSeedText] = useState("42001");
  const [customParams, setCustomParams] = useState<CustomTerrainParams>(
    DEFAULT_CUSTOM_TERRAIN_PARAMS,
  );
  const [showMoreCustom, setShowMoreCustom] = useState(false);

  const [tectonicForm, setTectonicForm] = useState<TectonicForm>({
    archetype: "earth_like",
    params: INITIAL_TECTONIC_PARAMS,
    layoutSeedText: String(INITIAL_TECTONIC_PARAMS.layout_seed),
    detailSeedText: String(INITIAL_TECTONIC_PARAMS.detail_seed),
  });
  const tectonicParams = useMemo(() => tectonicParamsOf(tectonicForm), [tectonicForm]);

  // Procedural live preview state
  const [previewRaster, setPreviewRaster] = useState<LayerRaster | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [previewStats, setPreviewStats] = useState<PreviewStats | null>(null);
  const terrainPreviewCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const previewReqIdRef = useRef(0);

  // Blank ocean state (stored in active display unit)
  const [blankDepthText, setBlankDepthText] = useState(() =>
    formatElevationInput(BLANK_DEPTH_M.initial, unitSystem),
  );

  // PNG Heightmap import state (elevation bounds stored in active display unit)
  const [pngBytes, setPngBytes] = useState<ArrayBuffer | null>(null);
  const [pngFilename, setPngFilename] = useState<string | null>(null);
  const [previewBitmap, setPreviewBitmap] = useState<ImageData | null>(null);
  const [seaLevelNorm, setSeaLevelNorm] = useState(0.45);
  const [minElevText, setMinElevText] = useState(() =>
    formatElevationInput(HEIGHTMAP_MIN_M.initial, unitSystem),
  );
  const [maxElevText, setMaxElevText] = useState(() =>
    formatElevationInput(HEIGHTMAP_MAX_M.initial, unitSystem),
  );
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

  const selectedClimate = useMemo(
    () => CLIMATE_PRESETS.find((p) => p.id === climatePresetId) ?? CLIMATE_PRESETS[0],
    [climatePresetId],
  );
  const initialParams = selectedClimate?.params ?? DEFAULT_PLANET_PARAMS;

  // Fetch debounced low-res preview from Rust whenever procedural parameters or seed change
  useEffect(() => {
    if (!open || tab !== "procedural" || !onPreviewTerrain) return;
    const parsedSeed = Number.parseInt(seedText, 10);
    if (!Number.isFinite(parsedSeed) || parsedSeed < 0) return;

    const reqId = ++previewReqIdRef.current;
    const req: TerrainPreviewRequest = {
      ...terrainForArchetype(archetype, parsedSeed, customParams, "Preview"),
      width: 256,
      height: 128,
    };

    const timer = window.setTimeout(() => {
      setPreviewLoading(true);
      setPreviewError(null);
      void onPreviewTerrain(req)
        .then((raster) => {
          if (previewReqIdRef.current === reqId) {
            setPreviewRaster(raster);
            setPreviewLoading(false);
          }
        })
        .catch((err) => {
          if (previewReqIdRef.current === reqId) {
            setPreviewError(errorText(err));
            setPreviewLoading(false);
          }
        });
    }, 120);

    return () => {
      window.clearTimeout(timer);
    };
  }, [open, tab, archetype, seedText, customParams, onPreviewTerrain]);

  // Paint the live preview canvas (and reflect the selected climate preset's sea-level offset live)
  useEffect(() => {
    const canvas = terrainPreviewCanvasRef.current;
    if (!open || tab !== "procedural" || !canvas || !previewRaster) return;
    const stats = renderElevationPreview(
      canvas,
      rasterAsFloat32(previewRaster.bytes),
      previewRaster.width,
      previewRaster.height,
      initialParams.sea_level_offset_m,
    );
    setPreviewStats(stats);
  }, [open, tab, previewRaster, initialParams.sea_level_offset_m]);

  if (!open) return null;

  const selectedRes = RESOLUTIONS[resIdx] ?? RESOLUTIONS[0];
  const width = selectedRes?.width ?? 1024;
  const height = selectedRes?.height ?? 512;

  const selectedSim = SIM_GRID_PRESETS[simIdx] ?? SIM_GRID_PRESETS[0];
  const simGrid = {
    width: selectedSim?.width ?? 180,
    height: selectedSim?.height ?? 90,
  };

  const updateCustomParam = <K extends keyof CustomTerrainParams>(
    key: K,
    value: CustomTerrainParams[K],
  ) => {
    setCustomParams((prev) => ({ ...prev, [key]: value }));
  };

  const handleTabChange = (next: NewWorldTab) => {
    setTab(next);
    if (!nameTouched) {
      setProjectName(defaultProjectName(next, pngFilename));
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
      setLocalError(errorText(err));
    }
  };

  const handleSubmit = async () => {
    setLocalError(null);
    const options: NewProjectOptions = { autoSimulate: tab !== "blank" && autoSimulate };
    const resolvedName = projectName.trim() || (tab === "blank" ? "Blank Ocean" : "Aether World");
    // Fields shared by every NewWorldSpec variant; the engine applies params & sim grid.
    const common = {
      name: resolvedName,
      width,
      height,
      sim_width: simGrid.width,
      sim_height: simGrid.height,
      params: initialParams,
    };

    try {
      if (tab === "blank") {
        const blankDepthM = parseElevationInput(
          blankDepthText,
          unitSystem,
          Object.values(BLANK_DEPTH_M),
        );
        if (!Number.isFinite(blankDepthM) || blankDepthM >= 0 || blankDepthM < BLANK_DEPTH_M.min) {
          setLocalError(
            `Initial seabed depth must be between ${formatElevation(BLANK_DEPTH_M.min, unitSystem)} and ${formatElevation(BLANK_DEPTH_M.max, unitSystem)}.`,
          );
          return;
        }
        await onCreateWorld({ ...common, mode: "blank_ocean", depth_m: blankDepthM }, options);
      } else if (tab === "tectonic") {
        if (!tectonicParams) {
          setLocalError("Seeds must be non-negative whole numbers.");
          return;
        }
        await onCreateWorld({ ...common, mode: "tectonic", tectonics: tectonicParams }, options);
      } else if (tab === "procedural") {
        const parsedSeed = Number.parseInt(seedText, 10);
        if (!Number.isFinite(parsedSeed) || parsedSeed < 0) {
          setLocalError("Seed must be a non-negative integer.");
          return;
        }
        await onCreateWorld(
          { ...common, ...terrainForArchetype(archetype, parsedSeed, customParams, resolvedName) },
          options,
        );
      } else {
        if (!pngBytes) {
          setLocalError("Choose an 8-bit or 16-bit PNG heightmap file first.");
          return;
        }
        const minElevM = parseElevationInput(
          minElevText,
          unitSystem,
          Object.values(HEIGHTMAP_MIN_M),
        );
        const maxElevM = parseElevationInput(
          maxElevText,
          unitSystem,
          Object.values(HEIGHTMAP_MAX_M),
        );
        if (
          !Number.isFinite(minElevM) ||
          minElevM < HEIGHTMAP_MIN_M.min ||
          minElevM > HEIGHTMAP_MIN_M.max
        ) {
          setLocalError(
            `Min Depth must be between ${formatElevation(HEIGHTMAP_MIN_M.min, unitSystem)} and ${formatElevation(HEIGHTMAP_MIN_M.max, unitSystem)}.`,
          );
          return;
        }
        if (
          !Number.isFinite(maxElevM) ||
          maxElevM < HEIGHTMAP_MAX_M.min ||
          maxElevM > HEIGHTMAP_MAX_M.max
        ) {
          setLocalError(
            `Max Peak must be between ${formatElevation(HEIGHTMAP_MAX_M.min, unitSystem)} and ${formatElevation(HEIGHTMAP_MAX_M.max, unitSystem)}.`,
          );
          return;
        }
        if (minElevM >= maxElevM) {
          setLocalError("Min Depth must be strictly lower than Max Peak.");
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
          { ...options, simGrid, params: initialParams },
        );
      }
      closeDialog();
    } catch (err) {
      // After a cancel the dialog stays open with every setting as it was.
      if (!hasErrorCode(err, ERROR_CODES.cancelled)) {
        setLocalError(errorText(err));
      }
    }
  };

  return (
    <ModalDialog
      open={open}
      onClose={onClose}
      testId="new-world-modal"
      ariaLabel="New Project"
      maxWidthClass="max-w-5xl"
    >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-line bg-panel px-5 py-2.5">
          <div>
            <h2 className="text-sm font-semibold text-ink">New Project</h2>
            <p className="text-[11px] text-ink-muted">
              Configure world terrain source, edit/simulation grids, and initial planetary climate.
            </p>
          </div>
          <button
            type="button"
            aria-label="Close modal"
            onClick={onClose}
            className="rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Two-Column Studio Dialog Body */}
        <div
          inert={busy}
          className={`grid min-h-0 flex-1 grid-cols-1 overflow-y-auto transition-opacity md:grid-cols-[1.2fr_1fr] ${
            busy ? "opacity-60" : ""
          }`}
        >
          {/* Left Column: Terrain Source */}
          <div className="flex flex-col border-b border-line md:border-r md:border-b-0">
            <Tabs.Root
              value={tab}
              onValueChange={(v) => handleTabChange(v as NewWorldTab)}
              className="flex flex-1 flex-col"
            >
              <Tabs.List className="grid grid-cols-[auto_auto_auto_auto] gap-1 border-b border-line bg-sunken/60 px-3.5 py-1.5 text-xs">
                <Tabs.Trigger
                  value="procedural"
                  data-testid="new-world-tab-procedural"
                  className="inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-sm px-2.5 py-1.5 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
                >
                  <Mountain className="h-3.5 w-3.5" />
                  <span>Procedural</span>
                </Tabs.Trigger>
                <Tabs.Trigger
                  value="tectonic"
                  data-testid="new-world-tab-tectonic"
                  className="inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-sm px-2.5 py-1.5 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
                >
                  <Globe className="h-3.5 w-3.5" />
                  <span>Plate Tectonics</span>
                  <span className="rounded-xs border border-brass-line bg-brass-soft px-1 text-[9px] text-brass">
                    Beta
                  </span>
                </Tabs.Trigger>
                <Tabs.Trigger
                  value="import"
                  data-testid="new-world-tab-import"
                  className="inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-sm px-2.5 py-1.5 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
                >
                  <ImageUp className="h-3.5 w-3.5" />
                  <span>Heightmap</span>
                </Tabs.Trigger>
                <Tabs.Trigger
                  value="blank"
                  data-testid="new-world-tab-blank"
                  className="inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-sm px-2.5 py-1.5 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
                >
                  <Waves className="h-3.5 w-3.5" />
                  <span>Blank Ocean</span>
                </Tabs.Trigger>
              </Tabs.List>

              <div className="flex flex-1 flex-col gap-2 p-3 text-xs">
                <Tabs.Content value="procedural" className="flex flex-col gap-2">
                  <div>
                    <div className="mb-1.5 text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase">
                      Landform Archetype
                    </div>
                    <div className="grid grid-cols-2 gap-1.5">
                      {ARCHETYPES.map((a) => (
                        <button
                          key={a.id}
                          type="button"
                          data-testid={`archetype-${a.id}`}
                          onClick={() => setArchetype(a.id)}
                          className={`flex flex-col items-start rounded-sm border px-2.5 py-1.5 text-left transition ${
                            archetype === a.id
                              ? "border-brass-line bg-brass-soft/65 text-ink"
                              : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
                          }`}
                        >
                          <span className="font-medium text-ink">{a.label}</span>
                          <span className="text-[10px] text-ink-muted">{a.desc}</span>
                        </button>
                      ))}
                      <button
                        type="button"
                        data-testid="archetype-custom"
                        onClick={() => setArchetype("custom")}
                        className={`col-span-2 flex items-center justify-between rounded-sm border px-2.5 py-1.5 text-left transition ${
                          archetype === "custom"
                            ? "border-brass-line bg-brass-soft/65 text-ink"
                            : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
                        }`}
                      >
                        <div className="flex items-center gap-2">
                          <SlidersHorizontal className="h-3.5 w-3.5 text-brass" />
                          <div>
                            <div className="font-medium text-ink">Custom Generator</div>
                            <div className="text-[10px] text-ink-muted">
                              Tune ocean coverage, continent layout, coastlines &amp; mountains
                            </div>
                          </div>
                        </div>
                        <span className="rounded-xs border border-line bg-panel-raised px-1.5 py-0.5 font-mono text-[9px] text-ink-muted">
                          7 controls
                        </span>
                      </button>
                    </div>
                  </div>

                  <div>
                    <label className="mb-1 block text-[11px] text-ink-muted">
                      Deterministic Seed
                    </label>
                    <div className="flex gap-1.5">
                      <input
                        type="number"
                        value={seedText}
                        onChange={(e) => setSeedText(e.target.value)}
                        className="w-full rounded-sm border border-line-strong bg-sunken px-2.5 py-1.5 font-mono text-ink focus:border-brass focus:outline-none"
                      />
                      <button
                        type="button"
                        title="Randomize seed"
                        onClick={() => setSeedText(String(Math.floor(Math.random() * 999_999) + 1))}
                        className="rounded-sm border border-line-strong bg-panel px-2.5 text-ink-muted transition hover:bg-hover hover:text-ink"
                      >
                        <Dices className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>

                  {archetype === "custom" && (
                    <div
                      data-testid="custom-terrain-panel"
                      className="flex flex-col gap-2 rounded-sm border border-line bg-sunken/60 p-2.5"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-1.5">
                        <div className="flex flex-wrap gap-1">
                          {CUSTOM_TERRAIN_PRESETS.map((preset) => {
                            const active = Object.entries(preset.params).every(
                              ([key, value]) =>
                                Math.abs(value - customParams[key as keyof CustomTerrainParams]) <
                                1e-4,
                            );
                            return (
                              <button
                                key={preset.id}
                                type="button"
                                data-testid={`custom-preset-${preset.id}`}
                                onClick={() => setCustomParams(preset.params)}
                                className={`rounded-xs border px-2 py-0.5 text-[10px] font-medium transition ${
                                  active
                                    ? "border-brass-line bg-brass-soft text-brass"
                                    : "border-line bg-panel-raised text-ink-muted hover:border-line-strong hover:text-ink"
                                }`}
                              >
                                {preset.label}
                              </button>
                            );
                          })}
                        </div>
                        <button
                          type="button"
                          title="Reset custom parameters to defaults"
                          onClick={() => setCustomParams(DEFAULT_CUSTOM_TERRAIN_PARAMS)}
                          className="inline-flex items-center gap-1 rounded-xs px-1.5 py-0.5 text-[10px] text-ink-subtle transition hover:bg-hover hover:text-ink"
                        >
                          <RotateCcw className="h-2.5 w-2.5" />
                          <span>Reset</span>
                        </button>
                      </div>

                      <div className="grid grid-cols-1 gap-x-4 gap-y-2 sm:grid-cols-2">
                        <div className="sm:col-span-2">
                          <StudioSlider
                            label="Ocean Coverage"
                            value={customParams.ocean_fraction}
                            {...CUSTOM_TERRAIN_BOUNDS.ocean_fraction}
                            valueText={`${Math.round(customParams.ocean_fraction * 100)}% ocean`}
                            onChange={(v) => updateCustomParam("ocean_fraction", v)}
                          />
                        </div>
                        <StudioSlider
                          label="Landmass Layout"
                          value={customParams.fragmentation}
                          {...CUSTOM_TERRAIN_BOUNDS.fragmentation}
                          valueText={labelFragmentation(customParams.fragmentation)}
                          onChange={(v) => updateCustomParam("fragmentation", v)}
                        />
                        <StudioSlider
                          label="Coastline Ruggedness"
                          value={customParams.coastline_ruggedness}
                          {...CUSTOM_TERRAIN_BOUNDS.coastline_ruggedness}
                          valueText={labelRuggedness(customParams.coastline_ruggedness)}
                          onChange={(v) => updateCustomParam("coastline_ruggedness", v)}
                        />
                        <StudioSlider
                          label="Peak Relief"
                          value={customParams.mountain_height_m}
                          {...CUSTOM_TERRAIN_BOUNDS.mountain_height_m}
                          valueText={formatElevation(customParams.mountain_height_m, unitSystem, {
                            grouped: true,
                          })}
                          onChange={(v) => updateCustomParam("mountain_height_m", v)}
                        />
                        <StudioSlider
                          label="Mountain Coverage"
                          value={customParams.mountain_coverage}
                          {...CUSTOM_TERRAIN_BOUNDS.mountain_coverage}
                          valueText={labelMountainCoverage(customParams.mountain_coverage)}
                          onChange={(v) => updateCustomParam("mountain_coverage", v)}
                        />
                      </div>

                      <div className="border-t border-line pt-2">
                        <button
                          type="button"
                          data-testid="custom-more-options-toggle"
                          onClick={() => setShowMoreCustom((prev) => !prev)}
                          className="flex w-full items-center justify-between text-[11px] font-medium text-ink-muted transition hover:text-ink"
                        >
                          <span>More Options (Latitude &amp; Continental Shelves)</span>
                          {showMoreCustom ? (
                            <ChevronUp className="h-3.5 w-3.5" />
                          ) : (
                            <ChevronDown className="h-3.5 w-3.5" />
                          )}
                        </button>
                        {showMoreCustom && (
                          <div className="mt-2 grid grid-cols-1 gap-x-4 gap-y-2 sm:grid-cols-2">
                            <StudioSlider
                              label="Latitude Bias"
                              value={customParams.latitude_bias}
                              {...CUSTOM_TERRAIN_BOUNDS.latitude_bias}
                              valueText={labelLatitudeBias(customParams.latitude_bias)}
                              onChange={(v) => updateCustomParam("latitude_bias", v)}
                            />
                            <StudioSlider
                              label="Continental Shelf"
                              value={customParams.shelf_width}
                              {...CUSTOM_TERRAIN_BOUNDS.shelf_width}
                              valueText={labelShelfWidth(customParams.shelf_width)}
                              onChange={(v) => updateCustomParam("shelf_width", v)}
                            />
                          </div>
                        )}
                      </div>
                    </div>
                  )}
                </Tabs.Content>

                <Tabs.Content value="tectonic">
                  <TectonicPanel form={tectonicForm} onChange={setTectonicForm} />
                </Tabs.Content>

                <Tabs.Content value="import" className="flex flex-col gap-3">
                  <div className="flex items-center justify-between gap-2 rounded-sm border border-dashed border-line-strong bg-sunken/60 px-3 py-2.5">
                    <div className="min-w-0">
                      <div className="font-medium text-ink">
                        {pngFilename ?? "Select 8-bit or 16-bit PNG heightmap"}
                      </div>
                      <div className="text-[10px] text-ink-muted">
                        Equirectangular grayscale; bilinear-resampled with seamless ±180° wrap
                      </div>
                    </div>
                    <label className="shrink-0 cursor-pointer rounded-sm border border-line-strong bg-panel-raised px-3 py-1.5 font-medium text-ink transition hover:bg-hover">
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
                    <div className="overflow-hidden rounded-sm border border-line bg-sunken">
                      <canvas
                        ref={previewCanvasRef}
                        data-testid="heightmap-preview-canvas"
                        className="block aspect-2/1 w-full object-cover"
                      />
                    </div>
                  )}

                  <div className="grid grid-cols-2 gap-2.5">
                    <div>
                      <label className="mb-1 block text-[11px] text-ink-muted">
                        Min Depth ({elevUnit})
                      </label>
                      <input
                        type="number"
                        value={minElevText}
                        onChange={(e) => setMinElevText(e.target.value)}
                        className="w-full rounded-sm border border-line-strong bg-sunken px-2 py-1 font-mono text-ink focus:border-brass focus:outline-none"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] text-ink-muted">
                        Max Peak ({elevUnit})
                      </label>
                      <input
                        type="number"
                        value={maxElevText}
                        onChange={(e) => setMaxElevText(e.target.value)}
                        className="w-full rounded-sm border border-line-strong bg-sunken px-2 py-1 font-mono text-ink focus:border-brass focus:outline-none"
                      />
                    </div>
                  </div>

                  <StudioSlider
                    label="Sea-Level Calibration Threshold"
                    value={seaLevelNorm}
                    min={0}
                    max={0.95}
                    step={0.01}
                    valueText={`${Math.round(seaLevelNorm * 100)}% gray`}
                    onChange={setSeaLevelNorm}
                  />

                  <label className="flex cursor-pointer items-center gap-2 rounded-sm border border-line bg-sunken/60 px-3 py-2 text-[11px] text-ink-muted">
                    <input
                      type="checkbox"
                      data-testid="auto-bathymetry-checkbox"
                      checked={autoBathymetry}
                      onChange={(e) => setAutoBathymetry(e.target.checked)}
                      className="h-3.5 w-3.5 rounded-xs accent-verdigris"
                    />
                    <span>
                      <strong className="font-medium text-ink">Auto-Bathymetry:</strong>{" "}
                      synthesize continental shelves &amp; abyssal relief from coastlines
                    </span>
                  </label>
                </Tabs.Content>

                <Tabs.Content value="blank" className="flex flex-col gap-3">
                  <div>
                    <label className="mb-1 block text-[11px] text-ink-muted">
                      Initial Seabed Depth ({elevUnit})
                    </label>
                    <input
                      type="number"
                      value={blankDepthText}
                      max={Math.floor(elevationToDisplay(-50, unitSystem))}
                      min={formatElevationInput(BLANK_DEPTH_M.min, unitSystem)}
                      step={unitSystem === "imperial" ? 500 : 250}
                      onChange={(e) => setBlankDepthText(e.target.value)}
                      className="w-full rounded-sm border border-line-strong bg-sunken px-2.5 py-1.5 font-mono text-ink focus:border-brass focus:outline-none"
                    />
                  </div>
                  <p className="rounded-sm border border-line bg-sunken/60 p-3 text-[11px] leading-relaxed text-ink-muted">
                    Starts with a uniform abyssal ocean canvas ready to sculpt continents, mountain
                    chains, and archipelagos from scratch with brushes{" "}
                    <kbd className="rounded-xs border border-line bg-panel-raised px-1 font-mono text-[10px] text-ink">
                      1
                    </kbd>
                    –
                    <kbd className="rounded-xs border border-line bg-panel-raised px-1 font-mono text-[10px] text-ink">
                      6
                    </kbd>
                    .
                  </p>
                </Tabs.Content>
              </div>
            </Tabs.Root>
          </div>

          {/* Right Column: Live Preview, Project, Grid & Planetary Settings */}
          <div className="flex flex-col gap-2 bg-sunken/40 p-3 text-xs">
            {/* Live Rust-backed Equirectangular Preview (stays pinned while adjusting sliders) */}
            {tab === "procedural" && onPreviewTerrain && (
              <div className="relative overflow-hidden rounded-sm border border-line bg-sunken">
                <canvas
                  ref={terrainPreviewCanvasRef}
                  data-testid="terrain-preview-canvas"
                  className="block aspect-2/1 max-h-[188px] w-full object-cover"
                />
                <div
                  data-testid="terrain-preview-stats"
                  className="flex items-center justify-between border-t border-line bg-panel px-2.5 py-1 font-mono text-[10px] text-ink-muted"
                >
                  {previewError ? (
                    <span className="truncate text-danger">{previewError}</span>
                  ) : previewStats ? (
                    <span>
                      {Math.round(previewStats.oceanPct)}% ocean ·{" "}
                      {formatElevation(previewStats.minM, unitSystem)} to{" "}
                      {formatElevation(previewStats.maxM, unitSystem, { signed: true })}
                    </span>
                  ) : (
                    <span>Generating preview…</span>
                  )}
                  <span className="text-ink-subtle">
                    {previewLoading ? "Updating…" : "256×128 live preview"}
                  </span>
                </div>
              </div>
            )}

            {tab === "tectonic" && (
              <TectonicPreview
                params={tectonicParams}
                seaLevelOffsetM={initialParams.sea_level_offset_m}
                onPreviewLayout={onPreviewLayout}
              />
            )}

            <div>
              <label className="mb-1 block text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase">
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
                className="w-full rounded-sm border border-line-strong bg-panel-raised px-2.5 py-1.5 text-ink focus:border-brass focus:outline-none"
              />
            </div>

            <div>
              <div className="mb-1.5 text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase">
                Edit Grid Resolution
              </div>
              <div className="grid grid-cols-3 gap-1.5">
                {RESOLUTIONS.map((r, idx) => (
                  <button
                    key={r.label}
                    type="button"
                    data-testid={`res-btn-${r.width}`}
                    onClick={() => setResIdx(idx)}
                    className={`flex flex-col items-start rounded-sm border px-2 py-1.5 text-left transition ${
                      resIdx === idx
                        ? "border-brass-line bg-brass-soft/65 text-ink"
                        : "border-line bg-panel-raised text-ink-muted hover:border-line-strong hover:text-ink"
                    }`}
                  >
                    <span className="font-mono text-[10px] font-semibold text-ink">{r.label}</span>
                    <span className="text-[9px] text-ink-muted">{r.hint}</span>
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div className="mb-1 text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase">
                Simulation Grid Resolution
              </div>
              <div className="grid grid-cols-4 gap-1.5">
                {SIM_GRID_PRESETS.map((s, idx) => (
                  <button
                    key={s.id}
                    type="button"
                    data-testid={`new-sim-res-${s.width}`}
                    onClick={() => setSimIdx(idx)}
                    className={`flex flex-col items-start rounded-sm border px-1.5 py-1 text-left transition ${
                      simIdx === idx
                        ? "border-brass-line bg-brass-soft/65 text-ink"
                        : "border-line bg-panel-raised text-ink-muted hover:border-line-strong hover:text-ink"
                    }`}
                  >
                    <span className="font-mono text-[10px] font-semibold text-ink">
                      {s.width}×{s.height}
                    </span>
                    <span className="truncate text-[9px] text-ink-muted">
                      {s.hint.split(" · ")[0]}
                    </span>
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div className="mb-1 flex items-center gap-1 text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase">
                <Sparkles className="h-3 w-3 text-brass" />
                <span>Planetary Climate Preset</span>
              </div>
              <div className="grid grid-cols-2 gap-1.5">
                {CLIMATE_PRESETS.map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    data-testid={`climate-preset-${preset.id}`}
                    onClick={() => setClimatePresetId(preset.id)}
                    className={`flex flex-col items-start rounded-sm border px-2 py-1 text-left transition ${
                      climatePresetId === preset.id
                        ? "border-brass-line bg-brass-soft/65 text-ink"
                        : "border-line bg-panel-raised text-ink-muted hover:border-line-strong hover:text-ink"
                    }`}
                  >
                    <span className="text-[11px] font-medium text-ink">{preset.label}</span>
                    <span className="text-[9px] text-ink-muted">
                      {formatClimatePresetDesc(preset, unitSystem)}
                    </span>
                  </button>
                ))}
              </div>
            </div>

          </div>
        </div>

        {localError && (
          <div className="mx-5 mt-3 rounded-sm border border-danger-line bg-danger-soft px-3 py-1.5 text-[11px] text-danger">
            {localError}
          </div>
        )}

        {/* Footer */}
        {busy && buildProgress ? (
          <BuildProgressFooter progress={buildProgress} onCancel={onCancelBuild} />
        ) : (
        <div className="flex items-center justify-between gap-2 border-t border-line bg-panel px-5 py-2.5">
          <button
            type="button"
            data-testid="open-project-from-modal-btn"
            onClick={() => {
              onClose();
              onOpenProject();
            }}
            className="inline-flex items-center gap-1.5 rounded-sm border border-line-strong bg-panel-raised px-3 py-1.5 text-xs font-medium text-ink transition hover:bg-hover"
          >
            <FolderOpen className="h-3.5 w-3.5 text-brass" />
            <span>Open .aether…</span>
          </button>

          <div className="flex items-center gap-3">
            {tab !== "blank" && (
              <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-ink-muted hover:text-ink">
                <input
                  type="checkbox"
                  data-testid="auto-simulate-checkbox"
                  checked={autoSimulate}
                  onChange={(e) => setAutoSimulate(e.target.checked)}
                  className="h-3.5 w-3.5 rounded-xs accent-brass"
                />
                <span>Auto-simulate climate</span>
              </label>
            )}
            <button
              type="button"
              disabled={busy}
              onClick={onClose}
              className="rounded-sm border border-line-strong px-3 py-1.5 text-xs font-medium text-ink-muted transition hover:bg-hover hover:text-ink"
            >
              Cancel
            </button>
            <button
              type="button"
              data-testid="create-world-submit-btn"
              disabled={busy}
              onClick={() => void handleSubmit()}
              className="rounded-sm bg-ink px-4 py-1.5 text-xs font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {busy ? "Creating..." : tab === "import" ? "Import & Create" : "Create Project"}
            </button>
          </div>
        </div>
        )}
    </ModalDialog>
  );
}
