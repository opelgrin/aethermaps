import { memo } from "react";
import * as Tooltip from "@radix-ui/react-tooltip";
import { Hand, HelpCircle } from "lucide-react";

import type { PlateTool } from "../../hooks/usePlateEditor";
import { RailButton } from "../ToolRail";
import {
  AddContinentIcon,
  AddPlateIcon,
  JoinPlatesIcon,
  SplitPlateIcon,
} from "../ui/PlateToolIcons";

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
        <RailButton
          testId="plate-tool-add"
          active={tool === "add"}
          disabled={disabled}
          label="Add Ocean Plate"
          hotkey="A"
          description="Click open ocean to split off a new plate there"
          onClick={() => onToggleTool("add")}
        >
          <AddPlateIcon className="h-4 w-4" />
        </RailButton>
        <RailButton
          testId="plate-tool-continent"
          active={tool === "continent"}
          disabled={disabled}
          label="Paint Continent"
          hotkey="C"
          description="Paint where land goes, or click for a round continent. Paint on from its coast to extend it"
          onClick={() => onToggleTool("continent")}
        >
          <AddContinentIcon className="h-4 w-4" />
        </RailButton>
        <RailButton
          testId="plate-tool-split"
          active={tool === "split"}
          disabled={disabled}
          label="Split Plate"
          hotkey="S"
          description="Drag a line across a plate to break it in two, continent and all"
          onClick={() => onToggleTool("split")}
        >
          <SplitPlateIcon className="h-4 w-4" />
        </RailButton>
        <RailButton
          testId="plate-tool-join"
          active={tool === "join"}
          disabled={disabled}
          label="Join Plates"
          hotkey="J"
          description="Click two neighbouring plates to make them one"
          onClick={() => onToggleTool("join")}
        >
          <JoinPlatesIcon className="h-4 w-4" />
        </RailButton>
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
