import { ArrowLeft } from "lucide-react";

import type { City, Realm } from "../../bridge";
import type { RealmsEditor } from "../../hooks/useRealmsEditor";
import {
  cityRoleIn,
  type PoliticalGuide,
  type RealmsPick,
  type RealmsSelection,
} from "../../lib/realmSelection";
import { EditableName } from "./EditableName";
import { LocateButton, PickFacts } from "./PickFacts";
import { CityDot, KeptMark, SubHeading, type SelectPick } from "./PoliticalDetails";
import { RealmColorPopover } from "./RealmColorPopover";
import { SelectionEdits } from "./SelectionEdits";

interface SelectionFactsProps {
  guide: PoliticalGuide;
  selection: RealmsSelection;
  onSelect: SelectPick;
  onLocate?: (pick: RealmsPick) => void;
  editor: RealmsEditor;
  /** While the map is being made or changed. */
  busy: boolean;
}

/** Focused single-view editing card inside the Edit Realms panel (no climate tab). */
export function SelectionFacts({
  guide,
  selection,
  onSelect,
  onLocate,
  editor,
  busy,
}: SelectionFactsProps) {
  const { kind, id } = selection;
  const item = { city: guide.cities, province: guide.provinces, realm: guide.realms }[kind].get(id);
  if (!item) return null;
  return (
    <div
      key={`${kind}/${id}`}
      data-testid="realms-selection"
      data-kind={kind}
      className="flex flex-col gap-2.5"
    >
      <div className="flex flex-col gap-0.5">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            data-testid="realms-back"
            title="Back to realms overview (Esc)"
            aria-label="Back to realms overview"
            onClick={() => onSelect(null)}
            className="shrink-0 rounded-xs p-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
          </button>
          {kind === "realm" ? (
            <RealmColorPopover
              realm={item as Realm}
              disabled={busy}
              onPick={(color) => void editor.edit({ kind: "set_color", realm: id, color })}
            />
          ) : kind === "city" ? (
            <CityDot
              role={cityRoleIn(guide, item as City)}
              isFlooded={(item as City).is_flooded}
            />
          ) : null}
          <EditableName
            name={item.name}
            disabled={busy}
            onRename={(name) => void editor.edit({ kind: `rename_${kind}`, id, name })}
          />
          <KeptMark guide={guide} selection={selection} />
          {onLocate && (
            <span className="ml-auto flex">
              <LocateButton name={item.name} onLocate={() => onLocate(selection)} />
            </span>
          )}
        </div>
        <div className="pl-5">
          <SubHeading selection={selection} guide={guide} onSelect={onSelect} />
        </div>
      </div>

      <PickFacts guide={guide} pick={selection} onSelect={onSelect}>
        <SelectionEdits guide={guide} selection={selection} editor={editor} busy={busy} />
      </PickFacts>
    </div>
  );
}
