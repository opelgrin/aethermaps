import { memo } from "react";
import * as Tooltip from "@radix-ui/react-tooltip";
import { Hand, HelpCircle } from "lucide-react";

import { PLATE_TOOL_ORDER } from "../../lib/hotkeys";
import type { PlateTool } from "../../lib/plates";
import { RailButton } from "../ToolRail";
import {
  AddContinentIcon,
  AddPlateIcon,
  JoinPlatesIcon,
  SplitPlateIcon,
} from "../ui/PlateToolIcons";

const TOOL_ICONS = {
  add: AddPlateIcon,
  continent: AddContinentIcon,
  split: SplitPlateIcon,
  join: JoinPlatesIcon,
};

interface PlateToolRailProps {
  tool: PlateTool;
  /** While the terrain is being built. */
  disabled: boolean;
  onToggleTool: (tool: PlateTool) => void;
  onOpenShortcuts: () => void;
}

/** Takes the place of the tool rail while plates are being edited. */
export const PlateToolRail = memo(function PlateToolRail({
  tool,
  disabled,
  onToggleTool,
  onOpenShortcuts,
}: PlateToolRailProps) {
  return (
    <Tooltip.Provider delayDuration={250}>
      <nav
        aria-label="Plate tools"
        data-testid="plate-tool-rail"
        className="pointer-events-auto flex flex-col items-center gap-1 rounded-md border border-line-strong/80 bg-panel/92 p-1.5 shadow-atlas backdrop-blur-md"
      >
        <RailButton
          testId="plate-tool-select"
          active={tool === "select"}
          label="Select Plates"
          hotkey="V"
          description="Click a plate to change it, or a line to see what happens there"
          onClick={() => {
            if (tool !== "select") onToggleTool("select");
          }}
        >
          <Hand className="h-4 w-4" />
        </RailButton>
        {PLATE_TOOL_ORDER.map(({ tool: id, label, hotkey, description }) => {
          const Icon = TOOL_ICONS[id];
          return (
            <RailButton
              key={id}
              testId={`plate-tool-${id}`}
              active={tool === id}
              disabled={disabled}
              label={label}
              hotkey={hotkey}
              description={description}
              onClick={() => onToggleTool(id)}
            >
              <Icon className="h-4 w-4" />
            </RailButton>
          );
        })}
        <div className="my-1 h-px w-5 bg-line" />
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
