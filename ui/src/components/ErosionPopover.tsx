import { memo, useState } from "react";
import { ChevronDown, ChevronRight, CloudRain, LoaderCircle, Play, RefreshCw, X } from "lucide-react";

import { EROSION_PARAM_BOUNDS, EROSION_PRESETS } from "../bridge";
import type {
  ErosionPreset,
  ErosionProgress,
  GlobalErosionConfig,
  GlobalErosionSummary,
} from "../bridge";
import { useUnitSystem } from "../hooks/useUnitSystem";
import { formatElevation } from "../lib/units";
import { GlobalErosionIcon } from "./ui/ErosionIcons";
import { StudioSlider } from "./ui/StudioSlider";

interface ErosionPopoverProps {
  config: GlobalErosionConfig;
  hasSimulation: boolean;
  simStale: boolean;
  simRunning: boolean;
  eroding: boolean;
  progress: ErosionProgress | null;
  lastSummary: GlobalErosionSummary | null;
  onChangeConfig: (next: GlobalErosionConfig) => void;
  onRunErosion: (config: GlobalErosionConfig) => void;
  onResimulate: () => void;
  onClose: () => void;
}

const PRESET_OPTIONS: readonly {
  id: ErosionPreset;
  label: string;
  hint: string;
}[] = [
  { id: "subtle", label: "Subtle", hint: "Light weathering & crisp ridges" },
  { id: "mature", label: "Mature", hint: "Balanced dendritic valleys & fans" },
  { id: "alpine", label: "Alpine", hint: "Deep high-relief mountain canyons" },
  { id: "ancient", label: "Ancient", hint: "Broad basins & aged rounded ranges" },
];

function matchingPreset(cfg: GlobalErosionConfig): ErosionPreset | null {
  for (const opt of PRESET_OPTIONS) {
    const p = EROSION_PRESETS[opt.id];
    if (
      cfg.iterations === p.iterations &&
      Math.abs(cfg.hydraulic_strength - p.hydraulic_strength) < 1e-4 &&
      Math.abs(cfg.thermal_strength - p.thermal_strength) < 1e-4 &&
      Math.abs(cfg.talus_angle_deg - p.talus_angle_deg) < 1e-4 &&
      Math.abs(cfg.deposition_fraction - p.deposition_fraction) < 1e-4 &&
      Math.abs(cfg.uplift_preservation - p.uplift_preservation) < 1e-4
    ) {
      return opt.id;
    }
  }
  return null;
}

export const ErosionPopover = memo(function ErosionPopover({
  config,
  hasSimulation,
  simStale,
  simRunning,
  eroding,
  progress,
  lastSummary,
  onChangeConfig,
  onRunErosion,
  onResimulate,
  onClose,
}: ErosionPopoverProps) {
  const unitSystem = useUnitSystem();
  const [showAdvanced, setShowAdvanced] = useState(false);

  const activePreset = matchingPreset(config);
  const busy = eroding || simRunning;
  const percent = Math.round((progress?.fraction ?? 0) * 100);

  const updateField = <K extends keyof GlobalErosionConfig>(
    key: K,
    value: GlobalErosionConfig[K],
  ) => {
    onChangeConfig({ ...config, [key]: value });
  };

  const applyPreset = (id: ErosionPreset) => {
    const presetCfg = EROSION_PRESETS[id];
    onChangeConfig({
      ...presetCfg,
      protect_ocean: config.protect_ocean,
      wear_coasts: config.wear_coasts,
      use_simulated_weather: config.use_simulated_weather,
      seed: config.seed,
    });
  };

  return (
    <div
      role="dialog"
      aria-label="Global Erosion"
      data-testid="erosion-popover"
      className="pointer-events-auto flex max-h-[calc(100vh-172px)] w-72 flex-col overflow-hidden rounded-md border border-line-strong bg-panel-raised/96 shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center justify-between border-b border-line px-3 py-1.5">
        <div className="flex items-center gap-1.5 text-[10px] font-semibold tracking-[0.14em] text-ink-muted uppercase">
          <GlobalErosionIcon className="h-3.5 w-3.5 text-brass" />
          <span>Global Erosion</span>
        </div>
        <div className="flex items-center gap-1.5">
          <kbd className="rounded-xs border border-line bg-sunken px-1 py-0.5 font-mono text-[9px] text-ink-subtle">
            E
          </kbd>
          <button
            type="button"
            title="Close (Esc / E)"
            onClick={onClose}
            className="rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto p-2.5 text-xs">
        {/* Preset Selector */}
        <section aria-label="Erosion Presets" className="flex flex-col gap-1.5">
          <div className="text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
            Preset
          </div>
          <div className="grid grid-cols-2 gap-1">
            {PRESET_OPTIONS.map((opt) => {
              const selected = activePreset === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  data-testid={`erosion-preset-${opt.id}`}
                  title={opt.hint}
                  disabled={busy}
                  onClick={() => applyPreset(opt.id)}
                  className={`rounded-sm border px-2 py-1 text-left text-[11px] font-medium transition ${
                    selected
                      ? "border-brass-line bg-brass-soft text-brass"
                      : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
                  } disabled:opacity-50`}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </section>

        {/* Core Parameters */}
        <section aria-label="Erosion Parameters" className="flex flex-col gap-2 border-t border-line pt-2">
          <StudioSlider
            label="Iterations"
            value={config.iterations}
            min={EROSION_PARAM_BOUNDS.iterations.min}
            max={EROSION_PARAM_BOUNDS.iterations.max}
            step={EROSION_PARAM_BOUNDS.iterations.step}
            valueText={`${config.iterations}`}
            disabled={busy}
            onChange={(v) => updateField("iterations", Math.round(v))}
          />
          <StudioSlider
            label="Hydraulic"
            value={config.hydraulic_strength}
            min={EROSION_PARAM_BOUNDS.hydraulic_strength.min}
            max={EROSION_PARAM_BOUNDS.hydraulic_strength.max}
            step={EROSION_PARAM_BOUNDS.hydraulic_strength.step}
            valueText={`${Math.round(config.hydraulic_strength * 100)}%`}
            disabled={busy}
            onChange={(v) => updateField("hydraulic_strength", v)}
          />
          <StudioSlider
            label="Thermal"
            value={config.thermal_strength}
            min={EROSION_PARAM_BOUNDS.thermal_strength.min}
            max={EROSION_PARAM_BOUNDS.thermal_strength.max}
            step={EROSION_PARAM_BOUNDS.thermal_strength.step}
            valueText={`${Math.round(config.thermal_strength * 100)}%`}
            disabled={busy}
            onChange={(v) => updateField("thermal_strength", v)}
          />
          <StudioSlider
            label="Talus Angle"
            value={config.talus_angle_deg}
            min={EROSION_PARAM_BOUNDS.talus_angle_deg.min}
            max={EROSION_PARAM_BOUNDS.talus_angle_deg.max}
            step={EROSION_PARAM_BOUNDS.talus_angle_deg.step}
            valueText={`${config.talus_angle_deg.toFixed(1)}°`}
            disabled={busy}
            onChange={(v) => updateField("talus_angle_deg", Number(v.toFixed(1)))}
          />
        </section>

        {/* Collapsible Advanced Controls */}
        <div className="border-t border-line pt-2">
          <button
            type="button"
            onClick={() => setShowAdvanced((v) => !v)}
            className="flex w-full items-center justify-between text-[10px] font-semibold tracking-[0.12em] text-ink-muted uppercase hover:text-ink"
          >
            <span>Alluvial &amp; Relief Tuning</span>
            {showAdvanced ? (
              <ChevronDown className="h-3.5 w-3.5" />
            ) : (
              <ChevronRight className="h-3.5 w-3.5" />
            )}
          </button>
          {showAdvanced && (
            <div className="mt-2.5 flex flex-col gap-2.5">
              <StudioSlider
                label="Deposition"
                accent="verdigris"
                value={config.deposition_fraction}
                min={EROSION_PARAM_BOUNDS.deposition_fraction.min}
                max={EROSION_PARAM_BOUNDS.deposition_fraction.max}
                step={EROSION_PARAM_BOUNDS.deposition_fraction.step}
                valueText={`${Math.round(config.deposition_fraction * 100)}%`}
                disabled={busy}
                onChange={(v) => updateField("deposition_fraction", v)}
              />
              <StudioSlider
                label="Relief Keep"
                accent="verdigris"
                value={config.uplift_preservation}
                min={EROSION_PARAM_BOUNDS.uplift_preservation.min}
                max={EROSION_PARAM_BOUNDS.uplift_preservation.max}
                step={EROSION_PARAM_BOUNDS.uplift_preservation.step}
                valueText={`${Math.round(config.uplift_preservation * 100)}%`}
                disabled={busy}
                onChange={(v) => updateField("uplift_preservation", v)}
              />
            </div>
          )}
        </div>

        {/* Options */}
        <section aria-label="Erosion Options" className="flex flex-col gap-1.5 border-t border-line pt-2.5">
          <label
            className={`flex items-start gap-2 rounded-sm border px-2 py-1.5 text-[11px] transition ${
              hasSimulation && config.use_simulated_weather
                ? "border-verdigris-line bg-verdigris-soft/50 text-ink"
                : "border-line bg-sunken/50 text-ink-muted"
            } ${!hasSimulation ? "opacity-65" : "cursor-pointer"}`}
          >
            <input
              type="checkbox"
              data-testid="erosion-weather-toggle"
              checked={config.use_simulated_weather && hasSimulation}
              disabled={!hasSimulation || busy}
              onChange={(e) => updateField("use_simulated_weather", e.target.checked)}
              className="mt-0.5 accent-verdigris"
            />
            <span className="flex flex-col gap-0.5">
              <span className="flex items-center gap-1 font-medium text-ink">
                <CloudRain className="h-3 w-3 text-verdigris" />
                Use simulated rain and wind
              </span>
              <span className="text-[10px] text-ink-subtle">
                {!hasSimulation
                  ? "Simulate the climate first to use its weather"
                  : simStale
                    ? "Uses the weather of the last climate run"
                    : "Rain drives rivers, wind drives waves"}
              </span>
            </span>
          </label>

          <label className="flex cursor-pointer items-center gap-2 px-1 text-[11px] text-ink-muted hover:text-ink">
            <input
              type="checkbox"
              data-testid="erosion-coasts-toggle"
              checked={config.wear_coasts}
              disabled={busy}
              onChange={(e) => updateField("wear_coasts", e.target.checked)}
              className="accent-brass"
            />
            <span>Let waves wear down coasts</span>
          </label>

          <label className="flex cursor-pointer items-center gap-2 px-1 text-[11px] text-ink-muted hover:text-ink">
            <input
              type="checkbox"
              data-testid="erosion-protect-ocean-toggle"
              checked={config.protect_ocean}
              disabled={busy}
              onChange={(e) => updateField("protect_ocean", e.target.checked)}
              className="accent-brass"
            />
            <span>Protect the sea floor</span>
          </label>
        </section>
      </div>

      {/* Pinned Footer: Progress, Primary Action & Last-Run Summary */}
      <div className="flex shrink-0 flex-col gap-2 border-t border-line bg-panel/60 p-2.5 text-xs">
        {eroding && (
          <div
            data-testid="erosion-progress"
            className="flex flex-col gap-1 rounded-sm border border-line bg-sunken/80 p-2"
          >
            <div className="flex items-center justify-between text-[10px] text-ink-muted">
              <span className="truncate">{progress?.message ?? "Starting erosion…"}</span>
              <span className="font-mono tabular-nums">{percent}%</span>
            </div>
            <div className="h-1 overflow-hidden rounded-full bg-panel">
              <div
                className="h-full rounded-full bg-brass transition-[width] duration-150"
                style={{ width: `${percent}%` }}
              />
            </div>
          </div>
        )}

        <button
          type="button"
          data-testid="run-erosion-btn"
          disabled={busy}
          onClick={() => onRunErosion(config)}
          className="flex w-full items-center justify-center gap-1.5 rounded-sm border border-brass-line bg-brass-soft px-3 py-1.5 text-xs font-semibold text-brass transition hover:bg-brass/20 disabled:cursor-not-allowed disabled:opacity-50"
        >
          {eroding ? (
            <>
              <LoaderCircle className="h-3.5 w-3.5 animate-spin" />
              <span>Eroding Terrain…</span>
            </>
          ) : (
            <>
              <Play className="h-3.5 w-3.5" />
              <span>Apply Global Erosion</span>
            </>
          )}
        </button>

        {lastSummary && !eroding && (
          <div
            data-testid="erosion-summary"
            className="flex flex-col gap-1 rounded-sm border border-line bg-sunken/60 px-2 py-1.5 text-[10px] text-ink-muted"
          >
            <div className="flex items-center justify-between font-mono tabular-nums">
              <span>
                Cut {formatElevation(lastSummary.max_incision_m, unitSystem)} · Dep{" "}
                {formatElevation(lastSummary.max_deposition_m, unitSystem)}
              </span>
              <span className="text-ink-subtle">{Math.round(lastSummary.elapsed_ms)} ms</span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-ink-subtle">
                {lastSummary.used_simulated_weather ? "Simulated weather" : "Uniform weather"} · ⌘Z to undo
              </span>
              {hasSimulation && simStale && (
                <button
                  type="button"
                  data-testid="erosion-resimulate-btn"
                  disabled={busy}
                  onClick={onResimulate}
                  className="inline-flex items-center gap-1 rounded-xs border border-verdigris-line bg-verdigris-soft px-1.5 py-0.5 text-[10px] font-medium text-verdigris transition hover:bg-verdigris/20 disabled:opacity-50"
                >
                  <RefreshCw className="h-2.5 w-2.5" />
                  <span>Re-simulate</span>
                </button>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
});
