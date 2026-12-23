import * as Tabs from "@radix-ui/react-tabs";
import { Monitor, Palette, RotateCcw, Settings, SlidersHorizontal, X } from "lucide-react";
import { useEffect, useRef } from "react";

import type { ThemePreference } from "../lib/theme";
import type { UnitSystem } from "../lib/units";
import { DEFAULT_RENDER_PREFERENCES, type RenderPreferences } from "../lib/renderQuality";
import type { GraphicsInfo } from "./WebGLMapCanvas";

interface PreferencesProps {
  onClose: () => void;
  theme: ThemePreference;
  onTheme: (theme: ThemePreference) => void;
  units: UnitSystem;
  onUnits: (units: UnitSystem) => void;
  showWelcome: boolean;
  onWelcome: (value: boolean) => void;
  rememberWidth: boolean;
  onRememberWidth: (value: boolean) => void;
  resetWidth: () => void;
  rendering: RenderPreferences;
  onRendering: (value: RenderPreferences) => void;
  graphicsInfo: GraphicsInfo | null;
}

const sections = [
  ["General", SlidersHorizontal],
  ["Appearance", Palette],
  ["Rendering", Monitor],
] as const;

function Choices<T extends string>({
  label,
  options,
  value,
  onChange,
}: {
  label: string;
  options: readonly (readonly [T, string])[];
  value: T;
  onChange: (choice: T) => void;
}) {
  return (
    <fieldset>
      <legend className="mb-2 font-semibold">{label}</legend>
      <div
        className={`rounded-md border border-line bg-sunken p-1 ${options.length > 3 ? "grid grid-cols-2 sm:flex" : "flex"}`}
      >
        {options.map(([id, name]) => (
          <label key={id} className="flex-1 cursor-pointer">
            <input
              type="radio"
              name={label}
              className="peer sr-only"
              checked={id === value}
              onChange={() => onChange(id)}
            />
            <span className="block rounded-sm border border-transparent py-2 text-center text-ink-muted hover:text-ink peer-checked:border-brass-line peer-checked:bg-brass-soft peer-checked:text-brass peer-focus-visible:outline">
              {name}
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}

function GraphicsDetails({ info }: { info: GraphicsInfo | null }) {
  if (!info) return <p>Graphics information unavailable.</p>;
  const rows = [
    ["Graphics API", "WebGL 2"],
    ["Display pixel ratio", info.dpr + "×"],
    ["Supersampling", Number(info.supersampling.toFixed(2)) + "×"],
    ["Float filtering", info.floatLinearSupported ? "Hardware" : "Shader fallback"],
    ["Maximum texture size", info.maxTextureSize + " px"],
  ];
  return (
    <details
      className="border-t border-line pt-3"
      onToggle={(event) => {
        if (event.currentTarget.open) event.currentTarget.scrollIntoView({ block: "nearest" });
      }}
    >
      <summary className="cursor-pointer text-ink-muted hover:text-ink">
        <span className="float-right font-mono">
          {info.width} × {info.height} px
        </span>
        Graphics information
      </summary>
      <dl className="mt-2 divide-y divide-line">
        {rows.map(([name, value]) => (
          <div key={name} className="flex flex-wrap justify-between gap-1 py-2">
            <dt className="text-ink-muted">{name}</dt>
            <dd className="font-mono">{value}</dd>
          </div>
        ))}
      </dl>
    </details>
  );
}

const qualityHints = {
  auto: "Chooses a scale up to 2× based on display density, map size and GPU support.",
  performance: "Uses the display’s pixel density, capped at 2×. No extra samples.",
  balanced: "Targets 1.5× on standard displays and preserves higher densities up to 2×.",
  high: "Targets 2× for smoother edges. Uses more GPU memory and power.",
};

function RenderingPanel({ rendering, onRendering, graphicsInfo }: PreferencesProps) {
  return (
    <Tabs.Content
      value="Rendering"
      className="min-w-0 flex-1 space-y-4 overflow-y-auto p-5"
    >
      <Choices
        label="Rendering quality"
        options={[
          ["auto", "Auto"],
          ["performance", "Performance"],
          ["balanced", "Balanced"],
          ["high", "High"],
        ]}
        value={rendering.quality}
        onChange={(quality) => onRendering({ ...rendering, quality })}
      />
      <p className="min-h-8 text-ink-muted">{qualityHints[rendering.quality]}</p>
      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-0.5 accent-brass"
          checked={rendering.adaptive}
          onChange={(e) => onRendering({ ...rendering, adaptive: e.target.checked })}
        />
        <span>
          Adaptive quality
          <span className="mt-1 block text-ink-muted">
            Pause supersampling and simplify Cartographic boundaries during navigation, sculpting and playback.
          </span>
        </span>
      </label>
      <div className="space-y-2 border-t border-line pt-4">
        <Choices
          label="Classification boundaries"
          options={[
            ["scientific", "Scientific"],
            ["cartographic", "Cartographic"],
          ]}
          value={rendering.classification}
          onChange={(classification) => onRendering({ ...rendering, classification })}
        />
        <p className="text-ink-muted">
          {rendering.classification === "scientific"
            ? "Show the original grid cells on biome and Köppen maps."
            : "Smooth biome and Köppen boundaries. The inspector and exports still use the original cells."}
        </p>
      </div>
      <GraphicsDetails info={graphicsInfo} />
    </Tabs.Content>
  );
}

export function PreferencesModal(props: PreferencesProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const node = dialog.current;
    if (!node) return;
    node.showModal();
    return () => node.close();
  }, []);

  function restoreDefaults() {
    props.onTheme("system");
    props.onUnits("metric");
    props.onWelcome(true);
    props.onRememberWidth(true);
    props.resetWidth();
    props.onRendering(DEFAULT_RENDER_PREFERENCES);
  }

  return (
    <dialog
      ref={dialog}
      aria-label="Preferences"
      onCancel={props.onClose}
      className="m-auto w-[min(36rem,94vw)] overflow-hidden rounded-lg border border-line-strong bg-panel-raised text-xs text-ink shadow-atlas backdrop:bg-backdrop/50"
    >
      <header className="flex items-center gap-2 border-b border-line px-5 py-3">
        <Settings size={16} className="text-brass" />
        <h2 className="flex-1 text-sm font-semibold">Preferences</h2>
        <button
          aria-label="Close preferences"
          onClick={props.onClose}
          className="rounded p-1 text-ink-muted hover:bg-hover hover:text-ink"
        >
          <X size={16} />
        </button>
      </header>
      <Tabs.Root
        defaultValue="General"
        orientation="vertical"
        className="flex h-[min(25rem,70vh)] overflow-auto"
      >
        <Tabs.List
          aria-label="Preferences sections"
          className="w-36 shrink-0 border-r border-line bg-sunken/50 p-2 max-sm:w-12"
        >
          {sections.map(([name, Icon]) => (
            <Tabs.Trigger
              key={name}
              value={name}
              aria-label={name}
              title={name}
              className="mb-1 flex w-full items-center gap-2 rounded px-2 py-2 text-ink-muted hover:bg-hover data-[state=active]:bg-brass-soft data-[state=active]:text-brass"
            >
              <Icon size={15} />
              <span className="max-sm:hidden">{name}</span>
            </Tabs.Trigger>
          ))}
        </Tabs.List>
        <Tabs.Content value="General" className="flex-1 space-y-4 p-5">
          <Choices
            label="Measurement units"
            options={[
              ["metric", "Metric"],
              ["imperial", "Imperial"],
            ]}
            value={props.units}
            onChange={props.onUnits}
          />
          <p className="text-ink-muted">
            {props.units === "metric"
              ? "°C, metres, millimetres and kilometres"
              : "°F, feet, inches and miles"}
          </p>
          <label className="flex items-center gap-2 border-t border-line pt-4">
            <input
              type="checkbox"
              className="accent-brass"
              checked={props.showWelcome}
              onChange={(e) => props.onWelcome(e.target.checked)}
            />
            Show welcome screen on startup
          </label>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              className="accent-brass"
              checked={props.rememberWidth}
              onChange={(e) => props.onRememberWidth(e.target.checked)}
            />
            Remember panel width
          </label>
        </Tabs.Content>
        <Tabs.Content value="Appearance" className="flex-1 p-5">
          <Choices
            label="Theme"
            options={[
              ["system", "System"],
              ["light", "Light"],
              ["dark", "Dark"],
            ]}
            value={props.theme}
            onChange={props.onTheme}
          />
          <p className="mt-3 text-ink-muted">
            System follows your device’s light or dark appearance.
          </p>
        </Tabs.Content>
        <RenderingPanel {...props} />
      </Tabs.Root>
      <footer className="flex items-center justify-between border-t border-line px-5 py-3">
        <button
          onClick={restoreDefaults}
          className="flex items-center gap-2 text-ink-muted hover:text-ink"
        >
          <RotateCcw size={13} /> Restore defaults
        </button>
        <button
          onClick={props.onClose}
          className="rounded border border-brass-line bg-brass-soft px-5 py-1.5 font-semibold text-brass hover:bg-hover"
        >
          Done
        </button>
      </footer>
    </dialog>
  );
}
