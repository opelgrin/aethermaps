import { memo } from "react";
import { X } from "lucide-react";

import type { RegionMeta } from "../../bridge";
import type { RegionMap } from "../../hooks/useRegionMap";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import type { RealmsPick, RegionalPick } from "../../lib/realmSelection";
import { formatCellSize, formatFrameSize } from "../../lib/units";
import { CellReport } from "../CellReport";
import { RegionPoliticalInspector } from "./RegionPoliticalInspector";

interface RegionInspectorPanelProps {
  widthPx: number;
  region: RegionMeta;
  map: RegionMap;
  onLocate: (pick: RegionalPick) => void;
  onEditOnWorldMap: (pick: RealmsPick) => void;
  onClose: () => void;
}

/** Read-only facts about a regional map, and about the selection or else the clicked cell. */
export const RegionInspectorPanel = memo(function RegionInspectorPanel({
  widthPx,
  region,
  map,
  onLocate,
  onEditOnWorldMap,
  onClose,
}: RegionInspectorPanelProps) {
  const units = useUnitSystem();
  const { guide, regionRealms, selection, report, month, pickMonth } = map;
  return (
    <aside
      aria-label="Regional map inspector"
      data-testid="region-inspector"
      style={{ width: widthPx }}
      className="pointer-events-auto absolute top-3 right-3 bottom-3 flex flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 text-xs shadow-atlas backdrop-blur-md"
    >
      <div className="flex items-start justify-between gap-2 border-b border-line px-3 py-2">
        <div className="min-w-0">
          <h2 className="truncate text-[13px] font-semibold text-ink">{region.name}</h2>
          <div className="mt-0.5 font-mono text-[10px] text-ink-muted">
            {formatFrameSize(region.width_km, region.height_km, units)} ·{" "}
            {formatCellSize(region.cell_m, units)} cells
          </div>
        </div>
        <button
          type="button"
          title="Collapse panel (I)"
          onClick={onClose}
          className="rounded-xs p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>
      <div style={{ scrollbarGutter: "stable" }} className="min-h-0 flex-1 overflow-y-auto p-3">
        {guide && regionRealms && selection ? (
          <RegionPoliticalInspector
            guide={guide}
            realms={regionRealms}
            selection={selection}
            climate={report}
            selectedMonth={month}
            onSelectMonth={pickMonth}
            onSelect={map.select}
            onLocate={onLocate}
            onEditSettlements={map.enterEditRealms}
            onEditOnWorldMap={onEditOnWorldMap}
          />
        ) : report ? (
          <CellReport
            regional
            inspection={report}
            selectedMonth={month}
            lastSelectedMonth={map.lastMonth}
            onSelectMonth={pickMonth}
          />
        ) : (
          <p className="leading-relaxed text-ink-muted">
            {map.isPoliticalLayer
              ? "Click a city or settlement to see what it is, or land to see its realm, and then its province."
              : "Click a city or settlement to see what it is, or anywhere else to see the height, climate, and water of that place."}
          </p>
        )}
      </div>
    </aside>
  );
});
