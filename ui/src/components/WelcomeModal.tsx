import {
  Clock,
  Compass,
  FilePlus2,
  FolderOpen,
  ImageUp,
  Mountain,
  Sparkles,
  Waves,
  X,
} from "lucide-react";

import { TECTONIC_ARCHETYPES } from "../bridge";
import type { NewWorldSpec, TectonicArchetype } from "../bridge";
import type { NewWorldTab } from "./NewWorldModal";
import { withSeed } from "./new-world/tectonics";
import { AetherMark } from "./ui/AetherMark";
import { ModalDialog } from "./ui/ModalDialog";

export interface RecentProjectEntry {
  name: string;
  path: string | null;
  editWidth: number;
  editHeight: number;
  updatedAt: string;
}

interface WelcomeModalProps {
  open: boolean;
  busy: boolean;
  engineLabel: string;
  showOnStartup: boolean;
  recentProjects: readonly RecentProjectEntry[];
  isTauri: boolean;
  onToggleShowOnStartup: (show: boolean) => void;
  onClose: () => void;
  onOpenNewProject: (initialTab: NewWorldTab) => void;
  onOpenProject: () => void;
  onOpenRecentPath: (entry: RecentProjectEntry) => void;
  onLaunchSample: (spec: NewWorldSpec) => Promise<void>;
}

/** Plate world at the default size; the seeds were picked by eye. */
function plateWorld(name: string, archetype: TectonicArchetype, seed: number): NewWorldSpec {
  return {
    mode: "tectonic",
    name,
    width: 1024,
    height: 512,
    tectonics: withSeed(TECTONIC_ARCHETYPES[archetype], seed),
  };
}

const SAMPLE_WORLDS: readonly {
  id: string;
  title: string;
  subtitle: string;
  tag: string;
  spec: NewWorldSpec;
}[] = [
  {
    id: "earth-like",
    title: "Earth-like Continents",
    subtitle: "Separate continents with mountain belts, deserts & rivers",
    tag: "Balanced",
    spec: plateWorld("Aether Prime", "earth_like", 2),
  },
  {
    id: "oceanic",
    title: "Ocean World",
    subtitle: "Small continents, island arcs & volcanic chains in a wide sea",
    tag: "Islands",
    spec: plateWorld("Ocean World", "oceanic", 2),
  },
  {
    id: "colliding",
    title: "Colliding Continents",
    subtitle: "A long, high range where two continents meet, with a dry side",
    tag: "Mountains",
    spec: plateWorld("Colliding Continents", "colliding", 2),
  },
];

interface LauncherButtonProps {
  icon: typeof FilePlus2;
  iconClassName: string;
  label: string;
  hint: string;
  /** Render `hint` as a keyboard shortcut (`<kbd>`) rather than a plain caption. */
  hintIsShortcut?: boolean;
  /** Highlighted primary call-to-action styling. */
  primary?: boolean;
  testId: string;
  onSelect: () => void;
}

function LauncherButton({
  icon: Icon,
  iconClassName,
  label,
  hint,
  hintIsShortcut = false,
  primary = false,
  testId,
  onSelect,
}: LauncherButtonProps) {
  const HintTag = hintIsShortcut ? "kbd" : "span";
  return (
    <button
      type="button"
      data-testid={testId}
      onClick={onSelect}
      className={`flex items-center justify-between rounded-sm border px-3 py-2 text-left transition ${
        primary
          ? "border-ink bg-ink text-ink-on-solid hover:bg-ink/90"
          : "border-line bg-sunken/60 text-ink hover:border-line-strong hover:bg-hover"
      }`}
    >
      <span className="flex items-center gap-2.5 font-medium">
        <Icon className={`h-4 w-4 ${iconClassName}`} />
        {label}
      </span>
      <HintTag
        className={`text-[10px] ${hintIsShortcut ? "font-mono" : ""} ${
          primary ? "text-ink-on-solid/70" : "text-ink-subtle"
        }`}
      >
        {hint}
      </HintTag>
    </button>
  );
}

function formatRelativeTime(iso: string): string {
  const ms = Date.now() - Date.parse(iso);
  if (!Number.isFinite(ms) || ms < 60_000) return "just now";
  const mins = Math.floor(ms / 60_000);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  return `${days}d ago`;
}

export function WelcomeModal({
  open,
  busy,
  engineLabel,
  showOnStartup,
  recentProjects,
  isTauri,
  onToggleShowOnStartup,
  onClose,
  onOpenNewProject,
  onOpenProject,
  onOpenRecentPath,
  onLaunchSample,
}: WelcomeModalProps) {
  if (!open) return null;

  const closeThen = (action: () => void) => () => {
    onClose();
    action();
  };

  return (
    <ModalDialog
      open={open}
      onClose={onClose}
      testId="welcome-modal"
      ariaLabel="Welcome to AetherMaps"
      maxWidthClass="max-w-2xl"
      backdropClassName="bg-backdrop/55 backdrop-blur-[2px]"
    >
      {/* Atlas Plate Header */}
      <div className="relative flex items-center justify-between border-b border-line bg-panel px-6 py-4">
        <div className="flex items-center gap-3.5">
          <div className="flex h-11 w-11 items-center justify-center rounded-sm border border-brass-line bg-brass-soft">
            <AetherMark className="h-7 w-7" />
          </div>
          <div>
            <div className="flex items-baseline gap-2.5">
              <h1 className="font-display text-xl font-semibold tracking-tight text-ink">
                AetherMaps
              </h1>
              <span className="rounded-xs border border-line bg-sunken px-1.5 py-0.5 font-mono text-[9px] text-ink-subtle">
                {engineLabel}
              </span>
            </div>
            <p className="text-xs text-ink-muted">
              Sculpt worlds, simulate physical climate &amp; hydrology, and export game-ready packs.
            </p>
          </div>
        </div>

        <button
          type="button"
          aria-label="Dismiss welcome screen"
          data-testid="welcome-dismiss-btn"
          onClick={onClose}
          className="rounded-sm p-1.5 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      {/* Two-Column Quick Launcher */}
      <div className="grid grid-cols-1 gap-0 md:grid-cols-[1.05fr_1fr]">
        {/* Left Column: Start & Recent Projects */}
        <div className="flex flex-col gap-4 border-b border-line p-5 md:border-r md:border-b-0">
          <div>
            <div className="mb-2 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
              Start Creating
            </div>
            <div className="flex flex-col gap-1.5 text-xs">
              <LauncherButton
                primary
                testId="welcome-new-project"
                icon={FilePlus2}
                iconClassName="text-brass"
                label="New Project…"
                hint="⌘N"
                hintIsShortcut
                onSelect={closeThen(() => onOpenNewProject("generate"))}
              />
              <LauncherButton
                testId="welcome-import-png"
                icon={ImageUp}
                iconClassName="text-ink-muted"
                label="Import Heightmap (PNG)"
                hint="8 / 16-bit"
                onSelect={closeThen(() => onOpenNewProject("import"))}
              />
              <LauncherButton
                testId="welcome-blank-ocean"
                icon={Waves}
                iconClassName="text-verdigris"
                label="Blank Ocean Canvas"
                hint="Sculpt"
                onSelect={closeThen(() => onOpenNewProject("blank"))}
              />
              <LauncherButton
                testId="welcome-open-project"
                icon={FolderOpen}
                iconClassName="text-brass"
                label="Open .aether Project…"
                hint="⌘O"
                hintIsShortcut
                onSelect={closeThen(onOpenProject)}
              />
            </div>
          </div>

          {/* Recent Projects */}
          <div className="flex flex-1 flex-col">
            <div className="mb-2 flex items-center gap-1.5 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
              <Clock className="h-3 w-3" />
              <span>Recent Projects</span>
            </div>

            {recentProjects.length === 0 ? (
              <div className="flex flex-1 items-center justify-center rounded-sm border border-dashed border-line-strong/80 bg-sunken/45 px-3 py-4 text-center text-[11px] text-ink-subtle">
                Saved or opened <code className="mx-1 font-mono text-ink-muted">.aether</code>{" "}
                projects appear here.
              </div>
            ) : (
              <div className="flex flex-col gap-1">
                {recentProjects.map((entry) => {
                  const clickable = isTauri && entry.path !== null;
                  return (
                    <button
                      key={`${entry.name}-${entry.path ?? entry.updatedAt}`}
                      type="button"
                      disabled={!clickable}
                      title={
                        clickable
                          ? `Open ${entry.path ?? entry.name}`
                          : "Use Open .aether… to reload local files in browser dev mode"
                      }
                      onClick={() => {
                        if (clickable) {
                          onClose();
                          onOpenRecentPath(entry);
                        }
                      }}
                      className="flex items-center justify-between rounded-sm border border-line bg-sunken/60 px-2.5 py-1.5 text-left text-xs transition hover:border-line-strong hover:bg-hover disabled:cursor-default disabled:opacity-75 disabled:hover:bg-sunken/60"
                    >
                      <div className="min-w-0">
                        <div className="truncate font-medium text-ink">{entry.name}</div>
                        <div className="truncate font-mono text-[10px] text-ink-subtle">
                          {entry.editWidth}×{entry.editHeight}
                          {entry.path ? ` · ${entry.path.split(/[\\/]/).pop() ?? ""}` : ""}
                        </div>
                      </div>
                      <span className="shrink-0 pl-2 text-[10px] text-ink-subtle">
                        {formatRelativeTime(entry.updatedAt)}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        </div>

        {/* Right Column: Curated Sample Worlds (Auto-Simulated on Launch) */}
        <div className="flex flex-col gap-3 bg-sunken/45 p-5">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-1.5 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
              <Sparkles className="h-3 w-3 text-brass" />
              <span>Explore a Sample World</span>
            </div>
            <span className="text-[10px] text-ink-subtle">Auto-simulates</span>
          </div>

          <div className="flex flex-col gap-2">
            {SAMPLE_WORLDS.map((sample) => (
              <button
                key={sample.id}
                type="button"
                data-testid={`welcome-sample-${sample.id}`}
                disabled={busy}
                onClick={() => {
                  onClose();
                  void onLaunchSample(sample.spec);
                }}
                className="group flex flex-col gap-1 rounded-sm border border-line bg-panel-raised p-3 text-left transition hover:border-brass-line hover:bg-brass-soft/45 disabled:cursor-not-allowed disabled:opacity-50"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="flex items-center gap-1.5 text-xs font-semibold text-ink">
                    <Mountain className="h-3.5 w-3.5 text-verdigris" />
                    {sample.title}
                  </span>
                  <span className="rounded-xs border border-line bg-sunken px-1.5 py-0.5 font-mono text-[9px] text-ink-muted">
                    {sample.tag}
                  </span>
                </div>
                <p className="text-[11px] leading-snug text-ink-muted">{sample.subtitle}</p>
              </button>
            ))}
          </div>

          <div className="mt-auto flex items-center gap-2 rounded-sm border border-line bg-panel-raised/70 px-3 py-2 text-[11px] text-ink-muted">
            <Compass className="h-3.5 w-3.5 shrink-0 text-brass" />
            <span>
              Tip: press{" "}
              <kbd className="rounded-xs border border-line bg-sunken px-1 font-mono text-[10px] text-ink">
                ?
              </kbd>{" "}
              anytime for brushes, camera &amp; timeline hotkeys.
            </span>
          </div>
        </div>
      </div>

      {/* Footer */}
      <div className="flex items-center justify-between border-t border-line bg-panel px-5 py-2.5 text-xs">
        <label className="flex cursor-pointer items-center gap-2 text-[11px] text-ink-muted hover:text-ink">
          <input
            type="checkbox"
            data-testid="welcome-show-startup-checkbox"
            checked={showOnStartup}
            onChange={(e) => onToggleShowOnStartup(e.target.checked)}
            className="h-3.5 w-3.5 rounded-xs accent-brass"
          />
          <span>Show Welcome screen on startup</span>
        </label>
        <button
          type="button"
          onClick={onClose}
          className="rounded-sm px-2.5 py-1 text-[11px] font-medium text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          Continue to Canvas (Esc)
        </button>
      </div>
    </ModalDialog>
  );
}
