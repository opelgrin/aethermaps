import { memo, useState } from "react";
import {
  Activity,
  Bookmark,
  ChevronDown,
  Download,
  FilePlus2,
  FolderOpen,
  Globe2,
  Keyboard,
  Map as MapIcon,
  Maximize2,
  Play,
  Plus,
  Redo2,
  Save,
  Trash2,
  Undo2,
} from "lucide-react";

import { SIM_GRID_PRESETS } from "../bridge";
import type { RuntimeMode, SimProgress, ViewportBookmark, WorldMeta } from "../bridge";
import type { ViewMode } from "../webgl/types";

interface TopBarProps {
  meta: WorldMeta | null;
  runtimeMode: RuntimeMode;
  projectDirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  viewMode: ViewMode;
  simGrid: { width: number; height: number };
  simRunning: boolean;
  simProgress: SimProgress | null;
  simStale: boolean;
  isZen: boolean;
  appMenuOpen: boolean;
  bookmarksMenuOpen: boolean;
  onSetAppMenuOpen: (open: boolean | ((prev: boolean) => boolean)) => void;
  onSetBookmarksMenuOpen: (open: boolean | ((prev: boolean) => boolean)) => void;
  onNewProject: () => void;
  onOpenProject: () => void;
  onSaveProject: (forceSaveAs: boolean) => void;
  onOpenExport: () => void;
  onOpenWelcome: () => void;
  onOpenShortcuts: () => void;
  onRenameWorld: (name: string) => void;
  onUndo: () => void;
  onRedo: () => void;
  onSetViewMode: (mode: ViewMode) => void;
  onSaveBookmark: (name: string) => Promise<void>;
  onJumpToBookmark: (bm: ViewportBookmark) => void;
  onDeleteBookmark: (id: string) => void;
  onChangeSimGrid: (grid: { width: number; height: number }) => void;
  onSimulate: () => void;
  onToggleZen: () => void;
}

export const TopBar = memo(function TopBar({
  meta,
  runtimeMode,
  projectDirty,
  canUndo,
  canRedo,
  viewMode,
  simGrid,
  simRunning,
  simProgress,
  simStale,
  isZen,
  appMenuOpen,
  bookmarksMenuOpen,
  onSetAppMenuOpen,
  onSetBookmarksMenuOpen,
  onNewProject,
  onOpenProject,
  onSaveProject,
  onOpenExport,
  onOpenWelcome,
  onOpenShortcuts,
  onRenameWorld,
  onUndo,
  onRedo,
  onSetViewMode,
  onSaveBookmark,
  onJumpToBookmark,
  onDeleteBookmark,
  onChangeSimGrid,
  onSimulate,
  onToggleZen,
}: TopBarProps) {
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const [bookmarkDraftName, setBookmarkDraftName] = useState("");

  const commitTitle = () => {
    setEditingTitle(false);
    const trimmed = titleDraft.trim();
    if (trimmed && meta && trimmed !== meta.name) {
      onRenameWorld(trimmed);
    }
  };

  const handleSaveBm = async () => {
    await onSaveBookmark(bookmarkDraftName);
    setBookmarkDraftName("");
  };

  return (
    <header className="relative z-30 flex h-11 shrink-0 items-center justify-between border-b border-slate-800 bg-slate-900/95 px-3">
      {/* Left: Figma-style App/File Menu + Project Title + Undo/Redo */}
      <div className="flex items-center gap-2">
        <div className="relative">
          <button
            type="button"
            data-testid="app-menu-btn"
            title="Project & File Menu"
            onClick={() => {
              onSetAppMenuOpen((o) => !o);
              onSetBookmarksMenuOpen(false);
            }}
            className={`flex items-center gap-1.5 rounded-md px-2 py-1 font-semibold tracking-tight transition ${
              appMenuOpen ? "bg-slate-800 text-white" : "text-slate-100 hover:bg-slate-800/80"
            }`}
          >
            <Globe2 className="h-4 w-4 text-sky-400" />
            <span className="text-sm">AetherMaps</span>
            <ChevronDown className="h-3.5 w-3.5 text-slate-400" />
          </button>

          {appMenuOpen && (
            <>
              <div className="fixed inset-0 z-30" onClick={() => onSetAppMenuOpen(false)} />
              <div
                data-testid="app-menu-dropdown"
                className="absolute top-full left-0 z-40 mt-1.5 w-56 rounded-xl border border-slate-700/80 bg-slate-900/98 p-1.5 text-xs shadow-2xl backdrop-blur-md"
              >
                <button
                  type="button"
                  data-testid="menu-new-project"
                  onClick={() => {
                    onSetAppMenuOpen(false);
                    onNewProject();
                  }}
                  className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-200 hover:bg-slate-800"
                >
                  <span className="flex items-center gap-2">
                    <FilePlus2 className="h-3.5 w-3.5 text-sky-400" />
                    New Project…
                  </span>
                  <kbd className="font-mono text-[10px] text-slate-500">⌘N</kbd>
                </button>
                <button
                  type="button"
                  data-testid="menu-open-project"
                  onClick={() => {
                    onSetAppMenuOpen(false);
                    onOpenProject();
                  }}
                  className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-200 hover:bg-slate-800"
                >
                  <span className="flex items-center gap-2">
                    <FolderOpen className="h-3.5 w-3.5 text-sky-400" />
                    Open .aether…
                  </span>
                  <kbd className="font-mono text-[10px] text-slate-500">⌘O</kbd>
                </button>
                <div className="my-1 h-px bg-slate-800" />
                <button
                  type="button"
                  data-testid="menu-save-project"
                  onClick={() => {
                    onSetAppMenuOpen(false);
                    onSaveProject(false);
                  }}
                  className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-200 hover:bg-slate-800"
                >
                  <span className="flex items-center gap-2">
                    <Save className="h-3.5 w-3.5 text-emerald-400" />
                    Save Project
                  </span>
                  <kbd className="font-mono text-[10px] text-slate-500">⌘S</kbd>
                </button>
                {runtimeMode === "tauri" && (
                  <button
                    type="button"
                    data-testid="menu-save-as-project"
                    onClick={() => {
                      onSetAppMenuOpen(false);
                      onSaveProject(true);
                    }}
                    className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-200 hover:bg-slate-800"
                  >
                    <span className="flex items-center gap-2">
                      <Save className="h-3.5 w-3.5 text-slate-400" />
                      Save As…
                    </span>
                    <kbd className="font-mono text-[10px] text-slate-500">⇧⌘S</kbd>
                  </button>
                )}
                <div className="my-1 h-px bg-slate-800" />
                <button
                  type="button"
                  data-testid="menu-export-pack"
                  onClick={() => {
                    onSetAppMenuOpen(false);
                    onOpenExport();
                  }}
                  className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-200 hover:bg-slate-800"
                >
                  <span className="flex items-center gap-2">
                    <Download className="h-3.5 w-3.5 text-sky-400" />
                    Export Pack…
                  </span>
                  <kbd className="font-mono text-[10px] text-slate-500">⇧⌘E</kbd>
                </button>
                <div className="my-1 h-px bg-slate-800" />
                <button
                  type="button"
                  onClick={() => {
                    onSetAppMenuOpen(false);
                    onOpenWelcome();
                  }}
                  className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-300 hover:bg-slate-800"
                >
                  <span className="flex items-center gap-2">
                    <Globe2 className="h-3.5 w-3.5 text-slate-400" />
                    Welcome Screen
                  </span>
                </button>
                <button
                  type="button"
                  onClick={() => {
                    onSetAppMenuOpen(false);
                    onOpenShortcuts();
                  }}
                  className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left text-slate-300 hover:bg-slate-800"
                >
                  <span className="flex items-center gap-2">
                    <Keyboard className="h-3.5 w-3.5 text-slate-400" />
                    Keyboard Shortcuts
                  </span>
                  <kbd className="font-mono text-[10px] text-slate-500">?</kbd>
                </button>
              </div>
            </>
          )}
        </div>

        {meta && (
          <div className="hidden items-center gap-1.5 border-l border-slate-800 pl-2 lg:flex">
            {editingTitle ? (
              <input
                type="text"
                autoFocus
                value={titleDraft}
                onChange={(e) => setTitleDraft(e.target.value)}
                onBlur={commitTitle}
                onKeyDown={(e) => {
                  if (e.key === "Enter") commitTitle();
                  if (e.key === "Escape") setEditingTitle(false);
                }}
                className="w-36 rounded border border-sky-500/60 bg-slate-950 px-1.5 py-0.5 text-xs text-slate-100 focus:outline-none"
              />
            ) : (
              <button
                type="button"
                data-testid="world-meta-badge"
                title="Click to rename project"
                onClick={() => {
                  setTitleDraft(meta.name);
                  setEditingTitle(true);
                }}
                className="flex items-center gap-1.5 rounded px-1.5 py-0.5 text-xs text-slate-300 hover:bg-slate-800/80 hover:text-white"
              >
                <span className="max-w-44 truncate font-medium">{meta.name}</span>
                {projectDirty && (
                  <span title="Unsaved changes" className="h-1.5 w-1.5 rounded-full bg-amber-400" />
                )}
                <span className="font-mono text-[10px] text-slate-500">
                  {meta.edit_width}×{meta.edit_height}
                </span>
              </button>
            )}
          </div>
        )}

        <div className="flex items-center gap-0.5 border-l border-slate-800 pl-2">
          <button
            type="button"
            data-testid="undo-btn"
            disabled={!canUndo}
            title="Undo terrain edit (⌘Z)"
            onClick={onUndo}
            className="rounded p-1 text-slate-300 transition hover:bg-slate-800 hover:text-white disabled:cursor-not-allowed disabled:text-slate-600 disabled:hover:bg-transparent"
          >
            <Undo2 className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            data-testid="redo-btn"
            disabled={!canRedo}
            title="Redo terrain edit (⇧⌘Z)"
            onClick={onRedo}
            className="rounded p-1 text-slate-300 transition hover:bg-slate-800 hover:text-white disabled:cursor-not-allowed disabled:text-slate-600 disabled:hover:bg-transparent"
          >
            <Redo2 className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Center: 2D / 3D Globe Toggle + Viewport Bookmarks Popover */}
      <div className="flex items-center gap-2">
        <div className="flex items-center rounded-md border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
          <button
            type="button"
            data-testid="view-mode-2d"
            title="2D Equirectangular Map (G)"
            onClick={() => onSetViewMode("2d")}
            className={`inline-flex items-center gap-1.5 rounded px-2.5 py-0.5 font-medium transition ${
              viewMode === "2d"
                ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <MapIcon className="h-3.5 w-3.5" />
            <span>2D Map</span>
          </button>
          <button
            type="button"
            data-testid="view-mode-3d"
            title="3D Globe Preview (G)"
            onClick={() => onSetViewMode("3d")}
            className={`inline-flex items-center gap-1.5 rounded px-2.5 py-0.5 font-medium transition ${
              viewMode === "3d"
                ? "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <Globe2 className="h-3.5 w-3.5" />
            <span>3D Globe</span>
          </button>
        </div>

        {/* Viewport Bookmarks Popover */}
        <div className="relative">
          <button
            type="button"
            data-testid="bookmarks-menu-btn"
            title="Viewport Bookmarks & Regional Crops"
            onClick={() => {
              onSetBookmarksMenuOpen((o) => !o);
              onSetAppMenuOpen(false);
            }}
            className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-xs font-medium transition ${
              bookmarksMenuOpen
                ? "border-sky-500/50 bg-sky-500/15 text-sky-300"
                : "border-slate-700/80 bg-slate-800/70 text-slate-300 hover:bg-slate-800"
            }`}
          >
            <Bookmark className="h-3 w-3 text-amber-400" />
            <span className="hidden sm:inline">Bookmarks</span>
            {(meta?.bookmarks?.length ?? 0) > 0 && (
              <span className="rounded bg-slate-900 px-1 font-mono text-[10px] text-sky-300">
                {meta?.bookmarks.length}
              </span>
            )}
          </button>

          {bookmarksMenuOpen && (
            <>
              <div className="fixed inset-0 z-30" onClick={() => onSetBookmarksMenuOpen(false)} />
              <div
                data-testid="bookmarks-popover"
                className="absolute top-full left-1/2 z-40 mt-1.5 w-68 -translate-x-1/2 rounded-xl border border-slate-700/80 bg-slate-900/98 p-2.5 text-xs shadow-2xl backdrop-blur-md"
              >
                <div className="mb-2 text-[10px] font-semibold tracking-wider text-slate-400 uppercase">
                  Viewport Bookmarks & Regional Crops
                </div>
                <div className="mb-2 flex gap-1.5">
                  <input
                    type="text"
                    data-testid="bookmark-name-input"
                    placeholder="Save current view as…"
                    value={bookmarkDraftName}
                    onChange={(e) => setBookmarkDraftName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void handleSaveBm();
                    }}
                    className="min-w-0 flex-1 rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-xs text-slate-100 placeholder:text-slate-500 focus:border-sky-500 focus:outline-none"
                  />
                  <button
                    type="button"
                    data-testid="bookmark-save-btn"
                    onClick={() => void handleSaveBm()}
                    className="inline-flex items-center gap-1 rounded-md bg-sky-500 px-2 py-1 font-semibold text-slate-950 hover:bg-sky-400"
                  >
                    <Plus className="h-3 w-3" />
                    Save
                  </button>
                </div>

                {(meta?.bookmarks?.length ?? 0) === 0 ? (
                  <p className="py-2 text-center text-[11px] text-slate-500">
                    Zoom to any region and save a bookmark to jump back or export regional crops.
                  </p>
                ) : (
                  <div className="flex max-h-48 flex-col gap-1 overflow-y-auto">
                    {meta?.bookmarks.map((bm) => (
                      <div
                        key={bm.id}
                        data-testid={`bookmark-item-${bm.name}`}
                        className="flex items-center justify-between gap-1 rounded-md border border-slate-800 bg-slate-950/70 px-2 py-1.5"
                      >
                        <button
                          type="button"
                          onClick={() => {
                            onJumpToBookmark(bm);
                            onSetBookmarksMenuOpen(false);
                          }}
                          className="min-w-0 flex-1 text-left"
                        >
                          <div className="truncate font-medium text-slate-200 hover:text-sky-300">
                            {bm.name}
                          </div>
                          <div className="font-mono text-[10px] text-slate-500">
                            {bm.center_lat_deg.toFixed(0)}°, {bm.center_lon_deg.toFixed(0)}° ·{" "}
                            {bm.zoom.toFixed(1)}×
                          </div>
                        </button>
                        <button
                          type="button"
                          title="Delete bookmark"
                          onClick={() => onDeleteBookmark(bm.id)}
                          className="rounded p-1 text-slate-500 hover:bg-slate-800 hover:text-rose-400"
                        >
                          <Trash2 className="h-3 w-3" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </>
          )}
        </div>
      </div>

      {/* Right Actions: Export + Split Sim-Res / Simulate + Zen */}
      <div className="flex items-center gap-2">
        {simRunning && simProgress && (
          <div data-testid="sim-progress" className="flex items-center gap-1.5 text-xs text-sky-300">
            <Activity className="h-3.5 w-3.5 animate-pulse" />
            <span className="hidden xl:inline">
              {simProgress.stage_label} ({Math.round(simProgress.fraction * 100)}%)
            </span>
          </div>
        )}

        <button
          type="button"
          data-testid="export-btn"
          title="Creator & Game-Dev Export Pack (⇧⌘E)"
          onClick={onOpenExport}
          className="inline-flex items-center gap-1 rounded-md border border-slate-700/80 bg-slate-800/70 px-2 py-1 text-xs font-medium text-slate-200 transition hover:bg-slate-800 hover:text-white"
        >
          <Download className="h-3 w-3 text-sky-400" />
          <span className="hidden sm:inline">Export</span>
        </button>

        <div className="flex items-center overflow-hidden rounded-md border border-sky-500/50 bg-slate-950 shadow-xs">
          <select
            aria-label="Simulation grid resolution"
            data-testid="sim-res-select"
            disabled={simRunning}
            value={`${simGrid.width}x${simGrid.height}`}
            onChange={(e) => {
              const [wRaw, hRaw] = e.target.value.split("x");
              const w = Number(wRaw);
              const h = Number(hRaw);
              if (w > 0 && h > 0) {
                onChangeSimGrid({ width: w, height: h });
              }
            }}
            className="h-6.5 border-r border-slate-800 bg-slate-900 px-1.5 font-mono text-[10px] text-slate-300 focus:outline-none disabled:opacity-50"
          >
            {SIM_GRID_PRESETS.map((preset) => (
              <option key={preset.id} value={`${preset.width}x${preset.height}`}>
                {preset.width}×{preset.height}
              </option>
            ))}
          </select>
          <button
            type="button"
            data-testid="simulate-button"
            title="Run climate & hydrology simulation (⌘↵)"
            disabled={simRunning || !meta}
            onClick={onSimulate}
            className="relative inline-flex h-6.5 items-center gap-1.5 bg-sky-500 px-2.5 text-xs font-semibold text-slate-950 transition hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {simStale && (
              <span
                title="Parameters or terrain changed since last simulation"
                className="h-2 w-2 rounded-full bg-amber-950 ring-2 ring-amber-300"
              />
            )}
            <Play className="h-3 w-3 fill-current" />
            <span>{simRunning ? "Simulating..." : "Simulate"}</span>
          </button>
        </div>

        <button
          type="button"
          data-testid="zen-mode-btn"
          title="Toggle Zen Focus Mode (Tab)"
          onClick={onToggleZen}
          className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-xs font-medium transition ${
            isZen
              ? "border-sky-500/50 bg-sky-500/20 text-sky-300"
              : "border-slate-700/80 bg-slate-800/70 text-slate-300 hover:bg-slate-800"
          }`}
        >
          <Maximize2 className="h-3 w-3" />
          <span className="hidden md:inline">{isZen ? "Panels" : "Zen"}</span>
        </button>
      </div>
    </header>
  );
});
