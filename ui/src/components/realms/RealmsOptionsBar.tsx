import type { RealmsEditor } from "../../hooks/useRealmsEditor";
import { cssRgb } from "../../lib/colorscales";
import { realmRgb } from "../../lib/politicalMap";
import type { PoliticalGuide, RealmsPick } from "../../lib/realmSelection";
import { toolHint } from "../../lib/realmTools";
import { PutDownToolButton } from "../ui/PutDownToolButton";

interface RealmsOptionsBarProps {
  editor: RealmsEditor;
  guide: PoliticalGuide | null;
  selection: RealmsPick | null;
  disabled: boolean;
  onDone: () => void;
}

/** Persistent bar while editing realms: active tool context and exit back to Browse mode. */
export function RealmsOptionsBar({
  editor,
  guide,
  selection,
  disabled,
  onDone,
}: RealmsOptionsBarProps) {
  const { tool } = editor;
  const targetRealm =
    tool === "hand_over" && selection?.kind === "realm" ? guide?.realms.get(selection.id) : undefined;
  return (
    <div
      data-testid="realms-options-bar"
      className="pointer-events-auto flex max-w-full items-center gap-2 rounded-md border border-line-strong/80 bg-panel/92 px-2.5 py-1.5 text-xs shadow-atlas backdrop-blur-md"
    >
      <span className="shrink-0 rounded-xs bg-brass-soft px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-brass uppercase">
        Editing realms
      </span>
      <span className="h-4 w-px shrink-0 bg-line" aria-hidden="true" />
      {targetRealm && (
        <span
          aria-hidden="true"
          style={{ backgroundColor: cssRgb(realmRgb(targetRealm)) }}
          className="inline-block h-2.5 w-2.5 shrink-0 rounded-[2px] border border-line-strong"
        />
      )}
      <span role="status" data-testid="realm-tool-hint" className="truncate text-ink-muted">
        {tool === "select" ? "Click to select, or pick a tool" : toolHint(guide, tool, selection)}
      </span>
      {tool !== "select" && <PutDownToolButton onClick={editor.putDown} />}
      <span className="h-4 w-px shrink-0 bg-line" aria-hidden="true" />
      <button
        type="button"
        data-testid="realms-done-editing"
        disabled={disabled}
        onClick={onDone}
        className="shrink-0 rounded-sm bg-ink px-2.5 py-1 text-[11px] font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50"
      >
        Done
      </button>
    </div>
  );
}
