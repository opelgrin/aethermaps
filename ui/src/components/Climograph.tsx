import { memo, useMemo, useState } from "react";

import { MONTH_LABELS } from "../lib/colorscales";

interface ClimographProps {
  monthlyTempC: readonly number[];
  monthlyPrecipMm: readonly number[];
  selectedMonth: number | null;
  isLand: boolean;
  onSelectMonth: (month: number | null) => void;
}

const CHART_W = 236;
const CHART_H = 118;
const PAD_LEFT = 26;
const PAD_RIGHT = 28;
const PAD_TOP = 10;
const PAD_BOTTOM = 18;
const PLOT_W = CHART_W - PAD_LEFT - PAD_RIGHT;
const PLOT_H = CHART_H - PAD_TOP - PAD_BOTTOM;

/**
 * Compact Walter-Lieth style annual climograph:
 * - Sky-blue monthly precipitation bars (right axis, mm/month)
 * - Amber-coral monthly temperature line (left axis, °C) with 0 °C freezing reference
 * - Bidirectional sync with the editor's active month timeline (click a month to scrub)
 */
export const Climograph = memo(function Climograph({
  monthlyTempC,
  monthlyPrecipMm,
  selectedMonth,
  isLand,
  onSelectMonth,
}: ClimographProps) {
  const [hoveredMonth, setHoveredMonth] = useState<number | null>(null);

  const layout = useMemo(() => {
    if (monthlyTempC.length !== 12 || monthlyPrecipMm.length !== 12) {
      return null;
    }
    const minT = Math.min(...monthlyTempC);
    const maxT = Math.max(...monthlyTempC);
    const tMinBound = Math.min(-10, Math.floor((minT - 4) / 10) * 10);
    const tMaxBound = Math.max(30, Math.ceil((maxT + 4) / 10) * 10);
    const tSpan = Math.max(tMaxBound - tMinBound, 10);

    const maxP = Math.max(...monthlyPrecipMm, 50);
    const pMaxBound = Math.ceil(maxP / 50) * 50;

    const colW = PLOT_W / 12;
    const xForMonth = (m: number) => PAD_LEFT + (m + 0.5) * colW;
    const yForTemp = (t: number) => PAD_TOP + (1 - (t - tMinBound) / tSpan) * PLOT_H;
    const yForPrecip = (p: number) => PAD_TOP + (1 - Math.max(0, p) / pMaxBound) * PLOT_H;

    const linePoints = monthlyTempC
      .map((t, m) => `${xForMonth(m).toFixed(1)},${yForTemp(t).toFixed(1)}`)
      .join(" ");

    const zeroY = tMinBound <= 0 && tMaxBound >= 0 ? yForTemp(0) : null;
    return {
      tMinBound,
      tMaxBound,
      pMaxBound,
      colW,
      xForMonth,
      yForTemp,
      yForPrecip,
      linePoints,
      zeroY,
    };
  }, [monthlyTempC, monthlyPrecipMm]);

  if (!layout) {
    return null;
  }

  const { tMinBound, tMaxBound, pMaxBound, colW, xForMonth, yForTemp, yForPrecip, linePoints, zeroY } =
    layout;
  const focusMonth = hoveredMonth ?? selectedMonth;
  const focusTemp = focusMonth !== null ? (monthlyTempC[focusMonth] ?? null) : null;
  const focusPrecip = focusMonth !== null ? (monthlyPrecipMm[focusMonth] ?? null) : null;

  return (
    <div
      data-testid="cell-climograph"
      className="flex flex-col gap-1.5 rounded-lg border border-slate-800 bg-slate-950/75 p-2.5"
    >
      <div className="flex h-4 items-center justify-between gap-2 text-[10px] whitespace-nowrap">
        <span className="shrink-0 font-semibold tracking-wider text-slate-400 uppercase">
          {isLand ? "Climograph" : "SST & Precip"}
        </span>
        {focusMonth !== null && focusTemp !== null && focusPrecip !== null ? (
          <span
            data-testid="climograph-focus-readout"
            className="truncate font-mono text-[10px] text-sky-300 tabular-nums"
          >
            {MONTH_LABELS[focusMonth]}: {focusTemp.toFixed(1)}°C · {Math.round(focusPrecip)}mm
          </span>
        ) : (
          <span className="truncate font-mono text-[10px] text-slate-500">Click bar for month</span>
        )}
      </div>

      <svg
        viewBox={`0 0 ${CHART_W} ${CHART_H}`}
        className="h-auto w-full select-none"
        role="img"
        aria-label="Monthly temperature and precipitation climograph"
      >
        {/* Horizontal reference grid */}
        <line
          x1={PAD_LEFT}
          x2={PAD_LEFT + PLOT_W}
          y1={PAD_TOP}
          y2={PAD_TOP}
          stroke="rgba(148,163,184,0.14)"
          strokeWidth="0.75"
        />
        <line
          x1={PAD_LEFT}
          x2={PAD_LEFT + PLOT_W}
          y1={PAD_TOP + PLOT_H}
          y2={PAD_TOP + PLOT_H}
          stroke="rgba(148,163,184,0.28)"
          strokeWidth="0.75"
        />

        {/* 0 °C freezing reference line */}
        {zeroY !== null && (
          <line
            x1={PAD_LEFT}
            x2={PAD_LEFT + PLOT_W}
            y1={zeroY}
            y2={zeroY}
            stroke="rgba(125,211,252,0.35)"
            strokeWidth="0.75"
            strokeDasharray="2.5 2.5"
          />
        )}

        {/* Active / hovered month column highlight */}
        {focusMonth !== null && (
          <rect
            x={PAD_LEFT + focusMonth * colW}
            y={PAD_TOP}
            width={colW}
            height={PLOT_H}
            fill="rgba(56,189,248,0.12)"
            rx="1.5"
          />
        )}

        {/* Precipitation bars */}
        {monthlyPrecipMm.map((p, m) => {
          const barTop = yForPrecip(p);
          const barH = Math.max(0, PAD_TOP + PLOT_H - barTop);
          const isSelected = selectedMonth === m;
          const isHovered = hoveredMonth === m;
          return (
            <rect
              key={`p-${MONTH_LABELS[m]}`}
              x={PAD_LEFT + m * colW + 2.2}
              y={barTop}
              width={Math.max(2, colW - 4.4)}
              height={barH}
              rx="1"
              fill={
                isSelected
                  ? "rgba(56,189,248,0.88)"
                  : isHovered
                    ? "rgba(56,189,248,0.72)"
                    : "rgba(56,189,248,0.42)"
              }
            />
          );
        })}

        {/* Temperature curve */}
        <polyline
          fill="none"
          stroke="#fb923c"
          strokeWidth="1.75"
          strokeLinejoin="round"
          strokeLinecap="round"
          points={linePoints}
        />

        {/* Temperature monthly vertices */}
        {monthlyTempC.map((t, m) => {
          const isFocus = focusMonth === m;
          return (
            <circle
              key={`t-${MONTH_LABELS[m]}`}
              cx={xForMonth(m)}
              cy={yForTemp(t)}
              r={isFocus ? 2.8 : 1.5}
              fill={isFocus ? "#fef3c7" : "#fb923c"}
              stroke={isFocus ? "#f97316" : "none"}
              strokeWidth={isFocus ? 1.2 : 0}
            />
          );
        })}

        {/* Left axis labels (°C) */}
        <text
          x={PAD_LEFT - 3}
          y={PAD_TOP + 3}
          textAnchor="end"
          fontSize="7"
          fill="#fb923c"
          fontFamily="ui-monospace, monospace"
        >
          {tMaxBound}°
        </text>
        {zeroY !== null && (
          <text
            x={PAD_LEFT - 3}
            y={zeroY + 2.5}
            textAnchor="end"
            fontSize="6.5"
            fill="#7dd3fc"
            fontFamily="ui-monospace, monospace"
          >
            0°
          </text>
        )}
        <text
          x={PAD_LEFT - 3}
          y={PAD_TOP + PLOT_H}
          textAnchor="end"
          fontSize="7"
          fill="#94a3b8"
          fontFamily="ui-monospace, monospace"
        >
          {tMinBound}°
        </text>

        {/* Right axis labels (mm/mo) */}
        <text
          x={PAD_LEFT + PLOT_W + 3}
          y={PAD_TOP + 3}
          textAnchor="start"
          fontSize="7"
          fill="#38bdf8"
          fontFamily="ui-monospace, monospace"
        >
          {pMaxBound}
        </text>
        <text
          x={PAD_LEFT + PLOT_W + 3}
          y={PAD_TOP + PLOT_H}
          textAnchor="start"
          fontSize="7"
          fill="#64748b"
          fontFamily="ui-monospace, monospace"
        >
          mm
        </text>

        {/* Month initials + interactive hit targets */}
        {MONTH_LABELS.map((label, m) => {
          const isFocus = focusMonth === m;
          return (
            <g key={`hit-${label}`}>
              <text
                x={xForMonth(m)}
                y={CHART_H - 4}
                textAnchor="middle"
                fontSize="7"
                fontWeight={isFocus ? 700 : 500}
                fill={isFocus ? "#38bdf8" : "#94a3b8"}
              >
                {label[0]}
              </text>
              <rect
                data-testid={`climograph-month-${m}`}
                x={PAD_LEFT + m * colW}
                y={PAD_TOP}
                width={colW}
                height={PLOT_H + PAD_BOTTOM}
                fill="transparent"
                className="cursor-pointer"
                onMouseEnter={() => setHoveredMonth(m)}
                onMouseLeave={() => setHoveredMonth(null)}
                onClick={() => onSelectMonth(selectedMonth === m ? null : m)}
              />
            </g>
          );
        })}
      </svg>

      <div className="flex items-center justify-between text-[10px] text-slate-500">
        <span className="flex items-center gap-1">
          <span className="inline-block h-1.5 w-2.5 rounded-full bg-orange-400" />
          Temp (°C)
        </span>
        <span className="flex items-center gap-1">
          <span className="inline-block h-2 w-2 rounded-xs bg-sky-400/75" />
          Precip (mm/mo)
        </span>
      </div>
    </div>
  );
});
