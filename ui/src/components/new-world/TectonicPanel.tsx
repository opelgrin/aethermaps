import { RotateCcw } from "lucide-react";

import { TECTONIC_BOUNDS } from "../../bridge";
import type { TectonicArchetype, TectonicControls } from "../../bridge";
import { StudioSlider } from "../ui/StudioSlider";
import { labelRuggedness, labelShelfWidth } from "./labels";
import { SeedField } from "./SeedField";
import { applyArchetype, ARCHETYPE_INFO, labelActivity } from "./tectonics";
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
        <div className="mb-1.5 flex items-center gap-1.5">
          <span className={HEADING}>Stage of Plate Motion</span>
          <span className="rounded-xs border border-brass-line bg-brass-soft px-1 text-[9px] text-brass">
            Beta
          </span>
        </div>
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

      <SeedField
        id="tectonic-seed"
        text={form.seedText}
        onChange={(seedText) => onChange({ ...form, seedText })}
      />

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
