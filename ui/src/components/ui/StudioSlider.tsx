import * as Slider from "@radix-ui/react-slider";

interface StudioSliderProps {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  valueText?: string;
  unit?: string;
  accent?: "brass" | "verdigris";
  layout?: "stacked" | "inline";
  trackWidthClass?: string;
  valueWidthClass?: string;
  disabled?: boolean;
  onChange: (value: number) => void;
}

export function StudioSlider({
  label,
  value,
  min,
  max,
  step,
  valueText,
  unit = "",
  accent = "brass",
  layout = "stacked",
  trackWidthClass = "w-full",
  valueWidthClass = "",
  disabled = false,
  onChange,
}: StudioSliderProps) {
  const formatted =
    valueText ?? `${value.toFixed(step < 0.1 ? 2 : step < 1 ? 1 : 0)}${unit}`;
  const rangeBg = accent === "verdigris" ? "bg-verdigris" : "bg-brass";
  const thumbBorder =
    accent === "verdigris"
      ? "border-verdigris focus:ring-verdigris/40"
      : "border-brass focus:ring-brass/40";
  const textColor = accent === "verdigris" ? "text-verdigris" : "text-brass";

  const sliderControl = (
    <Slider.Root
      className={`relative flex h-4 touch-none items-center select-none data-[disabled]:opacity-50 ${trackWidthClass}`}
      value={[value]}
      min={min}
      max={max}
      step={step}
      disabled={disabled}
      onValueChange={(vals) => {
        const next = vals[0];
        if (next !== undefined) {
          onChange(next);
        }
      }}
    >
      <Slider.Track className="relative h-[3px] grow rounded-full bg-line-strong/70">
        <Slider.Range className={`absolute h-full rounded-full ${rangeBg}`} />
      </Slider.Track>
      <Slider.Thumb
        aria-label={label}
        className={`block ${
          layout === "inline" ? "h-3 w-3" : "h-3.5 w-3.5"
        } rounded-full border-2 bg-panel-raised shadow-xs transition-transform hover:scale-110 focus:ring-2 focus:outline-none ${thumbBorder}`}
      />
    </Slider.Root>
  );

  if (layout === "inline") {
    return (
      <div className="flex items-center gap-1.5">
        <span className="text-[11px] text-ink-muted">{label}</span>
        {sliderControl}
        <span className={`font-mono text-[11px] text-ink ${valueWidthClass}`}>
          {formatted}
        </span>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between text-xs">
        <span className="text-ink-muted">{label}</span>
        <span className={`font-mono text-[11px] ${textColor}`}>{formatted}</span>
      </div>
      {sliderControl}
    </div>
  );
}
