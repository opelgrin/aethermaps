import { memo } from "react";
import type { ReactNode } from "react";
import * as Tooltip from "@radix-ui/react-tooltip";
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Crown,
  Equal,
  Hand,
  HelpCircle,
  Layers,
  Minus,
  Mountain,
  PanelRight,
  Scan,
  Waves,
} from "lucide-react";

import type { BrushKind } from "../bridge";
import { BRUSH_TOOL_ORDER } from "../lib/hotkeys";
import type { ActiveTool } from "../lib/hotkeys";
import { shortcutLabel } from "../lib/shortcuts";
import type { ViewMode } from "../webgl/types";
import { ErodeBrushIcon, GlobalErosionIcon } from "./ui/ErosionIcons";
import { PlatesIcon } from "./ui/PlatesIcon";

interface ToolRailProps {
  viewMode: ViewMode;
  activeTool: ActiveTool;
  erosionPopoverOpen: boolean;
  layersPopoverOpen: boolean;
  rightPanelOpen: boolean;
  onSelectTool: (tool: ActiveTool) => void;
  onToggleErosionPopover: () => void;
  /** Starts editing plates; absent for worlds without plates. */
  onEditPlates?: () => void;
  editPlatesDisabled: boolean;
  /** Whether the user is picking the place of a regional map. */
  pickingRegion: boolean;
  regionDisabled: boolean;
  onToggleRegionTool: () => void;
  /** Whether the user is browsing realms. */
  realmsOpen: boolean;
  realmsDisabled: boolean;
  /** Whether the world changed since its realms were made. */
  realmsOutdated: boolean;
  onToggleRealms: () => void;
  onToggleLayersPopover: () => void;
  onToggleRightPanel: () => void;
  onOpenShortcuts: () => void;
}

const BRUSH_ICONS: Record<BrushKind, ReactNode> = {
  raise: <ArrowUpFromLine className="h-4 w-4" />,
  lower: <ArrowDownToLine className="h-4 w-4" />,
  set_altitude: <Equal className="h-4 w-4" />,
  flatten: <Minus className="h-4 w-4" />,
  smooth: <Waves className="h-4 w-4" />,
  mountain_ridge: <Mountain className="h-4 w-4" />,
  erode: <ErodeBrushIcon className="h-4 w-4" />,
};

export const ToolRail = memo(function ToolRail({
  viewMode,
  activeTool,
  erosionPopoverOpen,
  layersPopoverOpen,
  rightPanelOpen,
  onSelectTool,
  onToggleErosionPopover,
  onEditPlates,
  editPlatesDisabled,
  pickingRegion,
  regionDisabled,
  onToggleRegionTool,
  realmsOpen,
  realmsDisabled,
  realmsOutdated,
  onToggleRealms,
  onToggleLayersPopover,
  onToggleRightPanel,
  onOpenShortcuts,
}: ToolRailProps) {
  const is3D = viewMode === "3d";

  return (
    <RailShell label="Editor tools" testId="tool-rail">
      <RailButton
        testId="tool-btn-inspect"
        active={activeTool === "inspect" && !pickingRegion && !realmsOpen}
        label="Inspect & Pan"
        hotkey="V"
        description={is3D ? "Orbit 3D globe & click to inspect" : "Drag to pan, click to inspect"}
        onClick={() => onSelectTool("inspect")}
      >
        <Hand className="h-4 w-4" />
      </RailButton>

      <RailDivider />

      {BRUSH_TOOL_ORDER.map((brush) => (
        <RailButton
          key={brush.kind}
          testId={`tool-btn-${brush.kind}`}
          active={activeTool === brush.kind}
          label={brush.label}
          hotkey={brush.hotkey}
          description={brush.description}
          onClick={() => onSelectTool(brush.kind)}
        >
          {BRUSH_ICONS[brush.kind]}
        </RailButton>
      ))}

      <RailDivider />

      <RailButton
        testId="toggle-erosion-btn"
        active={erosionPopoverOpen}
        subtleActive
        label="Global Erosion"
        hotkey="E"
        description="Run hydraulic & thermal erosion pass across the whole planet"
        onClick={onToggleErosionPopover}
      >
        <GlobalErosionIcon className="h-4 w-4" />
      </RailButton>

      {onEditPlates && (
        <RailButton
          testId="edit-plates-btn"
          active={false}
          disabled={editPlatesDisabled}
          label="Edit Plates"
          hotkey="T"
          description="Add, move, and split plates and continents, then build new terrain from them"
          onClick={onEditPlates}
        >
          <PlatesIcon className="h-4 w-4" />
        </RailButton>
      )}

      <RailDivider />

      <RailButton
        testId="region-tool-btn"
        active={pickingRegion}
        disabled={regionDisabled}
        label="New Regional Map"
        hotkey="R"
        description={
          regionDisabled
            ? `Run simulation first (${shortcutLabel("world.simulate")})`
            : "Frame part of the world and make a detailed map of it"
        }
        onClick={onToggleRegionTool}
      >
        <Scan className="h-4 w-4" />
      </RailButton>

      <RailButton
        testId="realms-tool-btn"
        active={realmsOpen}
        disabled={realmsDisabled}
        marked={realmsOutdated}
        label="Edit Realms"
        hotkey="K"
        description={
          realmsDisabled
            ? `Run simulation first (${shortcutLabel("world.simulate")})`
            : realmsOutdated
              ? "The world changed since its realms were made. Edit them to update"
              : "Generate, rename, and reshape cities, provinces, and realms"
        }
        onClick={onToggleRealms}
      >
        <Crown className="h-4 w-4" />
      </RailButton>

      <RailDivider />

      <RailButton
        testId="toggle-layers-btn"
        active={layersPopoverOpen}
        subtleActive
        label="Layers & Overlays"
        hotkey="L"
        description="Switch data layer and map overlays"
        onClick={onToggleLayersPopover}
      >
        <Layers className="h-4 w-4" />
      </RailButton>

      <RailButton
        testId="toggle-right-panel-btn"
        active={rightPanelOpen}
        subtleActive
        label="Inspector & Planet"
        hotkey="I"
        description="Show or hide cell inspector and planetary knobs"
        onClick={onToggleRightPanel}
      >
        <PanelRight className="h-4 w-4" />
      </RailButton>

      <ShortcutsRailButton testId="shortcuts-help-btn" onClick={onOpenShortcuts} />
    </RailShell>
  );
});

interface RailShellProps {
  label: string;
  testId: string;
  children: ReactNode;
}

/** Column of tool buttons beside a map. */
export function RailShell({ label, testId, children }: RailShellProps) {
  return (
    <Tooltip.Provider delayDuration={250}>
      <nav
        aria-label={label}
        data-testid={testId}
        className="pointer-events-auto flex flex-col items-center gap-1 rounded-md [@media(max-height:740px)]:gap-0.5 border border-line-strong/80 bg-panel/92 p-1.5 shadow-atlas backdrop-blur-md"
      >
        {children}
      </nav>
    </Tooltip.Provider>
  );
}

export function RailDivider() {
  return <div className="my-1 h-px w-5 bg-line [@media(max-height:740px)]:my-0.5" />;
}

export function ShortcutsRailButton({ testId, onClick }: { testId: string; onClick: () => void }) {
  return (
    <RailButton
      testId={testId}
      active={false}
      label="Keyboard Shortcuts"
      hotkey="?"
      description="View all editor hotkeys"
      onClick={onClick}
    >
      <HelpCircle className="h-4 w-4" />
    </RailButton>
  );
}

interface RailButtonProps {
  testId: string;
  active: boolean;
  subtleActive?: boolean;
  disabled?: boolean;
  /** Shows a dot, for something that wants attention. */
  marked?: boolean;
  label: string;
  hotkey: string;
  description: string;
  onClick: () => void;
  children: ReactNode;
}

export function RailButton({
  testId,
  active,
  subtleActive = false,
  disabled = false,
  marked = false,
  label,
  hotkey,
  description,
  onClick,
  children,
}: RailButtonProps) {
  const activeStyle = subtleActive
    ? "bg-hover text-ink ring-1 ring-line-strong"
    : "bg-brass-soft text-brass ring-1 ring-brass-line";

  const button = (
    <button
      type="button"
      data-testid={testId}
      aria-label={label}
      aria-pressed={active}
      disabled={disabled}
      onClick={onClick}
      className={`relative flex h-8 w-8 items-center justify-center rounded-sm transition ${
        active
          ? activeStyle
          : "text-ink-muted hover:bg-hover hover:text-ink"
      } disabled:cursor-not-allowed disabled:opacity-35`}
    >
      {active && !subtleActive && (
        <span
          aria-hidden="true"
          className="absolute top-1.5 bottom-1.5 -left-1.5 w-[2px] rounded-r-xs bg-brass"
        />
      )}
      {children}
      {marked && (
        <span
          aria-hidden="true"
          data-testid={`${testId}-mark`}
          className="absolute top-1 right-1 h-1.5 w-1.5 rounded-full bg-brass"
        />
      )}
    </button>
  );

  return (
    <Tooltip.Root>
      <Tooltip.Trigger asChild>
        {disabled ? <span className="inline-flex cursor-not-allowed">{button}</span> : button}
      </Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Content
          side="right"
          sideOffset={10}
          className="z-50 max-w-56 rounded-md border border-line-strong bg-panel-raised/96 px-2.5 py-1.5 text-xs text-ink shadow-atlas backdrop-blur-md"
        >
          <div className="flex items-center justify-between gap-3 font-medium">
            <span>{label}</span>
            <kbd className="rounded-xs border border-line bg-sunken px-1.5 py-0.5 font-mono text-[10px] text-brass">
              {hotkey}
            </kbd>
          </div>
          <div className="mt-0.5 text-[11px] text-ink-muted">{description}</div>
        </Tooltip.Content>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}
