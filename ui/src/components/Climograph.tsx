import { memo, useMemo, useState } from "react";

import { MONTH_LABELS } from "../lib/colorscales";
import { useUnitSystem } from "../hooks/useUnitSystem";
import {
  cToF,
  formatPrecip,
  formatTemp,
  mmToIn,
  precipUnit,
  tempUnit,
} from "../lib/units";

interface ClimographProps {
  monthlyTempC: readonly number[];
  monthlyPrecipMm: readonly number[];
  selectedMonth: number | null;
  isLand: boolean;
  onSelectMonth: (month: number | null) => void;
}

const CHART_W = 236;
const CHART_H = 118;
const PAD_LEFT = 28;
const PAD_RIGHT = 28;
const PAD_TOP = 10;
const PAD_BOTTOM = 18;
const PLOT_W = CHART_W - PAD_LEFT - PAD_RIGHT;
const PLOT_H = CHART_H - PAD_TOP - PAD_BOTTOM;

/**
 * Compact Walter-Lieth style annual climograph rendered strictly with theme CSS tokens:
 * - Muted slate-blue monthly precipitation bars (right axis, mm/month)
 * - Muted terracotta monthly temperature line (left axis, °C) with 0 °C freezing reference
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
  const unitSystem = useUnitSystem();
  const isImperial = unitSystem === "imperial";

  const layout = useMemo(() => {
    if (monthlyTempC.length !== 12 || monthlyPrecipMm.length !== 12) {
      return null;
    }
    const displayTemps = isImperial ? monthlyTempC.map(cToF) : monthlyTempC;
    const displayPrecips = isImperial ? monthlyPrecipMm.map(mmToIn) : monthlyPrecipMm;

    const minT = Math.min(...displayTemps);
    const maxT = Math.max(...displayTemps);
    const tMinBound = isImperial
      ? Math.min(10, Math.floor((minT - 5) / 20) * 20)
      : Math.min(-10, Math.floor((minT - 4) / 10) * 10);
    const tMaxBound = isImperial
      ? Math.max(90, Math.ceil((maxT + 5) / 20) * 20)
      : Math.max(30, Math.ceil((maxT + 4) / 10) * 10);
    const tSpan = Math.max(tMaxBound - tMinBound, isImperial ? 20 : 10);

    const maxP = Math.max(...displayPrecips, isImperial ? 2 : 50);
    const pMaxBound = isImperial ? Math.ceil(maxP / 2) * 2 : Math.ceil(maxP / 50) * 50;

    const colW = PLOT_W / 12;
    const xForMonth = (m: number) => PAD_LEFT + (m + 0.5) * colW;
    const yForTemp = (t: number) => PAD_TOP + (1 - (t - tMinBound) / tSpan) * PLOT_H;
    const yForPrecip = (p: number) => PAD_TOP + (1 - Math.max(0, p) / pMaxBound) * PLOT_H;

    const linePoints = displayTemps
      .map((t, m) => `${xForMonth(m).toFixed(1)},${yForTemp(t).toFixed(1)}`)
      .join(" ");

    const freezingVal = isImperial ? 32 : 0;
    const zeroY =
      tMinBound <= freezingVal && tMaxBound >= freezingVal ? yForTemp(freezingVal) : null;
    return {
      displayTemps,
      displayPrecips,
      tMinBound,
      tMaxBound,
      pMaxBound,
      freezingVal,
      colW,
      xForMonth,
      yForTemp,
      yForPrecip,
      linePoints,
      zeroY,
    };
  }, [monthlyTempC, monthlyPrecipMm, isImperial]);

  if (!layout) {
    return null;
  }

  const {
    displayTemps,
    displayPrecips,
    tMinBound,
    tMaxBound,
    pMaxBound,
    freezingVal,
    colW,
    xForMonth,
    yForTemp,
    yForPrecip,
    linePoints,
    zeroY,
  } = layout;
  const focusMonth = hoveredMonth ?? selectedMonth;
  const focusTempC = focusMonth !== null ? (monthlyTempC[focusMonth] ?? null) : null;
  const focusPrecipMm = focusMonth !== null ? (monthlyPrecipMm[focusMonth] ?? null) : null;

  return (
    <div
      data-testid="cell-climograph"
      className="flex flex-col gap-1.5 rounded-sm border border-line bg-sunken/75 p-2.5"
    >
      <div className="flex h-4 items-center justify-between gap-2 text-[10px] whitespace-nowrap">
        <span className="shrink-0 font-semibold tracking-[0.14em] text-ink-subtle uppercase">
          {isLand ? "Climograph" : "SST & Precip"}
        </span>
        {focusMonth !== null && focusTempC !== null && focusPrecipMm !== null ? (
          <span
            data-testid="climograph-focus-readout"
            className="truncate font-mono text-[10px] text-brass tabular-nums"
          >
            {MONTH_LABELS[focusMonth]}:{" "}
            {formatTemp(focusTempC, unitSystem, { space: false })} ·{" "}
            {formatPrecip(focusPrecipMm, unitSystem, { space: false })}
          </span>
        ) : (
          <span className="truncate font-mono text-[10px] text-ink-subtle">
            Click bar for month
          </span>
        )}
      </div>

      <svg
        viewBox={`0 0 ${CHART_W} ${CHART_H}`}
        className="h-auto w-full select-none"
        role="img"
        aria-label="Monthly temperature and precipitation climograph"
      >
        {/* Fine drafting reference rules */}
        <line
          x1={PAD_LEFT}
          x2={PAD_LEFT + PLOT_W}
          y1={PAD_TOP}
          y2={PAD_TOP}
          stroke="var(--aether-line)"
          strokeOpacity="0.65"
          strokeWidth="0.75"
        />
        <line
          x1={PAD_LEFT}
          x2={PAD_LEFT + PLOT_W}
          y1={PAD_TOP + PLOT_H}
          y2={PAD_TOP + PLOT_H}
          stroke="var(--aether-line-strong)"
          strokeWidth="0.75"
        />

        {/* 0 °C freezing reference line */}
        {zeroY !== null && (
          <line
            x1={PAD_LEFT}
            x2={PAD_LEFT + PLOT_W}
            y1={zeroY}
            y2={zeroY}
            stroke="var(--aether-verdigris)"
            strokeOpacity="0.55"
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
            fill="var(--aether-brass)"
            fillOpacity="0.12"
            rx="1"
          />
        )}

        {/* Precipitation bars */}
        {displayPrecips.map((p, m) => {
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
              rx="0.75"
              fill="var(--aether-precip)"
              fillOpacity={isSelected ? 0.92 : isHovered ? 0.76 : 0.45}
            />
          );
        })}

        {/* Temperature curve */}
        <polyline
          fill="none"
          stroke="var(--aether-terracotta)"
          strokeWidth="1.75"
          strokeLinejoin="round"
          strokeLinecap="round"
          points={linePoints}
        />

        {/* Temperature monthly vertices */}
        {displayTemps.map((t, m) => {
          const isFocus = focusMonth === m;
          return (
            <circle
              key={`t-${MONTH_LABELS[m]}`}
              cx={xForMonth(m)}
              cy={yForTemp(t)}
              r={isFocus ? 2.8 : 1.5}
              fill={isFocus ? "var(--aether-panel-raised)" : "var(--aether-terracotta)"}
              stroke={isFocus ? "var(--aether-terracotta)" : "none"}
              strokeWidth={isFocus ? 1.4 : 0}
            />
          );
        })}

        {/* Left axis labels (°C) */}
        <text
          x={PAD_LEFT - 3}
          y={PAD_TOP + 3}
          textAnchor="end"
          fontSize="7"
          fill="var(--aether-terracotta)"
          fontFamily="var(--font-mono)"
        >
          {tMaxBound}°
        </text>
        {zeroY !== null && (
          <text
            x={PAD_LEFT - 3}
            y={zeroY + 2.5}
            textAnchor="end"
            fontSize="6.5"
            fill="var(--aether-verdigris)"
            fontFamily="var(--font-mono)"
          >
            {freezingVal}°
          </text>
        )}
        <text
          x={PAD_LEFT - 3}
          y={PAD_TOP + PLOT_H}
          textAnchor="end"
          fontSize="7"
          fill="var(--aether-ink-subtle)"
          fontFamily="var(--font-mono)"
        >
          {tMinBound}°
        </text>

        {/* Right axis labels (mm/mo) */}
        <text
          x={PAD_LEFT + PLOT_W + 3}
          y={PAD_TOP + 3}
          textAnchor="start"
          fontSize="7"
          fill="var(--aether-precip)"
          fontFamily="var(--font-mono)"
        >
          {pMaxBound}
        </text>
        <text
          x={PAD_LEFT + PLOT_W + 3}
          y={PAD_TOP + PLOT_H}
          textAnchor="start"
          fontSize="7"
          fill="var(--aether-ink-subtle)"
          fontFamily="var(--font-mono)"
        >
          {precipUnit(unitSystem)}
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
                fontFamily="var(--font-mono)"
                fontWeight={isFocus ? 700 : 500}
                fill={isFocus ? "var(--aether-brass)" : "var(--aether-ink-subtle)"}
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

      <div className="flex items-center justify-between text-[10px] text-ink-subtle">
        <span className="flex items-center gap-1.5">
          <span className="inline-block h-1 w-3 rounded-full bg-terracotta" />
          Temp ({tempUnit(unitSystem)})
        </span>
        <span className="flex items-center gap-1.5">
          <span className="inline-block h-2 w-2 rounded-xs bg-precip/80" />
          Precip ({precipUnit(unitSystem)}/mo)
        </span>
      </div>
    </div>
  );
});
