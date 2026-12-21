export type UnitSystem = "metric" | "imperial";

export const UNIT_SYSTEM_STORAGE_KEY = "aethermaps.units";

export const FT_PER_M = 3.280839895013123;
export const IN_PER_MM = 1 / 25.4;
export const MI_PER_KM = 0.621371192237334;
export const MPH_PER_MPS = 2.236936292054402;
export const CFS_PER_M3PS = 35.31466672148859;

export function readStoredUnitSystem(): UnitSystem {
  try {
    const raw = window.localStorage.getItem(UNIT_SYSTEM_STORAGE_KEY);
    if (raw === "metric" || raw === "imperial") {
      return raw;
    }
  } catch {
    // Ignore storage access errors (private browsing, sandboxed contexts).
  }
  return "metric";
}

export function persistUnitSystem(system: UnitSystem): void {
  try {
    window.localStorage.setItem(UNIT_SYSTEM_STORAGE_KEY, system);
  } catch {
    // Ignore storage access errors.
  }
}

export function cToF(tempC: number): number {
  return (tempC * 9) / 5 + 32;
}

export function deltaCToF(deltaC: number): number {
  return (deltaC * 9) / 5;
}

export function mToFt(meters: number): number {
  return meters * FT_PER_M;
}

export function ftToM(feet: number): number {
  return feet / FT_PER_M;
}

export function mmToIn(mm: number): number {
  return mm * IN_PER_MM;
}

export function kmToMi(km: number): number {
  return km * MI_PER_KM;
}

export function mpsToMph(mps: number): number {
  return mps * MPH_PER_MPS;
}

export function m3psToCfs(m3ps: number): number {
  return m3ps * CFS_PER_M3PS;
}

export function tempUnit(system: UnitSystem): "°C" | "°F" {
  return system === "imperial" ? "°F" : "°C";
}

export function elevationUnit(system: UnitSystem): "m" | "ft" {
  return system === "imperial" ? "ft" : "m";
}

export function precipUnit(system: UnitSystem): "mm" | "in" {
  return system === "imperial" ? "in" : "mm";
}

export function distanceUnit(system: UnitSystem): "km" | "mi" {
  return system === "imperial" ? "mi" : "km";
}

export function speedUnit(system: UnitSystem): "m/s" | "mph" {
  return system === "imperial" ? "mph" : "m/s";
}

export function dischargeUnit(system: UnitSystem): "m³/s" | "ft³/s" {
  return system === "imperial" ? "ft³/s" : "m³/s";
}

function formatNumber(
  value: number,
  decimals: number,
  signed: boolean,
  grouped: boolean,
): string {
  const fixed = value.toFixed(decimals);
  const normalized = Number(fixed) === 0 ? (0).toFixed(decimals) : fixed;
  const numeric = Number(normalized);
  const body = grouped
    ? numeric.toLocaleString(undefined, {
        minimumFractionDigits: decimals,
        maximumFractionDigits: decimals,
      })
    : normalized;
  if (signed && numeric >= 0 && !body.startsWith("+")) {
    return `+${body}`;
  }
  return body;
}

export interface TempFormatOptions {
  decimals?: number;
  signed?: boolean;
  space?: boolean;
  unit?: boolean;
}

export function formatTemp(
  tempC: number,
  system: UnitSystem,
  opts: TempFormatOptions = {},
): string {
  const { decimals = 1, signed = false, space = true, unit = true } = opts;
  const val = system === "imperial" ? cToF(tempC) : tempC;
  const num = formatNumber(val, decimals, signed, false);
  if (!unit) return num;
  return `${num}${space ? " " : ""}${tempUnit(system)}`;
}

export function formatTempDelta(
  deltaC: number,
  system: UnitSystem,
  opts: TempFormatOptions = {},
): string {
  const { decimals = 1, signed = false, space = true, unit = true } = opts;
  const val = system === "imperial" ? deltaCToF(deltaC) : deltaC;
  const num = formatNumber(val, decimals, signed, false);
  if (!unit) return num;
  return `${num}${space ? " " : ""}${tempUnit(system)}`;
}

export interface ElevationFormatOptions {
  signed?: boolean;
  grouped?: boolean;
  decimals?: number;
}

export function formatElevation(
  elevM: number,
  system: UnitSystem,
  opts: ElevationFormatOptions = {},
): string {
  const { signed = false, grouped = false, decimals = 0 } = opts;
  const val = system === "imperial" ? mToFt(elevM) : elevM;
  const num = formatNumber(val, decimals, signed, grouped);
  return `${num} ${elevationUnit(system)}`;
}

export interface PrecipFormatOptions {
  suffix?: "" | "/yr" | "/mo";
  decimals?: number;
  plus?: boolean;
  space?: boolean;
}

export function formatPrecip(
  mm: number,
  system: UnitSystem,
  opts: PrecipFormatOptions = {},
): string {
  const { suffix = "", plus = false, space = true } = opts;
  const decimals =
    opts.decimals !== undefined
      ? opts.decimals
      : system === "imperial"
        ? suffix === "/yr"
          ? 1
          : 2
        : 0;
  const val = system === "imperial" ? mmToIn(mm) : mm;
  const num = formatNumber(val, decimals, false, false);
  return `${num}${plus ? "+" : ""}${space ? " " : ""}${precipUnit(system)}${suffix}`;
}

export function formatDistanceKm(
  km: number,
  system: UnitSystem,
  opts: { space?: boolean } = {},
): string {
  const { space = false } = opts;
  const val = system === "imperial" ? kmToMi(km) : km;
  return `${Math.round(val)}${space ? " " : ""}${distanceUnit(system)}`;
}

export function formatWindSpeed(
  mps: number,
  system: UnitSystem,
  opts: { decimals?: number } = {},
): string {
  const { decimals = 1 } = opts;
  const val = system === "imperial" ? mpsToMph(mps) : mps;
  return `${formatNumber(val, decimals, false, false)} ${speedUnit(system)}`;
}

export function formatDischarge(
  m3ps: number,
  system: UnitSystem,
  opts: { decimals?: number } = {},
): string {
  const { decimals = 0 } = opts;
  const val = system === "imperial" ? m3psToCfs(m3ps) : m3ps;
  return `${formatNumber(val, decimals, false, false)} ${dischargeUnit(system)}`;
}

export function formatUnitSystemSummary(system: UnitSystem): string {
  return system === "imperial" ? "°F, ft, in, mi" : "°C, m, mm, km";
}
