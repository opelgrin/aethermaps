import { memo, useState, type ComponentType } from "react";
import {
  Bookmark,
  ChevronDown,
  ChevronRight,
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
  Settings,
  Save,
  Trash2,
  Undo2,
} from "lucide-react";

import { SIM_GRID_PRESETS } from "../bridge";
import type { RuntimeMode, ViewportBookmark, WorldMeta } from "../bridge";
import { shortcutLabel } from "../lib/shortcuts";
import type { ShortcutId } from "../lib/shortcuts";
import type { ViewMode } from "../webgl/types";
import { AetherMark } from "./ui/AetherMark";

interface TopBarProps {
  meta: WorldMeta | null;
  runtimeMode: RuntimeMode;
  projectDirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  viewMode: ViewMode;
  simGrid: { width: number; height: number };
  simRunning: boolean;
  eroding: boolean;
  /** While plates are being edited, the climate of the old terrain is not worth simulating. */
  editingPlates: boolean;
  /** Name of the regional map on show, in place of the world. */
  regionName: string | null;
  /** Whether the regional map on show is outdated relative to the world. */
  regionOutdated?: boolean;
  onLeaveRegion: () => void;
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
  /** Whether what is on show can be edited, and so undone. */
  showsHistory: boolean;
  onUndo: () => void;
  onRedo: () => void;
  onSetViewMode: (mode: ViewMode) => void;
  onSaveBookmark: (name: string) => Promise<void>;
  onJumpToBookmark: (bm: ViewportBookmark) => void;
  onDeleteBookmark: (id: string) => void;
  onChangeSimGrid: (grid: { width: number; height: number }) => void;
  onSimulate: () => void;
  onToggleZen: () => void;
  onOpenPreferences: () => void;
}

interface MenuItemProps {
  icon: ComponentType<{ className?: string }>;
  iconClassName: string;
  label: string;
  shortcut?: ShortcutId;
  /** Single-key hotkey, identical on every platform. */
  hotkey?: string;
  testId?: string;
  /** Secondary items use a dimmer label color. */
  muted?: boolean;
  onSelect: () => void;
}

function WelcomeMenuIcon({ className }: { className?: string }) {
  return <AetherMark compact className={className} />;
}

function MenuItem({
  icon: Icon,
  iconClassName,
  label,
  shortcut,
  hotkey,
  testId,
  muted = false,
  onSelect,
}: MenuItemProps) {
  const keys = shortcut ? shortcutLabel(shortcut) : hotkey;
  return (
    <button
      type="button"
      data-testid={testId}
      onClick={onSelect}
      className={`flex w-full items-center justify-between rounded-sm px-2.5 py-1.5 text-left transition hover:bg-hover ${
        muted ? "text-ink-muted" : "text-ink"
      }`}
    >
      <span className="flex items-center gap-2">
        <Icon className={`h-3.5 w-3.5 ${iconClassName}`} />
        {label}
      </span>
      {keys && <kbd className="font-mono text-[10px] text-ink-subtle">{keys}</kbd>}
    </button>
  );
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
  eroding,
  editingPlates,
  regionName,
  regionOutdated = false,
  onLeaveRegion,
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
  showsHistory,
  onUndo,
  onRedo,
  onSetViewMode,
  onSaveBookmark,
  onJumpToBookmark,
  onDeleteBookmark,
  onChangeSimGrid,
  onSimulate,
  onToggleZen,
  onOpenPreferences,
}: TopBarProps) {
  const closeMenuThen = (action: () => void) => () => {
    onSetAppMenuOpen(false);
    action();
  };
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
    <header className="relative z-30 flex h-11 shrink-0 items-center justify-between border-b border-line bg-panel px-3 whitespace-nowrap">
      {/* Left: App/File Menu + Project Title + Undo/Redo */}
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
            className={`flex items-center gap-1.5 rounded-sm px-2 py-1 tracking-tight transition ${
              appMenuOpen ? "bg-hover text-ink" : "text-ink hover:bg-hover/80"
            }`}
          >
            <AetherMark compact className="h-[18px] w-[18px] shrink-0" />
            <span className="hidden font-display text-[15px] font-semibold tracking-tight xl:inline">
              AetherMaps
            </span>
            <ChevronDown className="h-3.5 w-3.5 text-ink-subtle" />
          </button>

          {appMenuOpen && (
            <>
              <div className="fixed inset-0 z-30" onClick={() => onSetAppMenuOpen(false)} />
              <div
                data-testid="app-menu-dropdown"
                className="absolute top-full left-0 z-40 mt-1.5 w-56 rounded-md border border-line-strong bg-panel-raised p-1.5 text-xs shadow-atlas"
              >
                <MenuItem
                  testId="menu-new-project"
                  icon={FilePlus2}
                  iconClassName="text-brass"
                  label="New Project…"
                  shortcut="file.new"
                  onSelect={closeMenuThen(onNewProject)}
                />
                <MenuItem
                  testId="menu-open-project"
                  icon={FolderOpen}
                  iconClassName="text-brass"
                  label="Open .aether…"
                  shortcut="file.open"
                  onSelect={closeMenuThen(onOpenProject)}
                />
                <div className="my-1 h-px bg-line" />
                <MenuItem
                  testId="menu-save-project"
                  icon={Save}
                  iconClassName="text-verdigris"
                  label="Save Project"
                  shortcut="file.save"
                  onSelect={closeMenuThen(() => onSaveProject(false))}
                />
                {runtimeMode === "tauri" && (
                  <MenuItem
                    testId="menu-save-as-project"
                    icon={Save}
                    iconClassName="text-ink-muted"
                    label="Save As…"
                    shortcut="file.save_as"
                    onSelect={closeMenuThen(() => onSaveProject(true))}
                  />
                )}
                <div className="my-1 h-px bg-line" />
                <MenuItem
                  testId="menu-export-pack"
                  icon={Download}
                  iconClassName="text-brass"
                  label="Export Pack…"
                  shortcut="file.export"
                  onSelect={closeMenuThen(onOpenExport)}
                />
                <div className="my-1 h-px bg-line" />
                <MenuItem
                  muted
                  icon={Settings}
                  iconClassName="text-ink-muted"
                  testId="menu-preferences"
                  label="Preferences…"
                  shortcut="app.preferences"
                  onSelect={closeMenuThen(onOpenPreferences)}
                />
                <div className="my-1 h-px bg-line" />
                <MenuItem
                  muted
                  icon={WelcomeMenuIcon}
                  iconClassName="shrink-0"
                  label="Welcome Screen"
                  onSelect={closeMenuThen(onOpenWelcome)}
                />
                <MenuItem
                  muted
                  icon={Keyboard}
                  iconClassName="text-ink-muted"
                  label="Keyboard Shortcuts"
                  hotkey="?"
                  onSelect={closeMenuThen(onOpenShortcuts)}
                />
              </div>
            </>
          )}
        </div>

        {meta && regionName !== null && (
          <nav
            aria-label="Map"
            className="flex min-w-0 items-center gap-1 border-l border-line pl-2 text-xs"
          >
            <button
              type="button"
              data-testid="region-back-btn"
              title="Back to the world map"
              onClick={onLeaveRegion}
              className="max-w-44 truncate rounded-sm px-1.5 py-0.5 text-ink-muted transition hover:bg-hover hover:text-ink"
            >
              {meta.name}
            </button>
            <ChevronRight aria-hidden="true" className="h-3 w-3 shrink-0 text-ink-subtle" />
            <span
              data-testid="region-title"
              aria-current="page"
              className="max-w-56 truncate px-1 font-medium text-ink"
            >
              {regionName}
            </span>
            {regionOutdated && (
              <span
                data-testid="region-outdated-badge"
                title="The world changed since this region was made. Update it from the Regional Map panel."
                className="shrink-0 rounded-xs border border-brass-line bg-brass-soft px-1.5 py-0.5 text-[10px] font-medium text-brass"
              >
                Outdated
              </span>
            )}
          </nav>
        )}
        {meta && regionName === null && (
          <div className="hidden items-center gap-1.5 border-l border-line pl-2 lg:flex">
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
                className="w-36 rounded-xs border border-brass-line bg-sunken px-1.5 py-0.5 text-xs text-ink focus:outline-none"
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
                className="flex items-center gap-1.5 rounded-sm px-1.5 py-0.5 text-xs text-ink-muted transition hover:bg-hover hover:text-ink"
              >
                <span className="max-w-44 truncate font-medium text-ink">{meta.name}</span>
                {projectDirty && (
                  <span title="Unsaved changes" className="h-1.5 w-1.5 rounded-full bg-brass" />
                )}
                <span className="hidden font-mono text-[10px] text-ink-subtle xl:inline">
                  {meta.edit_width}×{meta.edit_height}
                </span>
              </button>
            )}
          </div>
        )}

        {showsHistory && (
          <div className="flex items-center gap-0.5 border-l border-line pl-2">
            <button
              type="button"
              data-testid="undo-btn"
              disabled={!canUndo}
              title={`Undo (${shortcutLabel("edit.undo")})`}
              onClick={onUndo}
              className="rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink disabled:cursor-not-allowed disabled:opacity-35 disabled:hover:bg-transparent"
            >
              <Undo2 className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              data-testid="redo-btn"
              disabled={!canRedo}
              title={`Redo (${shortcutLabel("edit.redo")})`}
              onClick={onRedo}
              className="rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink disabled:cursor-not-allowed disabled:opacity-35 disabled:hover:bg-transparent"
            >
              <Redo2 className="h-3.5 w-3.5" />
            </button>
          </div>
        )}
      </div>

      {/* Center: 2D / 3D Globe Toggle + Views Popover */}
      {regionName === null && (
        <div className="flex items-center gap-2">
          <div className="flex items-center gap-0.5 rounded-sm border border-line-strong bg-sunken p-0.5 text-xs">
            <button
              type="button"
              data-testid="view-mode-2d"
              title="2D Equirectangular Map (G)"
              onClick={() => onSetViewMode("2d")}
              className={`inline-flex items-center gap-1.5 rounded-xs px-2.5 py-0.5 font-medium transition ${
                viewMode === "2d"
                  ? "bg-panel-raised text-ink shadow-xs"
                  : "text-ink-muted hover:text-ink"
              }`}
            >
              <MapIcon className={`h-3.5 w-3.5 ${viewMode === "2d" ? "text-brass" : ""}`} />
              <span>2D Map</span>
            </button>
            <button
              type="button"
              data-testid="view-mode-3d"
              title="3D Globe Preview (G)"
              onClick={() => onSetViewMode("3d")}
              className={`inline-flex items-center gap-1.5 rounded-xs px-2.5 py-0.5 font-medium transition ${
                viewMode === "3d"
                  ? "bg-panel-raised text-ink shadow-xs"
                  : "text-ink-muted hover:text-ink"
              }`}
            >
              <Globe2 className={`h-3.5 w-3.5 ${viewMode === "3d" ? "text-brass" : ""}`} />
              <span>3D Globe</span>
            </button>
          </div>

          {/* Saved views of the world map */}
          <div className="relative">
            <button
              type="button"
              data-testid="bookmarks-menu-btn"
              title="Saved views of the map"
              onClick={() => {
                onSetBookmarksMenuOpen((o) => !o);
                onSetAppMenuOpen(false);
              }}
              className={`inline-flex items-center gap-1.5 rounded-sm border px-2 py-1 text-xs font-medium transition ${
                bookmarksMenuOpen
                  ? "border-brass-line bg-brass-soft text-ink"
                  : "border-line-strong bg-panel-raised text-ink-muted hover:bg-hover hover:text-ink"
              }`}
            >
              <Bookmark className="h-3 w-3 text-brass" />
              <span className="hidden xl:inline">Views</span>
              {(meta?.bookmarks?.length ?? 0) > 0 && (
                <span className="rounded-xs border border-line bg-sunken px-1 font-mono text-[10px] text-brass">
                  {meta?.bookmarks.length}
                </span>
              )}
            </button>

            {bookmarksMenuOpen && (
              <>
                <div className="fixed inset-0 z-30" onClick={() => onSetBookmarksMenuOpen(false)} />
                <div
                  data-testid="bookmarks-popover"
                  className="absolute top-full left-1/2 z-40 mt-1.5 w-68 -translate-x-1/2 rounded-md border border-line-strong bg-panel-raised p-2.5 text-xs shadow-atlas"
                >
                  <div className="mb-2 text-[9px] font-semibold tracking-[0.14em] text-ink-subtle uppercase">
                    Views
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
                      className="min-w-0 flex-1 rounded-sm border border-line-strong bg-sunken px-2 py-1 text-xs text-ink placeholder:text-ink-subtle focus:border-brass focus:outline-none"
                    />
                    <button
                      type="button"
                      data-testid="bookmark-save-btn"
                      onClick={() => void handleSaveBm()}
                      className="inline-flex items-center gap-1 rounded-sm bg-ink px-2 py-1 font-semibold text-ink-on-solid transition hover:bg-ink/90"
                    >
                      <Plus className="h-3 w-3 text-brass" />
                      Save
                    </button>
                  </div>

                  {(meta?.bookmarks?.length ?? 0) === 0 ? (
                    <p className="py-2 text-center text-[11px] text-ink-subtle">
                      Zoom in anywhere and save the view, to come back to it or export that part of the map.
                    </p>
                  ) : (
                    <div className="flex max-h-48 flex-col gap-1 overflow-y-auto">
                      {meta?.bookmarks.map((bm) => (
                        <div
                          key={bm.id}
                          data-testid={`bookmark-item-${bm.name}`}
                          className="flex items-center justify-between gap-1 rounded-sm border border-line bg-sunken/70 px-2 py-1.5"
                        >
                          <button
                            type="button"
                            onClick={() => {
                              onJumpToBookmark(bm);
                              onSetBookmarksMenuOpen(false);
                            }}
                            className="min-w-0 flex-1 text-left"
                          >
                            <div className="truncate font-medium text-ink hover:text-brass">
                              {bm.name}
                            </div>
                            <div className="font-mono text-[10px] text-ink-subtle">
                              {bm.center_lat_deg.toFixed(0)}°, {bm.center_lon_deg.toFixed(0)}° ·{" "}
                              {bm.zoom.toFixed(1)}×
                            </div>
                          </button>
                          <button
                            type="button"
                            title="Delete view"
                            onClick={() => onDeleteBookmark(bm.id)}
                            className="rounded-xs p-1 text-ink-subtle transition hover:bg-hover hover:text-danger"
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

      )}

      {/* Right Actions: Export + Split Sim-Res / Simulate + Zen */}
      <div className="flex items-center gap-1.5">
        <button
          type="button"
          data-testid="export-btn"
          title={`Creator & Game-Dev Export Pack (${shortcutLabel("file.export")})`}
          onClick={onOpenExport}
          className="inline-flex items-center gap-1 rounded-sm border border-line-strong bg-panel-raised px-2 py-1 text-xs font-medium text-ink transition hover:bg-hover"
        >
          <Download className="h-3 w-3 text-brass" />
          <span className="hidden xl:inline">Export</span>
        </button>

        {regionName === null && (
          <>
            <div className="flex items-center overflow-hidden rounded-sm border border-line-strong bg-sunken">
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
                className="h-6.5 border-r border-line bg-panel-raised px-1.5 font-mono text-[10px] text-ink-muted focus:outline-none disabled:opacity-50"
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
                title={`Run climate & hydrology simulation (${shortcutLabel("world.simulate")})`}
                disabled={simRunning || eroding || editingPlates || !meta}
                onClick={onSimulate}
                className="relative inline-flex h-6.5 items-center gap-1.5 bg-ink px-2.5 text-xs font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50"
              >
                {/* Dot and both labels always take space, so the button never changes width. */}
                <span
                  title={simStale ? "Parameters or terrain changed since last simulation" : undefined}
                  className={`h-1.5 w-1.5 rounded-full bg-brass ${simStale ? "" : "invisible"}`}
                />
                <Play className="h-3 w-3 fill-brass text-brass" />
                <span className="grid">
                  <span className={`col-start-1 row-start-1 ${simRunning ? "invisible" : ""}`}>
                    Simulate
                  </span>
                  <span className={`col-start-1 row-start-1 ${simRunning ? "" : "invisible"}`}>
                    Simulating...
                  </span>
                </span>
              </button>
            </div>

          </>
        )}

        <button
          type="button"
          data-testid="zen-mode-btn"
          disabled={editingPlates}
          title="Toggle Zen Focus Mode (Tab)"
          onClick={onToggleZen}
          className={`inline-flex items-center gap-1 rounded-sm border px-2 py-1 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-50 ${
            isZen
              ? "border-brass-line bg-brass-soft text-brass"
              : "border-line-strong bg-panel-raised text-ink-muted hover:bg-hover hover:text-ink"
          }`}
        >
          <Maximize2 className="h-3 w-3" />
          <span className="hidden md:inline">{isZen ? "Panels" : "Zen"}</span>
        </button>
      </div>
    </header>
  );
});
