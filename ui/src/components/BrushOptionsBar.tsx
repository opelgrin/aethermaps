import { memo } from "react";

import type { BrushKind, BrushLock, ErosionBrushMode } from "../bridge";
import { BRUSH_RADIUS_KM, BRUSH_TOOL_ORDER } from "../lib/hotkeys";
import type { BrushFalloff, BrushSettings } from "../lib/hotkeys";
import { useUnitSystem } from "../hooks/useUnitSystem";
import { formatDistanceKm, formatElevation } from "../lib/units";
import { PutDownToolButton } from "./ui/PutDownToolButton";
import { StudioSlider } from "./ui/StudioSlider";

interface BrushOptionsBarProps {
  brushKind: BrushKind;
  settings: BrushSettings;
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

/**
 * Settings of the brush in hand. Where the bar has little room, which its container decides, it gets
 * more compact and at last wraps, so that every control stays in sight.
 */
export const BrushOptionsBar = memo(function BrushOptionsBar({
  brushKind,
  settings,
  onChange,
  onExitBrush,
}: BrushOptionsBarProps) {
  const unitSystem = useUnitSystem();
  const meta = BRUSH_TOOL_ORDER.find((b) => b.kind === brushKind);

  return (
    <div
      data-testid="brush-options-bar"
      aria-label={meta?.label}
      role="group"
      className="pointer-events-auto flex max-w-full items-start gap-1.5 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-xs whitespace-nowrap shadow-atlas backdrop-blur-md"
    >
      <div className="flex min-h-5.5 min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1.5 @4xl:gap-x-2">
        <div className="hidden items-center gap-2 text-[11px] font-semibold tracking-[0.06em] text-brass uppercase @4xl:flex">
          <span>{meta?.shortLabel ?? brushKind}</span>
          <div className="h-3.5 w-px bg-line" />
        </div>

        <StudioSlider
          label="Width"
          layout="inline"
          value={2 * settings.radiusKm}
          min={2 * BRUSH_RADIUS_KM.min}
          max={2 * BRUSH_RADIUS_KM.max}
          step={40}
          valueText={formatDistanceKm(2 * settings.radiusKm, unitSystem)}
          trackWidthClass="w-10 @4xl:w-16"
          valueWidthClass="w-11"
          onChange={(widthKm) => onChange({ ...settings, radiusKm: widthKm / 2 })}
        />

        <StudioSlider
          label="Str"
          layout="inline"
          value={settings.strength}
          min={0.05}
          max={1.0}
          step={0.05}
          valueText={`${Math.round(settings.strength * 100)}%`}
          trackWidthClass="w-10 @4xl:w-14"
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
            trackWidthClass="w-12 @4xl:w-20"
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
                className={`rounded-xs px-1 py-0.5 @4xl:px-1.5 font-medium transition ${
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
              className={`rounded-xs px-1 py-0.5 @4xl:px-1.5 font-medium transition ${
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
              className={`rounded-xs px-1 py-0.5 @4xl:px-1.5 font-medium transition ${
                settings.lock === opt.value
                  ? "bg-verdigris-soft text-verdigris"
                  : "text-ink-muted hover:text-ink"
              }`}
            >
              {opt.label}
            </button>
          ))}
        </div>
      </div>
      <PutDownToolButton onClick={onExitBrush} />
    </div>
  );
});
