import type { RegionRealmsView } from "../../bridge";
import type { RegionalPick } from "../../lib/realmSelection";
import { regionalToolHint, type RegionalTool } from "../../lib/regionalPolitical";
import { PutDownToolButton } from "../ui/PutDownToolButton";

interface RegionRealmsOptionsBarProps {
  tool: RegionalTool;
  selection: RegionalPick | null;
  regionRealms: RegionRealmsView | null;
  disabled: boolean;
  onPutDown: () => void;
  onDone: () => void;
}

/** Persistent top bar while editing regional settlements (mirrors `RealmsOptionsBar`). */
export function RegionRealmsOptionsBar({
  tool,
  selection,
  regionRealms,
  disabled,
  onPutDown,
  onDone,
}: RegionRealmsOptionsBarProps) {
  return (
    <div
      data-testid="region-realms-options-bar"
      className="pointer-events-auto flex max-w-full items-center gap-2 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-xs shadow-atlas backdrop-blur-md"
    >
      <span className="shrink-0 rounded-xs bg-brass-soft px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-brass uppercase">
        Editing settlements
      </span>
      <span className="h-4 w-px shrink-0 bg-line" aria-hidden="true" />
      <span role="status" data-testid="region-realm-tool-hint" className="truncate text-ink-muted">
        {regionalToolHint(tool, selection, regionRealms)}
      </span>
      {tool !== "inspect" && <PutDownToolButton onClick={onPutDown} />}
      <span className="h-4 w-px shrink-0 bg-line" aria-hidden="true" />
      <button
        type="button"
        data-testid="region-realms-done-editing"
        disabled={disabled}
        onClick={onDone}
        className="shrink-0 rounded-sm bg-ink px-2.5 py-1 text-[11px] font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50"
      >
        Done
      </button>
    </div>
  );
}
