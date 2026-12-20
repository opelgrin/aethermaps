import * as Slider from "@radix-ui/react-slider";
import { X } from "lucide-react";

import type { BrushKind, BrushLock } from "../bridge";
import { BRUSH_TOOL_ORDER } from "../lib/hotkeys";
import type { BrushFalloff, BrushSettings } from "../lib/hotkeys";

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

export function BrushOptionsBar({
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
        <span className="rounded bg-amber-500/15 px-1 py-0.5 text-[10px] font-medium text-amber-300">
          2.3
        </span>
      </div>

      <div className="h-3.5 w-px bg-slate-800" />

      {/* Radius Slider */}
      <div className="flex items-center gap-1.5">
        <span className="text-[11px] text-slate-400">Size</span>
        <Slider.Root
          className="relative flex h-4 w-16 touch-none items-center select-none"
          value={[settings.radiusKm]}
          min={40}
          max={1800}
          step={20}
          onValueChange={(vals) => {
            const next = vals[0];
            if (next !== undefined) onChange({ ...settings, radiusKm: next });
          }}
        >
          <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
            <Slider.Range className="absolute h-full rounded-full bg-sky-500" />
          </Slider.Track>
          <Slider.Thumb
            aria-label="Brush radius"
            className="block h-3 w-3 rounded-full border border-sky-300 bg-slate-950 shadow"
          />
        </Slider.Root>
        <span className="w-11 font-mono text-[11px] text-slate-200">{settings.radiusKm}km</span>
      </div>

      {/* Strength Slider */}
      <div className="flex items-center gap-1.5">
        <span className="text-[11px] text-slate-400">Str</span>
        <Slider.Root
          className="relative flex h-4 w-14 touch-none items-center select-none"
          value={[settings.strength]}
          min={0.05}
          max={1.0}
          step={0.05}
          onValueChange={(vals) => {
            const next = vals[0];
            if (next !== undefined) onChange({ ...settings, strength: next });
          }}
        >
          <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
            <Slider.Range className="absolute h-full rounded-full bg-sky-500" />
          </Slider.Track>
          <Slider.Thumb
            aria-label="Brush strength"
            className="block h-3 w-3 rounded-full border border-sky-300 bg-slate-950 shadow"
          />
        </Slider.Root>
        <span className="w-7 font-mono text-[11px] text-slate-200">
          {Math.round(settings.strength * 100)}%
        </span>
      </div>

      {brushKind === "set_altitude" && (
        <div className="flex items-center gap-2">
          <span className="text-[11px] text-slate-400">Target</span>
          <Slider.Root
            className="relative flex h-4 w-20 touch-none items-center select-none"
            value={[settings.targetElevationM]}
            min={-4000}
            max={6000}
            step={100}
            onValueChange={(vals) => {
              const next = vals[0];
              if (next !== undefined) onChange({ ...settings, targetElevationM: next });
            }}
          >
            <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
              <Slider.Range className="absolute h-full rounded-full bg-amber-400" />
            </Slider.Track>
            <Slider.Thumb
              aria-label="Target altitude"
              className="block h-3 w-3 rounded-full border border-amber-300 bg-slate-950 shadow"
            />
          </Slider.Root>
          <span className="w-14 font-mono text-[11px] text-amber-200">
            {settings.targetElevationM} m
          </span>
        </div>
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
}
