import { ProceduralPanel } from "./ProceduralPanel";
import type { ProceduralForm } from "./procedural";
import { TectonicPanel } from "./TectonicPanel";
import type { TectonicForm } from "./tectonics";

/** How the Generate tab makes terrain: from moving plates (the default) or from plain noise. */
export type Generator = "tectonic" | "procedural";

const SWITCH: Record<Generator, { hint: string; action: string; to: Generator }> = {
  tectonic: {
    hint: "Only need a quick or stylised base to sculpt over?",
    action: "Use simple noise",
    to: "procedural",
  },
  procedural: {
    hint: "Simple noise is quick, but its mountains and coasts have no plates behind them.",
    action: "Use plate tectonics",
    to: "tectonic",
  },
};

interface GeneratePanelProps {
  generator: Generator;
  onGeneratorChange: (generator: Generator) => void;
  tectonicForm: TectonicForm;
  onTectonicChange: (form: TectonicForm) => void;
  proceduralForm: ProceduralForm;
  onProceduralChange: (form: ProceduralForm) => void;
}

export function GeneratePanel({
  generator,
  onGeneratorChange,
  tectonicForm,
  onTectonicChange,
  proceduralForm,
  onProceduralChange,
}: GeneratePanelProps) {
  const { hint, action, to } = SWITCH[generator];
  return (
    <div className="flex flex-col gap-3">
      {generator === "tectonic" ? (
        <TectonicPanel form={tectonicForm} onChange={onTectonicChange} />
      ) : (
        <ProceduralPanel form={proceduralForm} onChange={onProceduralChange} />
      )}
      <div className="flex items-center justify-between gap-3 text-[11px] text-ink-muted">
        <span>{hint}</span>
        <button
          type="button"
          data-testid="switch-generator-btn"
          onClick={() => onGeneratorChange(to)}
          className="shrink-0 rounded-xs px-1.5 py-0.5 font-medium text-brass transition hover:bg-hover"
        >
          {action}
        </button>
      </div>
    </div>
  );
}
