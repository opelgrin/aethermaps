import { useMemo, useState } from "react";
import * as Tabs from "@radix-ui/react-tabs";
import { FolderOpen, Globe, ImageUp, Mountain, Sparkles, Waves, X } from "lucide-react";

import {
  DEFAULT_PLANET_PARAMS,
  ERROR_CODES,
  errorText,
  hasErrorCode,
  PLANET_PARAM_BOUNDS,
  SIM_GRID_PRESETS,
} from "../bridge";
import type {
  HeightmapImportConfig,
  LayerRaster,
  LayoutPreview,
  LayoutPreviewRequest,
  NewWorldSpec,
  PlanetParams,
  TerrainPreviewRequest,
  WorldBuildProgress,
} from "../bridge";
import { BuildProgressFooter } from "./new-world/BuildProgressFooter";
import {
  HEIGHTMAP_MAX_M,
  HEIGHTMAP_MIN_M,
  initialHeightmapImportForm,
} from "./new-world/heightmapImport";
import { HeightmapImportPanel } from "./new-world/HeightmapImportPanel";
import { INITIAL_PROCEDURAL_FORM, terrainForArchetype } from "./new-world/procedural";
import { ProceduralPanel } from "./new-world/ProceduralPanel";
import { ProceduralPreview } from "./new-world/ProceduralPreview";
import { parseSeed, randomSeed, SEED_ERROR } from "./new-world/seed";
import { TectonicPanel } from "./new-world/TectonicPanel";
import { TectonicPreview } from "./new-world/TectonicPreview";
import { INITIAL_TECTONIC_FORM, tectonicParamsOf } from "./new-world/tectonics";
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

export interface NewProjectOptions {
  autoSimulate: boolean;
}

/** Heightmap import also carries the climate preset & sim grid (not part of the import config). */
export interface ImportProjectOptions extends NewProjectOptions {
  simGrid: { width: number; height: number };
  params: PlanetParams;
}

type NewWorldTab = "procedural" | "tectonic" | "import" | "blank";

/** Defaults and accepted limits of the blank ocean depth field, in metres. */
const BLANK_DEPTH_M = { initial: -2500, min: -9500, max: -1 };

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
  onCancelBuild: () => Promise<boolean>;
  onPreviewTerrain: (req: TerrainPreviewRequest) => Promise<LayerRaster>;
  onPreviewLayout: (req: LayoutPreviewRequest) => Promise<LayoutPreview>;
  onCreateWorld: (spec: NewWorldSpec, options: NewProjectOptions) => Promise<boolean>;
  onImportHeightmap: (
    pngBytes: ArrayBuffer,
    cfg: HeightmapImportConfig,
    options: ImportProjectOptions,
  ) => Promise<boolean>;
}

const RESOLUTIONS: readonly { width: number; height: number; label: string; hint: string }[] = [
  { width: 1024, height: 512, label: "1024 × 512", hint: "Fast editing (~2 MB)" },
  { width: 2048, height: 1024, label: "2048 × 1024", hint: "Detailed (~8 MB)" },
  { width: 4096, height: 2048, label: "4096 × 2048", hint: "Ultra (~33 MB)" },
];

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

const SECTION_HEADING =
  "mb-1 text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase";

export function NewWorldModal({
  open,
  busy,
  initialTab = "tectonic",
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

  const [projectName, setProjectName] = useState(() => defaultProjectName(initialTab));
  const [nameTouched, setNameTouched] = useState(false);
  const [proceduralForm, setProceduralForm] = useState(INITIAL_PROCEDURAL_FORM);
  const [tectonicForm, setTectonicForm] = useState(INITIAL_TECTONIC_FORM);
  const [importForm, setImportForm] = useState(() => initialHeightmapImportForm(unitSystem));
  const [blankDepthText, setBlankDepthText] = useState(() =>
    formatElevationInput(BLANK_DEPTH_M.initial, unitSystem),
  );
  const [localError, setLocalError] = useState<string | null>(null);

  const tectonicParams = useMemo(() => tectonicParamsOf(tectonicForm), [tectonicForm]);
  const selectedClimate = useMemo(
    () => CLIMATE_PRESETS.find((p) => p.id === climatePresetId) ?? CLIMATE_PRESETS[0],
    [climatePresetId],
  );
  const initialParams = selectedClimate?.params ?? DEFAULT_PLANET_PARAMS;

  if (!open) return null;

  const selectedRes = RESOLUTIONS[resIdx] ?? RESOLUTIONS[0];
  const width = selectedRes?.width ?? 1024;
  const height = selectedRes?.height ?? 512;

  const selectedSim = SIM_GRID_PRESETS[simIdx] ?? SIM_GRID_PRESETS[0];
  const simGrid = {
    width: selectedSim?.width ?? 180,
    height: selectedSim?.height ?? 90,
  };

  const handleTabChange = (next: NewWorldTab) => {
    setTab(next);
    if (!nameTouched) {
      setProjectName(defaultProjectName(next, importForm.pngFilename));
    }
  };

  const handleFilenameSelected = (filename: string) => {
    const base = filename.replace(/\.png$/i, "");
    if (base.length > 0 && !nameTouched) {
      setProjectName(base);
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
      let replaced = false;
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
        replaced = await onCreateWorld(
          { ...common, mode: "blank_ocean", depth_m: blankDepthM, seed: randomSeed() },
          options,
        );
      } else if (tab === "tectonic") {
        if (!tectonicParams) {
          setLocalError(SEED_ERROR);
          return;
        }
        replaced = await onCreateWorld(
          { ...common, mode: "tectonic", tectonics: tectonicParams },
          options,
        );
      } else if (tab === "procedural") {
        const seed = parseSeed(proceduralForm.seedText);
        if (seed === null) {
          setLocalError(SEED_ERROR);
          return;
        }
        replaced = await onCreateWorld(
          {
            ...common,
            ...terrainForArchetype(
              proceduralForm.archetype,
              seed,
              proceduralForm.custom,
              resolvedName,
            ),
          },
          options,
        );
      } else {
        if (!importForm.pngBytes) {
          setLocalError("Choose an 8-bit or 16-bit PNG heightmap file first.");
          return;
        }
        const minElevM = parseElevationInput(
          importForm.minElevText,
          unitSystem,
          Object.values(HEIGHTMAP_MIN_M),
        );
        const maxElevM = parseElevationInput(
          importForm.maxElevText,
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
        replaced = await onImportHeightmap(
          importForm.pngBytes,
          {
            name: resolvedName,
            target_width: width,
            target_height: height,
            min_elevation_m: minElevM,
            max_elevation_m: maxElevM,
            sea_level_norm: importForm.seaLevelNorm,
            auto_bathymetry: importForm.autoBathymetry,
          },
          { ...options, simGrid, params: initialParams },
        );
      }
      if (replaced) {
        closeDialog();
      }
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
          disabled={busy}
          onClick={onClose}
          className="rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink disabled:cursor-not-allowed disabled:opacity-50"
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
                value="tectonic"
                data-testid="new-world-tab-tectonic"
                className="inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-sm px-2.5 py-1.5 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
              >
                <Globe className="h-3.5 w-3.5" />
                <span>Plate Tectonics</span>
              </Tabs.Trigger>
              <Tabs.Trigger
                value="procedural"
                data-testid="new-world-tab-procedural"
                className="inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-sm px-2.5 py-1.5 font-medium text-ink-muted transition data-[state=active]:bg-panel-raised data-[state=active]:text-ink data-[state=active]:shadow-xs"
              >
                <Mountain className="h-3.5 w-3.5" />
                <span>Procedural</span>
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
              <Tabs.Content value="procedural">
                <ProceduralPanel form={proceduralForm} onChange={setProceduralForm} />
              </Tabs.Content>

              <Tabs.Content value="tectonic">
                <TectonicPanel form={tectonicForm} onChange={setTectonicForm} />
              </Tabs.Content>

              <Tabs.Content value="import">
                <HeightmapImportPanel
                  form={importForm}
                  onChange={setImportForm}
                  onFilenameSelected={handleFilenameSelected}
                  onError={setLocalError}
                />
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
                  . Or open{" "}
                  <strong className="font-medium text-ink">Edit Plates</strong>{" "}
                  <kbd className="rounded-xs border border-line bg-panel-raised px-1 font-mono text-[10px] text-ink">
                    T
                  </kbd>{" "}
                  to lay out plates and continents, and build the terrain from them.
                </p>
              </Tabs.Content>
            </div>
          </Tabs.Root>
        </div>

        {/* Right Column: Live Preview, Project, Grid & Planetary Settings */}
        <div className="flex flex-col gap-2 bg-sunken/40 p-3 text-xs">
          {tab === "procedural" && (
            <ProceduralPreview
              form={proceduralForm}
              seaLevelOffsetM={initialParams.sea_level_offset_m}
              onPreviewTerrain={onPreviewTerrain}
            />
          )}

          {tab === "tectonic" && (
            <TectonicPreview
              params={tectonicParams}
              seaLevelOffsetM={initialParams.sea_level_offset_m}
              onPreviewLayout={onPreviewLayout}
            />
          )}

          <div>
            <label className={`block ${SECTION_HEADING}`}>Project Name</label>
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
            <div className={`mb-1.5 ${SECTION_HEADING}`}>Edit Grid Resolution</div>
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
            <div className={SECTION_HEADING}>Simulation Grid Resolution</div>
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
            <div className={`flex items-center gap-1 ${SECTION_HEADING}`}>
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
            disabled={busy}
            onClick={() => {
              onClose();
              onOpenProject();
            }}
            className="inline-flex items-center gap-1.5 rounded-sm border border-line-strong bg-panel-raised px-3 py-1.5 text-xs font-medium text-ink transition hover:bg-hover disabled:cursor-not-allowed disabled:opacity-50"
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
                  disabled={busy}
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
