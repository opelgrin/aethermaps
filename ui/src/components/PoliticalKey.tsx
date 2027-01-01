import { memo, type ReactNode } from "react";

import { CITY_SYMBOL_RGB, FLOODED_CITY_RGB } from "../lib/citySymbols";
import { cssRgb } from "../lib/colorscales";
import {
  MAIN_ROAD_RGB,
  RIVER_ROUTE_RGB,
  ROAD_RGB,
  SEA_ROUTE_RGB,
} from "../lib/palette.generated";
import { KeyPanel } from "./KeyPanel";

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
  { label: "Capital", role: "capital", size: "h-2.5 w-2.5" },
  { label: "Seat", role: "seat", size: "h-2 w-2" },
  { label: "City", role: "city", size: "h-1.5 w-1.5" },
] as const;
const SETTLEMENT_ITEMS = [
  { label: "Town", role: "town", size: "h-[5px] w-[5px]" },
  { label: "Village", role: "village", size: "h-[5px] w-[5px]" },
  { label: "Hamlet", role: "hamlet", size: "h-1 w-1" },
] as const;

const ROUTE_ITEMS = [
  { label: "Main road", rgb: MAIN_ROAD_RGB, kind: "thick" },
  { label: "Road", rgb: ROAD_RGB, kind: "thin" },
  { label: "River route", rgb: RIVER_ROUTE_RGB, kind: "thin" },
  { label: "Sea route", rgb: SEA_ROUTE_RGB, kind: "dashed" },
] as const;
const TRACK_ITEM = { label: "Track", rgb: ROAD_RGB, kind: "dashed" } as const;
/** Lines take the text colour, as a background or as a border. */
const ROUTE_CLASS = {
  thick: "h-[2px] rounded-full bg-current",
  thin: "h-[1.25px] rounded-full bg-current",
  dashed: "border-t-[1.5px] border-dashed border-current",
};

function KeyRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <li className="flex items-center gap-1.5">
      {children}
      <span className="leading-tight text-ink-muted">{label}</span>
    </li>
  );
}

function CityRow({ label, dot, style }: { label: string; dot: string; style: React.CSSProperties }) {
  return (
    <KeyRow label={label}>
      <span className="flex h-3 w-3 shrink-0 items-center justify-center">
        <span aria-hidden="true" className={`${dot} rounded-full`} style={style} />
      </span>
    </KeyRow>
  );
}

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
    <KeyPanel title="Map Key" testId="political-key" widthClass="w-52" open={open} onToggle={onToggle}>
      <div className="flex flex-col gap-1.5 border-t border-line px-2.5 py-1.5">
        {showCities && (
          <ul className="grid grid-cols-2 gap-x-2 gap-y-1">
            {[...CITY_ITEMS, ...(regional ? SETTLEMENT_ITEMS : [])].map(({ label, role, size }) => (
              <CityRow
                key={role}
                label={label}
                dot={size}
                style={{
                  backgroundColor: cssRgb(CITY_SYMBOL_RGB[role].fill),
                  boxShadow: `0 0 0 1px ${cssRgb(CITY_SYMBOL_RGB[role].edge)}`,
                }}
              />
            ))}
            {hasFloodedCities && (
              <CityRow
                label="Flooded"
                dot="h-2 w-2 border-[1.5px]"
                style={{ borderColor: cssRgb(FLOODED_CITY_RGB) }}
              />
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
              <KeyRow key={label} label={label}>
                <span
                  aria-hidden="true"
                  className={`w-3 shrink-0 ${ROUTE_CLASS[kind]}`}
                  style={{ color: cssRgb(rgb) }}
                />
              </KeyRow>
            ))}
          </ul>
        )}
      </div>
    </KeyPanel>
  );
});
