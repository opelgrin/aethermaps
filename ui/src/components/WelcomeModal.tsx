import {
  Clock,
  Compass,
  FilePlus2,
  FolderOpen,
  Globe2,
  ImageUp,
  Mountain,
  Sparkles,
  Waves,
  X,
} from "lucide-react";

import type { NewWorldSpec } from "../bridge";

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
  onOpenNewProject: (initialTab: "procedural" | "import" | "blank") => void;
  onOpenProject: () => void;
  onOpenRecentPath: (entry: RecentProjectEntry) => void;
  onLaunchSample: (spec: NewWorldSpec) => Promise<void>;
}

const SAMPLE_WORLDS: readonly {
  id: string;
  title: string;
  subtitle: string;
  tag: string;
  spec: NewWorldSpec;
}[] = [
  {
    id: "procedural",
    title: "Procedural Continents",
    subtitle: "Multi-continent globe with mountain belts, deserts & rivers",
    tag: "Balanced",
    spec: {
      mode: "procedural",
      name: "Aether Prime",
      width: 1024,
      height: 512,
      seed: 42_001,
      sim_width: 180,
      sim_height: 90,
    },
  },
  {
    id: "archipelago",
    title: "Equatorial Archipelago",
    subtitle: "Tropical volcanic island chains, trade winds & lush coasts",
    tag: "Islands",
    spec: {
      mode: "synthetic",
      preset: "archipelago",
      name: "Equatorial Archipelago",
      width: 1024,
      height: 512,
      sim_width: 180,
      sim_height: 90,
    },
  },
  {
    id: "cordillera",
    title: "N–S Cordillera",
    subtitle: "Continental alpine spine with sharp rain shadows & endorheic basins",
    tag: "Rain Shadow",
    spec: {
      mode: "synthetic",
      preset: "cordillera",
      name: "N–S Cordillera",
      width: 1024,
      height: 512,
      sim_width: 180,
      sim_height: 90,
    },
  },
];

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

  return (
    <div
      data-testid="welcome-modal"
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/55 p-4 backdrop-blur-[2px]"
      onClick={onClose}
    >
      <div
        className="flex w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-slate-700/80 bg-slate-900/96 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Atmospheric Studio Header */}
        <div className="relative flex items-center justify-between border-b border-slate-800 bg-gradient-to-r from-sky-950/75 via-slate-900 to-slate-900 px-6 py-4">
          <div className="flex items-center gap-3">
            <div className="flex h-10 w-10 items-center justify-center rounded-xl border border-sky-500/40 bg-sky-500/15 shadow-inner">
              <Globe2 className="h-5 w-5 text-sky-400" />
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h1 className="text-base font-semibold tracking-tight text-slate-100">
                  AetherMaps
                </h1>
                <span className="rounded-full border border-slate-700/80 bg-slate-950/70 px-2 py-0.5 font-mono text-[10px] text-slate-400">
                  {engineLabel}
                </span>
              </div>
              <p className="text-xs text-slate-400">
                Sculpt worlds, simulate physical climate & hydrology, and export game-ready packs.
              </p>
            </div>
          </div>

          <button
            type="button"
            aria-label="Dismiss welcome screen"
            data-testid="welcome-dismiss-btn"
            onClick={onClose}
            className="rounded-md p-1.5 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Two-Column Blender-Style Quick Launcher */}
        <div className="grid grid-cols-1 gap-0 md:grid-cols-[1.05fr_1fr]">
          {/* Left Column: Start & Recent Projects */}
          <div className="flex flex-col gap-4 border-b border-slate-800 p-5 md:border-r md:border-b-0">
            <div>
              <div className="mb-2 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                Start Creating
              </div>
              <div className="flex flex-col gap-1.5 text-xs">
                <button
                  type="button"
                  data-testid="welcome-new-project"
                  onClick={() => {
                    onClose();
                    onOpenNewProject("procedural");
                  }}
                  className="flex items-center justify-between rounded-lg border border-sky-500/40 bg-sky-500/15 px-3 py-2 text-left text-sky-200 transition hover:bg-sky-500/25"
                >
                  <span className="flex items-center gap-2.5 font-medium">
                    <FilePlus2 className="h-4 w-4 text-sky-400" />
                    New Project…
                  </span>
                  <kbd className="font-mono text-[10px] text-sky-300/70">⌘N</kbd>
                </button>

                <button
                  type="button"
                  data-testid="welcome-import-png"
                  onClick={() => {
                    onClose();
                    onOpenNewProject("import");
                  }}
                  className="flex items-center justify-between rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2 text-left text-slate-200 transition hover:border-slate-700 hover:bg-slate-800/80"
                >
                  <span className="flex items-center gap-2.5 font-medium">
                    <ImageUp className="h-4 w-4 text-slate-400" />
                    Import Heightmap (PNG)
                  </span>
                  <span className="text-[10px] text-slate-500">8 / 16-bit</span>
                </button>

                <button
                  type="button"
                  data-testid="welcome-blank-ocean"
                  onClick={() => {
                    onClose();
                    onOpenNewProject("blank");
                  }}
                  className="flex items-center justify-between rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2 text-left text-slate-200 transition hover:border-slate-700 hover:bg-slate-800/80"
                >
                  <span className="flex items-center gap-2.5 font-medium">
                    <Waves className="h-4 w-4 text-slate-400" />
                    Blank Ocean Canvas
                  </span>
                  <span className="text-[10px] text-slate-500">Sculpt</span>
                </button>

                <button
                  type="button"
                  data-testid="welcome-open-project"
                  onClick={() => {
                    onClose();
                    onOpenProject();
                  }}
                  className="flex items-center justify-between rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2 text-left text-slate-200 transition hover:border-slate-700 hover:bg-slate-800/80"
                >
                  <span className="flex items-center gap-2.5 font-medium">
                    <FolderOpen className="h-4 w-4 text-amber-400" />
                    Open .aether Project…
                  </span>
                  <kbd className="font-mono text-[10px] text-slate-500">⌘O</kbd>
                </button>
              </div>
            </div>

            {/* Recent Projects */}
            <div className="flex flex-1 flex-col">
              <div className="mb-2 flex items-center gap-1.5 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                <Clock className="h-3 w-3" />
                <span>Recent Projects</span>
              </div>

              {recentProjects.length === 0 ? (
                <div className="flex flex-1 items-center justify-center rounded-lg border border-dashed border-slate-800 bg-slate-950/40 px-3 py-4 text-center text-[11px] text-slate-500">
                  Saved or opened <code className="mx-1 font-mono text-slate-400">.aether</code>{" "}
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
                        className="flex items-center justify-between rounded-md border border-slate-800/80 bg-slate-950/60 px-2.5 py-1.5 text-left text-xs transition hover:border-slate-700 hover:bg-slate-800/70 disabled:cursor-default disabled:opacity-75 disabled:hover:bg-slate-950/60"
                      >
                        <div className="min-w-0">
                          <div className="truncate font-medium text-slate-200">{entry.name}</div>
                          <div className="truncate font-mono text-[10px] text-slate-500">
                            {entry.editWidth}×{entry.editHeight}
                            {entry.path ? ` · ${entry.path.split(/[\\/]/).pop() ?? ""}` : ""}
                          </div>
                        </div>
                        <span className="shrink-0 pl-2 text-[10px] text-slate-500">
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
          <div className="flex flex-col gap-3 bg-slate-950/35 p-5">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                <Sparkles className="h-3 w-3 text-sky-400" />
                <span>Explore a Sample World</span>
              </div>
              <span className="text-[10px] text-slate-500">Auto-simulates</span>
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
                  className="group flex flex-col gap-1 rounded-xl border border-slate-800 bg-slate-950/70 p-3 text-left transition hover:border-sky-500/50 hover:bg-sky-950/25 disabled:cursor-not-allowed disabled:opacity-50"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="flex items-center gap-1.5 text-xs font-semibold text-slate-100 group-hover:text-sky-200">
                      <Mountain className="h-3.5 w-3.5 text-sky-400" />
                      {sample.title}
                    </span>
                    <span className="rounded bg-slate-800/90 px-1.5 py-0.5 text-[10px] font-medium text-slate-300">
                      {sample.tag}
                    </span>
                  </div>
                  <p className="text-[11px] leading-snug text-slate-400">{sample.subtitle}</p>
                </button>
              ))}
            </div>

            <div className="mt-auto flex items-center gap-2 rounded-lg border border-slate-800/80 bg-slate-950/60 px-3 py-2 text-[11px] text-slate-400">
              <Compass className="h-3.5 w-3.5 shrink-0 text-slate-500" />
              <span>
                Tip: press <kbd className="rounded bg-slate-800 px-1 font-mono text-[10px]">?</kbd>{" "}
                anytime for brushes, camera & timeline hotkeys.
              </span>
            </div>
          </div>
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between border-t border-slate-800 bg-slate-950/70 px-5 py-2.5 text-xs">
          <label className="flex cursor-pointer items-center gap-2 text-[11px] text-slate-400 hover:text-slate-300">
            <input
              type="checkbox"
              data-testid="welcome-show-startup-checkbox"
              checked={showOnStartup}
              onChange={(e) => onToggleShowOnStartup(e.target.checked)}
              className="h-3.5 w-3.5 rounded accent-sky-500"
            />
            <span>Show Welcome screen on startup</span>
          </label>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md px-2.5 py-1 text-[11px] font-medium text-slate-400 hover:bg-slate-800 hover:text-slate-200"
          >
            Continue to Canvas (Esc)
          </button>
        </div>
      </div>
    </div>
  );
}
