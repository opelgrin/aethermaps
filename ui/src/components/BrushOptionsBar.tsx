import { memo } from "react";
import { X } from "lucide-react";

import type { BrushKind, BrushLock } from "../bridge";
import { BRUSH_TOOL_ORDER } from "../lib/hotkeys";
import type { BrushFalloff, BrushSettings } from "../lib/hotkeys";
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

export const BrushOptionsBar = memo(function BrushOptionsBar({
  brushKind,
  settings,
  onChange,
  onExitBrush,
}: BrushOptionsBarProps) {
  const meta = BRUSH_TOOL_ORDER.find((b) => b.kind === brushKind);

  return (
    <div
      data-testid="brush-options-bar"
      className="pointer-events-auto flex max-w-full items-center gap-2 overflow-x-auto rounded-xl border border-slate-700/70 bg-slate-950/86 px-2.5 py-1.5 text-xs whitespace-nowrap shadow-2xl backdrop-blur-md"
    >
      <div className="flex items-center gap-1.5 font-semibold text-sky-300">
        <span>{meta?.shortLabel ?? brushKind}</span>
      </div>

      <div className="h-3.5 w-px bg-slate-800" />

      <StudioSlider
        label="Size"
        layout="inline"
        value={settings.radiusKm}
        min={40}
        max={1800}
        step={20}
        valueText={`${settings.radiusKm}km`}
        trackWidthClass="w-16"
        valueWidthClass="w-11"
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
          accent="amber"
          value={settings.targetElevationM}
          min={-4000}
          max={6000}
          step={100}
          valueText={`${settings.targetElevationM} m`}
          trackWidthClass="w-20"
          valueWidthClass="w-14 text-amber-200"
          onChange={(targetElevationM) => onChange({ ...settings, targetElevationM })}
        />
      )}

      {/* Falloff */}
      <div className="flex items-center gap-1 rounded-md border border-slate-800 bg-slate-950/70 p-0.5 text-[11px]">
        {FALLOFF_OPTIONS.map((opt) => (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange({ ...settings, falloff: opt.value })}
            className={`rounded px-1.5 py-0.5 font-medium ${
              settings.falloff === opt.value
                ? "bg-sky-500/20 text-sky-300"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            {opt.label}
          </button>
        ))}
      </div>

      {/* Land/Ocean Lock */}
      <div className="flex items-center gap-1 rounded-md border border-slate-800 bg-slate-950/70 p-0.5 text-[11px]">
        {LOCK_OPTIONS.map((opt) => (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange({ ...settings, lock: opt.value })}
            className={`rounded px-1.5 py-0.5 font-medium ${
              settings.lock === opt.value
                ? "bg-emerald-500/20 text-emerald-300"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            {opt.label}
          </button>
        ))}
      </div>

      <button
        type="button"
        title="Return to Inspect / Hand tool (V)"
        onClick={onExitBrush}
        className="ml-auto rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
});
