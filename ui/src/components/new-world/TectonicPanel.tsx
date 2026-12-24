import { Dices, RotateCcw } from "lucide-react";

import { TECTONIC_BOUNDS } from "../../bridge";
import type { TectonicArchetype, TectonicControls } from "../../bridge";
import { StudioSlider } from "../ui/StudioSlider";
import { labelRuggedness, labelShelfWidth } from "./labels";
import { applyArchetype, ARCHETYPE_INFO, labelActivity, parseSeed, randomSeed } from "./tectonics";
import type { TectonicForm } from "./tectonics";

interface TectonicPanelProps {
  form: TectonicForm;
  onChange: (form: TectonicForm) => void;
}

const HEADING = "text-[10px] font-semibold tracking-[0.1em] text-ink-subtle uppercase";

export function TectonicPanel({ form, onChange }: TectonicPanelProps) {
  const { params } = form;
  const selectArchetype = (archetype: TectonicArchetype) =>
    onChange({ ...form, archetype, params: applyArchetype(archetype, params) });
  const slider = (
    key: keyof typeof TECTONIC_BOUNDS,
    label: string,
    valueText: string,
    disabled = false,
  ) => (
    <StudioSlider
      label={label}
      value={params[key]}
      {...TECTONIC_BOUNDS[key]}
      valueText={valueText}
      disabled={disabled}
      onChange={(value) => onChange({ ...form, params: { ...params, [key]: value } })}
    />
  );
  const original = applyArchetype(form.archetype, params);
  const adjusted = (Object.keys(TECTONIC_BOUNDS) as (keyof TectonicControls)[]).some(
    (key) => Math.abs(original[key] - params[key]) > 1e-4,
  );

  return (
    <div className="flex flex-col gap-3">
      <div>
        <div className={`mb-1.5 ${HEADING}`}>Stage of Plate Motion</div>
        <div className="grid grid-cols-2 gap-1.5">
          {ARCHETYPE_INFO.map(({ id, label, desc }) => (
            <button
              key={id}
              type="button"
              aria-pressed={form.archetype === id}
              data-testid={`tectonic-archetype-${id}`}
              onClick={() => selectArchetype(id)}
              className={`flex flex-col items-start rounded-sm border px-2.5 py-1.5 text-left transition ${
                form.archetype === id
                  ? "border-brass-line bg-brass-soft/65 text-ink"
                  : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
              }`}
            >
              <span className="font-medium text-ink">{label}</span>
              <span className="text-[10px] text-ink-muted">{desc}</span>
            </button>
          ))}
        </div>
      </div>

      <div className="grid grid-cols-2 gap-3">
        <SeedField
          label="Layout Seed"
          hint="Plates and continents"
          testId="layout-seed"
          text={form.layoutSeedText}
          onChange={(layoutSeedText) => onChange({ ...form, layoutSeedText })}
        />
        <SeedField
          label="Detail Seed"
          hint="Coasts and terrain detail"
          testId="detail-seed"
          text={form.detailSeedText}
          onChange={(detailSeedText) => onChange({ ...form, detailSeedText })}
        />
      </div>

      <div className="flex flex-col gap-2.5 rounded-sm border border-line bg-sunken/60 p-2.5">
        <div className="flex h-5 items-center justify-between">
          <span className={HEADING}>Adjust</span>
          {adjusted && (
            <button
              type="button"
              data-testid="tectonic-reset"
              onClick={() => selectArchetype(form.archetype)}
              className="inline-flex items-center gap-1 rounded-xs px-1.5 py-0.5 text-[10px] text-ink-subtle transition hover:bg-hover hover:text-ink"
            >
              <RotateCcw className="h-2.5 w-2.5" />
              <span>Reset</span>
            </button>
          )}
        </div>
        <div className="grid grid-cols-1 gap-x-4 gap-y-2.5 sm:grid-cols-2">
          {slider(
            "ocean_fraction",
            "Ocean Coverage",
            `${Math.round(params.ocean_fraction * 100)}% ocean`,
          )}
          {slider("continent_count", "Continents", String(params.continent_count))}
          {slider("tectonic_activity", "Tectonic Activity", labelActivity(params.tectonic_activity))}
          {slider(
            "coastline_detail",
            "Coastline Detail",
            labelRuggedness(params.coastline_detail),
          )}
          {slider("shelf_width", "Continental Shelf", labelShelfWidth(params.shelf_width))}
        </div>
        <div className="grid grid-cols-1 gap-x-4 gap-y-2.5 border-t border-line pt-2.5 sm:grid-cols-2">
          {slider("globe_tilt_deg", "Turn Globe", `${params.globe_tilt_deg}°`)}
          {/* Without a turn there is no direction to choose. */}
          {slider(
            "globe_tilt_lon_deg",
            "Turn Towards",
            formatLongitude(params.globe_tilt_lon_deg),
            params.globe_tilt_deg === 0,
          )}
        </div>
      </div>
    </div>
  );
}

function formatLongitude(deg: number): string {
  if (deg === 0 || Math.abs(deg) === 180) return `${Math.abs(deg)}°`;
  return `${Math.abs(deg)}°${deg < 0 ? "W" : "E"}`;
}

interface SeedFieldProps {
  label: string;
  hint: string;
  testId: string;
  text: string;
  onChange: (text: string) => void;
}

function SeedField({ label, hint, testId, text, onChange }: SeedFieldProps) {
  return (
    <div>
      <label htmlFor={testId} className="mb-1 block text-[11px] text-ink-muted">
        {label} <span className="text-ink-subtle">· {hint}</span>
      </label>
      <div className="flex gap-1.5">
        <input
          id={testId}
          type="text"
          inputMode="numeric"
          data-testid={testId}
          value={text}
          aria-invalid={parseSeed(text) === null}
          onChange={(e) => onChange(e.target.value)}
          className="w-full min-w-0 rounded-sm border border-line-strong bg-sunken px-2.5 py-1.5 font-mono text-ink focus:border-brass focus:outline-none aria-invalid:border-danger"
        />
        <button
          type="button"
          title={`Randomize ${label.toLowerCase()}`}
          aria-label={`Randomize ${label.toLowerCase()}`}
          onClick={() => onChange(String(randomSeed()))}
          className="rounded-sm border border-line-strong bg-panel px-2.5 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <Dices className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
