import { memo } from "react";
import * as Tooltip from "@radix-ui/react-tooltip";
import { CirclePlus, Hand, HelpCircle } from "lucide-react";

import { RailButton } from "../ToolRail";

interface PlateToolRailProps {
  adding: boolean;
  /** While the terrain is being built. */
  disabled: boolean;
  onToggleAdding: () => void;
  onOpenShortcuts: () => void;
}

/** Takes the place of the tool rail while plates are being edited. */
export const PlateToolRail = memo(function PlateToolRail({
  adding,
  disabled,
  onToggleAdding,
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
          active={!adding}
          label="Select Plates"
          hotkey="V"
          description="Click a plate to change it, or a line to see what happens there"
          onClick={() => {
            if (adding) onToggleAdding();
          }}
        >
          <Hand className="h-4 w-4" />
        </RailButton>
        <RailButton
          testId="plate-tool-add"
          active={adding}
          disabled={disabled}
          label="Add Ocean Plate"
          hotkey="A"
          description="Click open ocean to split off a new plate there"
          onClick={onToggleAdding}
        >
          <CirclePlus className="h-4 w-4" />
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
