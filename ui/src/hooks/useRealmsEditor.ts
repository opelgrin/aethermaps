import { useCallback, useState } from "react";

import type { RealmEdit, RealmsMeta } from "../bridge";
import type { LatLon } from "../lib/globe";
import type { RealmTool } from "../lib/hotkeys";
import { provinceAt } from "../lib/politicalMap";
import type { PoliticalGuide, RealmsPick } from "../lib/realmSelection";
import { MOVES_LAND, pickForTool } from "../lib/realmTools";

interface UseRealmsEditorArgs {
  active: boolean;
  saved: RealmsMeta | null;
  guide: PoliticalGuide | null;
  selection: RealmsPick | null;
  select: (pick: RealmsPick | null) => void;
  /** Whether land can move between cities: the simulation is up to date. */
  canMoveLand: boolean;
  busy: boolean;
  /** Applies a change; resolves with whether the map has it now. */
  onEdit: (edit: RealmEdit) => Promise<boolean>;
  onShowToast: (message: string) => void;
}

/** Tools and changes of the user on a finished political map. */
export function useRealmsEditor(args: UseRealmsEditorArgs) {
  const { active, saved, guide, selection, select, canMoveLand, busy, onEdit, onShowToast } = args;
  const [held, setHeld] = useState<RealmTool>("select");
  const canUseTool = useCallback(
    (tool: RealmTool) => tool === "select" || (saved !== null && (canMoveLand || !MOVES_LAND[tool])),
    [canMoveLand, saved],
  );
  const tool = active && canUseTool(held) ? held : "select";
  const putDown = useCallback(() => setHeld("select"), []);

  /** Takes up a tool, or puts it down if it is already in hand. */
  const toggleTool = useCallback(
    (next: RealmTool) => {
      if (next === tool || next === "select") return putDown();
      if (!canUseTool(next)) {
        if (saved) onShowToast("Run Simulate first: this moves land between cities");
        return;
      }
      if (guide) select(pickForTool(guide, next, selection));
      setHeld(next);
    },
    [canUseTool, guide, onShowToast, putDown, saved, select, selection, tool],
  );

  /** Applies a change and selects what it leaves the user with, if that is something else. */
  const edit = useCallback(
    async (change: RealmEdit, next?: RealmsPick | null): Promise<boolean> => {
      if (busy) return false;
      const isDone = await onEdit(change);
      if (isDone && next !== undefined) select(next);
      return isDone;
    },
    [busy, onEdit, select],
  );

  const handOver = useCallback(
    (province: number) => {
      const land = guide?.provinces.get(province);
      if (!guide || !land) return;
      if (selection?.kind !== "realm") {
        if (land.realm === null) onShowToast("Nobody rules this land. Click a realm first");
        else select({ kind: "realm", id: land.realm });
        return;
      }
      const receiver = guide.realms.get(selection.id);
      const isOwn = land.realm === selection.id;
      if (isOwn && receiver?.capital === land.capital) {
        onShowToast(`${receiver.name} is governed from here. Choose another capital first`);
        return;
      }
      void edit({ kind: "assign_province", id: province, realm: isOwn ? null : selection.id });
    },
    [edit, guide, onShowToast, select, selection],
  );

  /** Uses the tool in hand on a place of the map; `false` if there is none. */
  const applyToolAt = useCallback(
    ({ lat, lon }: LatLon, city: number | null): boolean => {
      if (tool === "select" || !guide || !saved) return false;
      const place = { lat_deg: lat, lon_deg: lon };
      const province = provinceAt(guide.map, { lat, lon });
      if (tool === "add") {
        void edit({ kind: "add_city", ...place }, { kind: "city", id: saved.next_ids.city });
      } else if (tool === "move") {
        if (city !== null) select({ kind: "city", id: city });
        else if (selection?.kind === "city") {
          void edit({ kind: "move_city", id: selection.id, ...place }).then((isDone) => {
            if (isDone) putDown();
          });
        }
      } else if (province === null) {
        onShowToast("No province lies there");
      } else if (tool === "hand_over") {
        handOver(province);
      } else if (selection?.kind !== "province") {
        select({ kind: "province", id: province });
      } else if (province !== selection.id) {
        void edit({ kind: "merge_provinces", from: province, into: selection.id });
      }
      return true;
    },
    [edit, guide, handOver, onShowToast, putDown, saved, select, selection, tool],
  );

  return {
    tool,
    toggleTool,
    putDown,
    canUseTool,
    canMoveLand,
    edit,
    applyToolAt,
    /** Ids that the next city, province, and realm get. */
    nextIds: saved?.next_ids,
  };
}

export type RealmsEditor = ReturnType<typeof useRealmsEditor>;
