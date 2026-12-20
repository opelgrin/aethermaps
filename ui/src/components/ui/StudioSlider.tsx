import * as Slider from "@radix-ui/react-slider";

interface StudioSliderProps {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  valueText?: string;
  unit?: string;
  accent?: "sky" | "amber";
  layout?: "stacked" | "inline";
  trackWidthClass?: string;
  valueWidthClass?: string;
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
  accent = "sky",
  layout = "stacked",
  trackWidthClass = "w-full",
  valueWidthClass = "",
  onChange,
}: StudioSliderProps) {
  const formatted =
    valueText ?? `${value.toFixed(step < 0.1 ? 2 : step < 1 ? 1 : 0)}${unit}`;
  const rangeBg = accent === "amber" ? "bg-amber-400" : "bg-sky-500";
  const thumbBorder =
    accent === "amber"
      ? "border-amber-300 focus:ring-amber-400"
      : "border-sky-300 focus:ring-sky-400";
  const textColor = accent === "amber" ? "text-amber-200" : "text-sky-300";

  const sliderControl = (
    <Slider.Root
      className={`relative flex h-4 touch-none items-center select-none ${trackWidthClass}`}
      value={[value]}
      min={min}
      max={max}
      step={step}
      onValueChange={(vals) => {
        const next = vals[0];
        if (next !== undefined) {
          onChange(next);
        }
      }}
    >
      <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
        <Slider.Range className={`absolute h-full rounded-full ${rangeBg}`} />
      </Slider.Track>
      <Slider.Thumb
        aria-label={label}
        className={`block ${
          layout === "inline" ? "h-3 w-3" : "h-3.5 w-3.5"
        } rounded-full border bg-slate-950 shadow focus:ring-2 focus:outline-none ${thumbBorder}`}
      />
    </Slider.Root>
  );

  if (layout === "inline") {
    return (
      <div className="flex items-center gap-1.5">
        <span className="text-[11px] text-slate-400">{label}</span>
        {sliderControl}
        <span className={`font-mono text-[11px] text-slate-200 ${valueWidthClass}`}>
          {formatted}
        </span>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between text-xs">
        <span className="text-slate-300">{label}</span>
        <span className={`font-mono text-[11px] ${textColor}`}>{formatted}</span>
      </div>
      {sliderControl}
    </div>
  );
}
