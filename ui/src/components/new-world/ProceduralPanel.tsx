import { useState } from "react";
import { ChevronDown, ChevronUp, RotateCcw, SlidersHorizontal } from "lucide-react";

import { CUSTOM_TERRAIN_BOUNDS, DEFAULT_CUSTOM_TERRAIN_PARAMS } from "../../bridge";
import type { CustomTerrainParams } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { formatElevation } from "../../lib/units";
import { StudioSlider } from "../ui/StudioSlider";
import { labelRuggedness, labelShelfWidth } from "./labels";
import type { ProceduralArchetype, ProceduralForm } from "./procedural";
import { SeedField } from "../ui/SeedField";

const ARCHETYPES: readonly {
  id: Exclude<ProceduralArchetype, "custom">;
  label: string;
  desc: string;
}[] = [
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

interface ProceduralPanelProps {
  form: ProceduralForm;
  onChange: (next: ProceduralForm) => void;
}

export function ProceduralPanel({ form, onChange }: ProceduralPanelProps) {
  const unitSystem = useUnitSystem();
  const [showMoreCustom, setShowMoreCustom] = useState(false);

  const updateCustomParam = <K extends keyof CustomTerrainParams>(
    key: K,
    value: CustomTerrainParams[K],
  ) => {
    onChange({ ...form, custom: { ...form.custom, [key]: value } });
  };

  return (
    <div className="flex flex-col gap-2">
      <div>
        <div className="mb-1.5 text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase">
          Landform Archetype
        </div>
        <div className="grid grid-cols-2 gap-1.5">
          {ARCHETYPES.map((a) => (
            <button
              key={a.id}
              type="button"
              aria-pressed={form.archetype === a.id}
              data-testid={`archetype-${a.id}`}
              onClick={() => onChange({ ...form, archetype: a.id })}
              className={`flex flex-col items-start rounded-sm border px-2.5 py-1.5 text-left transition ${
                form.archetype === a.id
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
            aria-pressed={form.archetype === "custom"}
            data-testid="archetype-custom"
            onClick={() => onChange({ ...form, archetype: "custom" })}
            className={`col-span-2 flex items-center justify-between rounded-sm border px-2.5 py-1.5 text-left transition ${
              form.archetype === "custom"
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

      <SeedField
        id="procedural-seed"
        text={form.seedText}
        onChange={(seedText) => onChange({ ...form, seedText })}
      />

      {form.archetype === "custom" && (
        <div
          data-testid="custom-terrain-panel"
          className="flex flex-col gap-2 rounded-sm border border-line bg-sunken/60 p-2.5"
        >
          <div className="flex flex-wrap items-center justify-between gap-1.5">
            <div className="flex flex-wrap gap-1">
              {CUSTOM_TERRAIN_PRESETS.map((preset) => {
                const active = Object.entries(preset.params).every(
                  ([key, value]) =>
                    Math.abs(value - form.custom[key as keyof CustomTerrainParams]) < 1e-4,
                );
                return (
                  <button
                    key={preset.id}
                    type="button"
                    data-testid={`custom-preset-${preset.id}`}
                    onClick={() => onChange({ ...form, custom: preset.params })}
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
              onClick={() => onChange({ ...form, custom: DEFAULT_CUSTOM_TERRAIN_PARAMS })}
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
                value={form.custom.ocean_fraction}
                {...CUSTOM_TERRAIN_BOUNDS.ocean_fraction}
                valueText={`${Math.round(form.custom.ocean_fraction * 100)}% ocean`}
                onChange={(v) => updateCustomParam("ocean_fraction", v)}
              />
            </div>
            <StudioSlider
              label="Landmass Layout"
              value={form.custom.fragmentation}
              {...CUSTOM_TERRAIN_BOUNDS.fragmentation}
              valueText={labelFragmentation(form.custom.fragmentation)}
              onChange={(v) => updateCustomParam("fragmentation", v)}
            />
            <StudioSlider
              label="Coastline Ruggedness"
              value={form.custom.coastline_ruggedness}
              {...CUSTOM_TERRAIN_BOUNDS.coastline_ruggedness}
              valueText={labelRuggedness(form.custom.coastline_ruggedness)}
              onChange={(v) => updateCustomParam("coastline_ruggedness", v)}
            />
            <StudioSlider
              label="Peak Relief"
              value={form.custom.mountain_height_m}
              {...CUSTOM_TERRAIN_BOUNDS.mountain_height_m}
              valueText={formatElevation(form.custom.mountain_height_m, unitSystem, {
                grouped: true,
              })}
              onChange={(v) => updateCustomParam("mountain_height_m", v)}
            />
            <StudioSlider
              label="Mountain Coverage"
              value={form.custom.mountain_coverage}
              {...CUSTOM_TERRAIN_BOUNDS.mountain_coverage}
              valueText={labelMountainCoverage(form.custom.mountain_coverage)}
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
                  value={form.custom.latitude_bias}
                  {...CUSTOM_TERRAIN_BOUNDS.latitude_bias}
                  valueText={labelLatitudeBias(form.custom.latitude_bias)}
                  onChange={(v) => updateCustomParam("latitude_bias", v)}
                />
                <StudioSlider
                  label="Continental Shelf"
                  value={form.custom.shelf_width}
                  {...CUSTOM_TERRAIN_BOUNDS.shelf_width}
                  valueText={labelShelfWidth(form.custom.shelf_width)}
                  onChange={(v) => updateCustomParam("shelf_width", v)}
                />
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
