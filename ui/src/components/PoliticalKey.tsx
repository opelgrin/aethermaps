import { memo } from "react";
import { ChevronDown } from "lucide-react";

import { cssRgb } from "../lib/colorscales";
import {
  CAPITAL_RGB,
  CITY_OUTLINE_RGB,
  CITY_RGB,
  MAIN_ROAD_RGB,
  RIVER_ROUTE_RGB,
  ROAD_RGB,
  SEA_ROUTE_RGB,
  SEAT_RGB,
} from "../lib/palette.generated";

export interface PoliticalKeyProps {
  showCities: boolean;
  showRoutes: boolean;
  hasFloodedCities: boolean;
  /** Whether the map has settlements and roads of its own, as regional maps do. */
  regional?: boolean;
  open: boolean;
  onToggle: () => void;
}

const CITY_ITEMS = [
  { label: "Capital", rgb: CAPITAL_RGB, edge: CITY_OUTLINE_RGB, size: "h-2.5 w-2.5" },
  { label: "Seat", rgb: SEAT_RGB, edge: CITY_OUTLINE_RGB, size: "h-2 w-2" },
  { label: "City", rgb: CITY_RGB, edge: CITY_OUTLINE_RGB, size: "h-1.5 w-1.5" },
] as const;
const SETTLEMENT_ITEMS = [
  { label: "Town", rgb: CITY_RGB, edge: CITY_OUTLINE_RGB, size: "h-[5px] w-[5px]" },
  { label: "Village", rgb: CITY_OUTLINE_RGB, edge: CITY_RGB, size: "h-[5px] w-[5px]" },
  { label: "Hamlet", rgb: CITY_OUTLINE_RGB, edge: CITY_RGB, size: "h-1 w-1" },
] as const;

const ROUTE_ITEMS = [
  { label: "Main road", rgb: MAIN_ROAD_RGB, kind: "thick" },
  { label: "Road", rgb: ROAD_RGB, kind: "thin" },
  { label: "River route", rgb: RIVER_ROUTE_RGB, kind: "thin" },
  { label: "Sea route", rgb: SEA_ROUTE_RGB, kind: "dashed" },
] as const;
const TRACK_ITEM = { label: "Track", rgb: ROAD_RGB, kind: "dashed" } as const;

/** Compact legend for political city symbols and route lines on the map. */
export const PoliticalKey = memo(function PoliticalKey({
  showCities,
  showRoutes,
  hasFloodedCities,
  regional = false,
  open,
  onToggle,
}: PoliticalKeyProps) {
  return (
    <div
      data-testid="political-key"
      className="flex w-52 flex-col overflow-hidden rounded-md border border-line-strong/80 bg-panel/92 text-[11px] text-ink shadow-atlas backdrop-blur-md"
    >
      <button
        type="button"
        data-testid="political-key-toggle"
        aria-expanded={open}
        onClick={onToggle}
        className="flex items-center justify-between gap-3 px-2.5 py-1.5 text-[10px] font-semibold tracking-[0.14em] text-ink-muted uppercase transition hover:bg-hover hover:text-ink"
      >
        <span>Map Key</span>
        <ChevronDown
          className={`h-3 w-3 transition-transform duration-150 ${open ? "" : "rotate-180"}`}
        />
      </button>

      {open && (
        <div className="flex flex-col gap-1.5 border-t border-line px-2.5 py-1.5">
          {showCities && (
            <ul className="grid grid-cols-2 gap-x-2 gap-y-1">
              {[...CITY_ITEMS, ...(regional ? SETTLEMENT_ITEMS : [])].map(({ label, rgb, edge, size }) => (
                <li key={label} className="flex items-center gap-1.5">
                  <span className="flex h-3 w-3 shrink-0 items-center justify-center">
                    <span
                      aria-hidden="true"
                      className={`${size} rounded-full`}
                      style={{
                        backgroundColor: cssRgb(rgb),
                        boxShadow: `0 0 0 1px ${cssRgb(edge)}`,
                      }}
                    />
                  </span>
                  <span className="leading-tight text-ink-muted">{label}</span>
                </li>
              ))}
              {hasFloodedCities && (
                <li className="flex items-center gap-1.5">
                  <span className="flex h-3 w-3 shrink-0 items-center justify-center">
                    <span
                      aria-hidden="true"
                      className="h-2 w-2 rounded-full border-[1.5px]"
                      style={{ borderColor: cssRgb(RIVER_ROUTE_RGB) }}
                    />
                  </span>
                  <span className="leading-tight text-ink-muted">Flooded</span>
                </li>
              )}
            </ul>
          )}
          {showRoutes && (
            <ul
              className={`grid grid-cols-2 gap-x-2 gap-y-1 ${
                showCities ? "border-t border-line pt-1.5" : ""
              }`}
            >
              {[...ROUTE_ITEMS, ...(regional ? [TRACK_ITEM] : [])].map(({ label, rgb, kind }) => (
                <li key={label} className="flex items-center gap-1.5">
                  <span
                    aria-hidden="true"
                    className={`w-3 shrink-0 ${
                      kind === "dashed"
                        ? "border-t-[1.5px] border-dashed"
                        : kind === "thick"
                          ? "h-[2px] rounded-full"
                          : "h-[1.25px] rounded-full"
                    }`}
                    style={
                      kind === "dashed"
                        ? { borderColor: cssRgb(rgb) }
                        : { backgroundColor: cssRgb(rgb) }
                    }
                  />
                  <span className="leading-tight text-ink-muted">{label}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
});
