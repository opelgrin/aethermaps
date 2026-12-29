import { memo } from "react";
import { X } from "lucide-react";

import type { BrushKind, BrushLock, ErosionBrushMode } from "../bridge";
import { BRUSH_TOOL_ORDER } from "../lib/hotkeys";
import type { BrushFalloff, BrushSettings } from "../lib/hotkeys";
import { useUnitSystem } from "../hooks/useUnitSystem";
import { formatDistanceKm, formatElevation } from "../lib/units";
import type { ViewMode } from "../webgl/types";
import { StudioSlider } from "./ui/StudioSlider";

interface BrushOptionsBarProps {
  brushKind: BrushKind;
  settings: BrushSettings;
  viewMode: ViewMode;
  onChange: (next: BrushSettings) => void;
  onExitBrush: () => void;
}

const FALLOFF_OPTIONS: readonly { value: BrushFalloff; label: string }[] = [
  { value: "smooth", label: "Smooth" },
  { value: "linear", label: "Linear" },
  { value: "sharp", label: "Sharp" },
];

const LOCK_OPTIONS: readonly { value: BrushLock; label: string }[] = [
  { value: "none", label: "All" },
  { value: "land_only", label: "Land" },
  { value: "ocean_only", label: "Ocean" },
];

const EROSION_MODE_OPTIONS: readonly {
  value: ErosionBrushMode;
  label: string;
  title: string;
}[] = [
  { value: "combined", label: "Both", title: "Hydraulic gullies + light thermal weathering" },
  { value: "hydraulic", label: "Water", title: "Hydraulic droplets carving gullies & fans" },
  { value: "thermal", label: "Talus", title: "Thermal talus-angle slope weathering" },
];

export const BrushOptionsBar = memo(function BrushOptionsBar({
  brushKind,
  settings,
  viewMode,
  onChange,
  onExitBrush,
}: BrushOptionsBarProps) {
  const unitSystem = useUnitSystem();
  const meta = BRUSH_TOOL_ORDER.find((b) => b.kind === brushKind);

  return (
    <div
      data-testid="brush-options-bar"
      className="pointer-events-auto flex max-w-full items-center gap-2 overflow-x-auto rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-xs whitespace-nowrap shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-center gap-1.5 text-[11px] font-semibold tracking-[0.06em] text-brass uppercase">
        <span>{meta?.shortLabel ?? brushKind}</span>
      </div>

      <div className="h-3.5 w-px bg-line" />

      <StudioSlider
        label="Size"
        layout="inline"
        value={settings.radiusKm}
        min={40}
        max={1800}
        step={20}
        valueText={formatDistanceKm(settings.radiusKm, unitSystem)}
        trackWidthClass="w-16"
        valueWidthClass="w-12"
        onChange={(radiusKm) => onChange({ ...settings, radiusKm })}
      />

      <StudioSlider
        label="Str"
        layout="inline"
        value={settings.strength}
        min={0.05}
        max={1.0}
        step={0.05}
        valueText={`${Math.round(settings.strength * 100)}%`}
        trackWidthClass="w-14"
        valueWidthClass="w-7"
        onChange={(strength) => onChange({ ...settings, strength })}
      />

      {brushKind === "set_altitude" && (
        <StudioSlider
          label="Target"
          layout="inline"
          accent="verdigris"
          value={settings.targetElevationM}
          min={-4000}
          max={6000}
          step={100}
          valueText={formatElevation(settings.targetElevationM, unitSystem)}
          trackWidthClass="w-20"
          valueWidthClass="w-16 text-verdigris"
          onChange={(targetElevationM) => onChange({ ...settings, targetElevationM })}
        />
      )}

      {brushKind === "erode" && (
        <div
          data-testid="erosion-brush-mode"
          className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5 text-[11px]"
        >
          {EROSION_MODE_OPTIONS.map((opt) => (
            <button
              key={opt.value}
              type="button"
              data-testid={`erosion-mode-${opt.value}`}
              title={opt.title}
              onClick={() => onChange({ ...settings, erosionMode: opt.value })}
              className={`rounded-xs px-1.5 py-0.5 font-medium transition ${
                settings.erosionMode === opt.value
                  ? "bg-verdigris-soft text-verdigris"
                  : "text-ink-muted hover:text-ink"
              }`}
            >
              {opt.label}
            </button>
          ))}
        </div>
      )}

      {/* Falloff */}
      <div className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5 text-[11px]">
        {FALLOFF_OPTIONS.map((opt) => (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange({ ...settings, falloff: opt.value })}
            className={`rounded-xs px-1.5 py-0.5 font-medium transition ${
              settings.falloff === opt.value
                ? "bg-brass-soft text-brass"
                : "text-ink-muted hover:text-ink"
            }`}
          >
            {opt.label}
          </button>
        ))}
      </div>

      {/* Land/Ocean Lock */}
      <div className="flex items-center gap-0.5 rounded-sm border border-line bg-sunken p-0.5 text-[11px]">
        {LOCK_OPTIONS.map((opt) => (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange({ ...settings, lock: opt.value })}
            className={`rounded-xs px-1.5 py-0.5 font-medium transition ${
              settings.lock === opt.value
                ? "bg-verdigris-soft text-verdigris"
                : "text-ink-muted hover:text-ink"
            }`}
          >
            {opt.label}
          </button>
        ))}
      </div>

      {viewMode === "3d" && (
        <span data-testid="globe-turn-hint" className="text-[11px] text-ink-subtle">
          Right-drag or Space to turn
        </span>
      )}

      <button
        type="button"
        title="Return to Inspect / Hand tool (V)"
        onClick={onExitBrush}
        className="ml-auto rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
});
