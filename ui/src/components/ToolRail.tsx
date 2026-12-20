import { memo } from "react";
import type { ReactNode } from "react";
import * as Tooltip from "@radix-ui/react-tooltip";
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Equal,
  Hand,
  HelpCircle,
  Minus,
  Mountain,
  PanelLeft,
  PanelRight,
  Waves,
} from "lucide-react";

import type { BrushKind } from "../bridge";
import { BRUSH_TOOL_ORDER } from "../lib/hotkeys";
import type { ActiveTool } from "../lib/hotkeys";
import type { ViewMode } from "../webgl/types";

interface ToolRailProps {
  viewMode: ViewMode;
  activeTool: ActiveTool;
  leftPanelOpen: boolean;
  rightPanelOpen: boolean;
  onSelectTool: (tool: ActiveTool) => void;
  onToggleLeftPanel: () => void;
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
};

export const ToolRail = memo(function ToolRail({
  viewMode,
  activeTool,
  leftPanelOpen,
  rightPanelOpen,
  onSelectTool,
  onToggleLeftPanel,
  onToggleRightPanel,
  onOpenShortcuts,
}: ToolRailProps) {
  const is3D = viewMode === "3d";

  return (
    <Tooltip.Provider delayDuration={250}>
      <nav
        aria-label="Editor tools"
        data-testid="tool-rail"
        className="pointer-events-auto flex flex-col items-center gap-1 rounded-xl border border-slate-700/70 bg-slate-950/82 p-1.5 shadow-2xl backdrop-blur-md"
      >
        <RailButton
          testId="tool-btn-inspect"
          active={activeTool === "inspect" || is3D}
          label="Inspect & Pan"
          hotkey="V"
          description={is3D ? "Orbit 3D globe & click to inspect" : "Drag to pan, click to inspect"}
          onClick={() => onSelectTool("inspect")}
        >
          <Hand className="h-4 w-4" />
        </RailButton>

        <div className="my-1 h-px w-6 bg-slate-800" />

        {BRUSH_TOOL_ORDER.map((brush) => (
          <RailButton
            key={brush.kind}
            testId={`tool-btn-${brush.kind}`}
            active={!is3D && activeTool === brush.kind}
            disabled={is3D}
            label={brush.label}
            hotkey={brush.hotkey}
            description={is3D ? "Switch to 2D Map to sculpt terrain" : brush.description}
            onClick={() => onSelectTool(brush.kind)}
          >
            {BRUSH_ICONS[brush.kind]}
          </RailButton>
        ))}

        <div className="my-1 h-px w-6 bg-slate-800" />

        <RailButton
          testId="toggle-left-panel-btn"
          active={leftPanelOpen}
          subtleActive
          label="Layers & Planet Panel"
          hotkey="L"
          description="Show or hide map layers and planetary controls"
          onClick={onToggleLeftPanel}
        >
          <PanelLeft className="h-4 w-4" />
        </RailButton>

        <RailButton
          testId="toggle-right-panel-btn"
          active={rightPanelOpen}
          subtleActive
          label="Cell Inspector Panel"
          hotkey="I"
          description="Show or hide cell telemetry and climograph"
          onClick={onToggleRightPanel}
        >
          <PanelRight className="h-4 w-4" />
        </RailButton>

        <RailButton
          testId="shortcuts-help-btn"
          active={false}
          label="Keyboard Shortcuts"
          hotkey="?"
          description="View all editor hotkeys"
          onClick={onOpenShortcuts}
        >
          <HelpCircle className="h-4 w-4" />
        </RailButton>
      </nav>
    </Tooltip.Provider>
  );
});

interface RailButtonProps {
  testId: string;
  active: boolean;
  subtleActive?: boolean;
  disabled?: boolean;
  label: string;
  hotkey: string;
  description: string;
  onClick: () => void;
  children: ReactNode;
}

function RailButton({
  testId,
  active,
  subtleActive = false,
  disabled = false,
  label,
  hotkey,
  description,
  onClick,
  children,
}: RailButtonProps) {
  const activeStyle = subtleActive
    ? "bg-slate-800 text-sky-300 ring-1 ring-slate-700"
    : "bg-sky-500/20 text-sky-300 ring-1 ring-sky-500/50";

  return (
    <Tooltip.Root>
      <Tooltip.Trigger asChild>
        <button
          type="button"
          data-testid={testId}
          aria-label={label}
          aria-pressed={active}
          disabled={disabled}
          onClick={onClick}
          className={`flex h-8 w-8 items-center justify-center rounded-lg transition ${
            active
              ? activeStyle
              : "text-slate-400 hover:bg-slate-800/80 hover:text-slate-100"
          } disabled:cursor-not-allowed disabled:opacity-35`}
        >
          {children}
        </button>
      </Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Content
          side="right"
          sideOffset={10}
          className="z-50 max-w-56 rounded-lg border border-slate-700 bg-slate-900/95 px-2.5 py-1.5 text-xs text-slate-100 shadow-xl backdrop-blur-md"
        >
          <div className="flex items-center justify-between gap-3 font-medium">
            <span>{label}</span>
            <kbd className="rounded border border-slate-700 bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-sky-300">
              {hotkey}
            </kbd>
          </div>
          <div className="mt-0.5 text-[11px] text-slate-400">{description}</div>
        </Tooltip.Content>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}
