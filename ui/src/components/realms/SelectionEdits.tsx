import { useId, useState, type ReactNode } from "react";
import { Combine, Flag, Lock, LockOpen, Move, Trash2 } from "lucide-react";

import type { City, Province, Realm } from "../../bridge";
import type { RealmsEditor } from "../../hooks/useRealmsEditor";
import type { PoliticalGuide, RealmsPick } from "../../lib/realmSelection";
import { offices, realmsByNearness, rulesOver } from "../../lib/realmTools";
import { shortcutLabel } from "../../lib/shortcuts";
import { FIELD } from "../ui/controlStyles";

const NOBODY = "none";

interface EditsProps<T> {
  item: T;
  guide: PoliticalGuide;
  editor: RealmsEditor;
  busy: boolean;
}

function EditButton({
  testId,
  title,
  isPressed,
  disabled,
  isDanger = false,
  className = "",
  onClick,
  children,
}: {
  testId: string;
  title?: string;
  isPressed?: boolean;
  disabled: boolean;
  isDanger?: boolean;
  className?: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      title={title}
      aria-pressed={isPressed}
      disabled={disabled}
      onClick={onClick}
      className={`inline-flex items-center justify-center gap-1 rounded-sm border px-2 py-1 text-[11px] font-medium transition disabled:cursor-not-allowed disabled:opacity-50 ${
        isPressed
          ? "border-brass-line bg-brass-soft text-brass"
          : isDanger
            ? "border-danger/35 bg-panel-raised text-danger hover:bg-danger/10"
            : "border-line-strong bg-panel-raised text-ink hover:bg-hover"
      } ${className}`}
    >
      {children}
    </button>
  );
}

function KeyCap({ children }: { children: string }) {
  return (
    <kbd className="ml-auto rounded-xs border border-line bg-sunken px-1 py-px font-mono text-[9px] text-ink-subtle">
      {children}
    </kbd>
  );
}

/** Chooses a realm, with those nearby first. */
function RealmSelect({
  testId,
  label,
  noneLabel,
  value,
  near,
  far,
  disabled,
  onChange,
}: {
  testId: string;
  label: string;
  noneLabel: string;
  value: number | null;
  near: readonly Realm[];
  far: readonly Realm[];
  disabled: boolean;
  onChange: (realm: number | null) => void;
}) {
  const id = useId();
  const options = (realms: readonly Realm[]) =>
    realms.map((realm) => (
      <option key={realm.id} value={realm.id}>
        {realm.name}
      </option>
    ));
  return (
    <div className="grid grid-cols-[68px_minmax(0,1fr)] items-center gap-2">
      <label htmlFor={id} className="text-[11px] text-ink-subtle">
        {label}
      </label>
      <select
        id={id}
        data-testid={testId}
        value={value ?? NOBODY}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value === NOBODY ? null : Number(e.target.value))}
        className={`${FIELD} py-1 text-[11px]`}
      >
        <option value={NOBODY}>{noneLabel}</option>
        {near.length > 0 && <optgroup label="Neighbours">{options(near)}</optgroup>}
        {far.length > 0 && <optgroup label="Farther away">{options(far)}</optgroup>}
      </select>
    </div>
  );
}

function CityEdits({ item: city, guide, editor, busy }: EditsProps<City>) {
  const { isSeat, isCapital } = offices(guide, city);
  const realm = guide.provinces.get(city.province)?.realm ?? null;
  const { edit, canMoveLand, tool, toggleTool } = editor;
  const nextIds = editor.nextIds;
  const cannotMove = busy || !canMoveLand;
  const hasPromote = !isSeat || (realm !== null && !isCapital) || !isCapital;
  return (
    <div className="flex flex-col gap-2">
      {hasPromote && (
        <div className="grid grid-cols-2 gap-1.5">
          {!isSeat && (
            <EditButton
              testId="realms-make-seat"
              title="Govern this province from here"
              disabled={busy}
              onClick={() => void edit({ kind: "set_province_capital", city: city.id })}
            >
              Make seat
            </EditButton>
          )}
          {realm !== null && !isCapital && (
            <EditButton
              testId="realms-make-capital"
              title="Govern the realm from here"
              disabled={busy}
              onClick={() => void edit({ kind: "set_realm_capital", city: city.id })}
            >
              Make capital
            </EditButton>
          )}
          {!isSeat && (
            <EditButton
              testId="realms-split-province"
              title="Give this city a province of its own"
              disabled={cannotMove}
              onClick={() =>
                void edit(
                  { kind: "split_province", city: city.id },
                  nextIds && { kind: "province", id: nextIds.province },
                )
              }
            >
              New province
            </EditButton>
          )}
          {!isCapital && (
            <EditButton
              testId="realms-found-realm"
              title="Make this city the capital of a new realm"
              disabled={isSeat ? busy : cannotMove}
              onClick={() =>
                void edit(
                  { kind: "create_realm", city: city.id },
                  nextIds && { kind: "realm", id: nextIds.realm },
                )
              }
            >
              Found realm
            </EditButton>
          )}
        </div>
      )}
      <div className={`flex items-center gap-1.5 ${hasPromote ? "border-t border-line/70 pt-2" : ""}`}>
        <EditButton
          testId="realms-move-city"
          title="Click its new place on the map (M)"
          isPressed={tool === "move"}
          disabled={cannotMove}
          className="flex-1 justify-start"
          onClick={() => toggleTool("move")}
        >
          <Move aria-hidden="true" className="h-3 w-3 shrink-0" />
          Move on map
          <KeyCap>M</KeyCap>
        </EditButton>
        <EditButton
          testId="realms-remove-city"
          title="Remove this city"
          isDanger
          disabled={cannotMove}
          onClick={() =>
            void edit(
              { kind: "remove_city", id: city.id },
              { kind: "province", id: city.province },
            )
          }
        >
          <Trash2 aria-hidden="true" className="h-3 w-3 shrink-0" />
          Remove
        </EditButton>
      </div>
    </div>
  );
}

function ProvinceEdits({ item: province, guide, editor, busy }: EditsProps<Province>) {
  const { near, far } = realmsByNearness(guide, [province.id]);
  const own = near.concat(far).filter((realm) => realm.id === province.realm);
  const isOther = (realm: Realm) => realm.id !== province.realm;
  return (
    <div className="flex flex-col gap-2">
      <RealmSelect
        testId="realms-assign"
        label="Belongs to"
        noneLabel="Unclaimed"
        value={province.realm}
        near={[...own, ...near.filter(isOther)]}
        far={far.filter(isOther)}
        disabled={busy}
        onChange={(realm) => void editor.edit({ kind: "assign_province", id: province.id, realm })}
      />
      <EditButton
        testId="realms-join-provinces"
        title="Click other provinces on the map to join them to this one (J)"
        isPressed={editor.tool === "join"}
        disabled={busy || !editor.canMoveLand}
        className="w-full justify-start"
        onClick={() => editor.toggleTool("join")}
      >
        <Combine aria-hidden="true" className="h-3 w-3 shrink-0" />
        Join provinces
        <KeyCap>J</KeyCap>
      </EditButton>
    </div>
  );
}

function RealmEdits({ item: realm, guide, editor, busy }: EditsProps<Realm>) {
  const [confirmDissolve, setConfirmDissolve] = useState(false);
  const isLocked = guide.map.kept.locked.includes(realm.id);
  const provinces = guide.provincesOf(realm.id).map(({ id }) => id);
  const { near, far } = realmsByNearness(guide, provinces);
  // A vassal cannot rule over its own overlord.
  const canRule = ({ id }: Realm) => !rulesOver(guide, realm.id, id);
  return (
    <div className="flex flex-col gap-2">
      <RealmSelect
        testId="realms-overlord"
        label="Vassal of"
        noneLabel="Independent"
        value={realm.overlord}
        near={near.filter(canRule)}
        far={far.filter(canRule)}
        disabled={busy}
        onChange={(overlord) =>
          void editor.edit({ kind: "set_overlord", realm: realm.id, overlord })
        }
      />
      <div className="flex items-center gap-1.5">
        <EditButton
          testId="realms-lock"
          title="Keep all its cities and provinces when you generate again"
          isPressed={isLocked}
          disabled={busy}
          onClick={() =>
            void editor.edit({ kind: "set_locked", realm: realm.id, locked: !isLocked })
          }
        >
          {isLocked ? <Lock className="h-3 w-3" /> : <LockOpen className="h-3 w-3" />}
          {isLocked ? "Locked" : "Lock"}
        </EditButton>
        <EditButton
          testId="realms-hand-over"
          title="Click provinces on the map to assign them to this realm or release them (H)"
          isPressed={editor.tool === "hand_over"}
          disabled={busy}
          className="flex-1 justify-start"
          onClick={() => editor.toggleTool("hand_over")}
        >
          <Flag aria-hidden="true" className="h-3 w-3 shrink-0" />
          Assign provinces
          <KeyCap>H</KeyCap>
        </EditButton>
      </div>
      <div className="border-t border-line/70 pt-2">
        {confirmDissolve ? (
          <div
            data-testid="realms-dissolve-confirm"
            className="flex items-center justify-between gap-2 rounded-sm border border-danger/35 bg-danger/8 px-2 py-1.5"
          >
            <span className="truncate text-[11px] text-danger">Dissolve {realm.name}?</span>
            <div className="flex shrink-0 items-center gap-1">
              <button
                type="button"
                onClick={() => setConfirmDissolve(false)}
                className="rounded-xs border border-line-strong bg-panel-raised px-1.5 py-0.5 text-[10px] font-medium text-ink hover:bg-hover"
              >
                Cancel
              </button>
              <button
                type="button"
                data-testid="realms-dissolve-yes"
                disabled={busy}
                onClick={() => {
                  setConfirmDissolve(false);
                  void editor.edit({ kind: "dissolve_realm", id: realm.id }, null);
                }}
                className="rounded-xs bg-danger px-1.5 py-0.5 text-[10px] font-semibold text-white hover:bg-danger/90 disabled:opacity-50"
              >
                Dissolve
              </button>
            </div>
          </div>
        ) : (
          <EditButton
            testId="realms-dissolve"
            title="End this realm. Its provinces become unclaimed"
            isDanger
            disabled={busy}
            className="w-full"
            onClick={() => setConfirmDissolve(true)}
          >
            <Trash2 aria-hidden="true" className="h-3 w-3 shrink-0" />
            Dissolve realm
          </EditButton>
        )}
      </div>
    </div>
  );
}

interface SelectionEditsProps {
  guide: PoliticalGuide;
  selection: RealmsPick;
  editor: RealmsEditor;
  busy: boolean;
}

/** What the user can change about the selected city, province, or realm. */
export function SelectionEdits({
  guide,
  selection: { kind, id },
  editor,
  busy,
}: SelectionEditsProps) {
  const city = kind === "city" ? guide.cities.get(id) : undefined;
  const province = kind === "province" ? guide.provinces.get(id) : undefined;
  const realm = kind === "realm" ? guide.realms.get(id) : undefined;
  const shared = { guide, editor, busy };
  return (
    <section
      aria-label="Edit"
      data-testid="realms-edits"
      className="flex flex-col gap-2 rounded-sm border border-brass-line/60 bg-brass-soft/20 p-2"
    >
      {city && <CityEdits item={city} {...shared} />}
      {province && <ProvinceEdits item={province} {...shared} />}
      {realm && <RealmEdits item={realm} {...shared} />}
      {!realm && !editor.canMoveLand && (
        <p data-testid="realms-edits-need-simulation" className="text-[10px] text-ink-subtle">
          Changes that move land need an up-to-date simulation ({shortcutLabel("world.simulate")}).
        </p>
      )}
    </section>
  );
}
