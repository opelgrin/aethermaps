export type UnitSystem = "metric" | "imperial";

export const UNIT_SYSTEM_STORAGE_KEY = "aethermaps.units";

const FT_PER_M = 3.280839895013123;
const IN_PER_MM = 1 / 25.4;
const MI_PER_KM = 0.621371192237334;
const MPH_PER_MPS = 2.236936292054402;
const CFS_PER_M3PS = 35.31466672148859;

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

/** Converts a metric elevation to the active display unit (unrounded). */
export function elevationToDisplay(meters: number, system: UnitSystem): number {
  return system === "imperial" ? mToFt(meters) : meters;
}

/** Converts a value entered in the active display unit back to metres. */
function elevationFromDisplay(value: number, system: UnitSystem): number {
  return system === "imperial" ? ftToM(value) : value;
}

/** Whole-unit text for an elevation form field. */
export function formatElevationInput(meters: number, system: UnitSystem): string {
  return String(Math.round(elevationToDisplay(meters, system)));
}

/**
 * Parses an elevation form field into metres. A value that matches one of `anchorsM` (the field's
 * defaults and limits) as displayed returns that anchor exactly, so rounding to whole feet neither
 * shifts an untouched default nor rejects a quoted limit.
 */
export function parseElevationInput(
  text: string,
  system: UnitSystem,
  anchorsM: readonly number[],
): number {
  const value = Number(text);
  const anchor = anchorsM.find((m) => Number(formatElevationInput(m, system)) === value);
  return anchor ?? elevationFromDisplay(value, system);
}

/** Coordinates of a cell. Those of regional maps are as small as a thousandth of a degree. */
export function formatLatLon(latDeg: number, lonDeg: number, regional: boolean): string {
  const decimals = regional ? 3 : 1;
  return `${latDeg.toFixed(decimals)}°, ${lonDeg.toFixed(decimals)}°`;
}

/** Converts a distance to the active display unit (unrounded). */
export function distanceToDisplay(km: number, system: UnitSystem): number {
  return system === "imperial" ? kmToMi(km) : km;
}

/** Converts a distance entered in the active display unit back to kilometres. */
export function distanceFromDisplay(value: number, system: UnitSystem): number {
  return system === "imperial" ? value / MI_PER_KM : value;
}

export function tempToDisplay(tempC: number, system: UnitSystem): number {
  return system === "imperial" ? cToF(tempC) : tempC;
}

export function precipToDisplay(mm: number, system: UnitSystem): number {
  return system === "imperial" ? mmToIn(mm) : mm;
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

function speedUnit(system: UnitSystem): "m/s" | "mph" {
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
  // `+ 0` folds a rounded "-0" into 0.
  const rounded = Number(value.toFixed(decimals)) + 0;
  const body = grouped
    ? rounded.toLocaleString(undefined, {
        minimumFractionDigits: decimals,
        maximumFractionDigits: decimals,
      })
    : rounded.toFixed(decimals);
  return signed && rounded >= 0 ? `+${body}` : body;
}

interface TempFormatOptions {
  decimals?: number;
  signed?: boolean;
  space?: boolean;
  unit?: boolean;
}

/** Shared suffix handling; `value` is already in the display unit. */
function withTempUnit(value: number, system: UnitSystem, opts: TempFormatOptions): string {
  const { decimals = 1, signed = false, space = true, unit = true } = opts;
  const num = formatNumber(value, decimals, signed, false);
  if (!unit) return num;
  return `${num}${space ? " " : ""}${tempUnit(system)}`;
}

export function formatTemp(
  tempC: number,
  system: UnitSystem,
  opts: TempFormatOptions = {},
): string {
  return withTempUnit(tempToDisplay(tempC, system), system, opts);
}

export function formatTempDelta(
  deltaC: number,
  system: UnitSystem,
  opts: TempFormatOptions = {},
): string {
  return withTempUnit(system === "imperial" ? deltaCToF(deltaC) : deltaC, system, opts);
}

interface ElevationFormatOptions {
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
  const val = elevationToDisplay(elevM, system);
  const num = formatNumber(val, decimals, signed, grouped);
  return `${num} ${elevationUnit(system)}`;
}

interface PrecipFormatOptions {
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
  const val = precipToDisplay(mm, system);
  const num = formatNumber(val, decimals, false, false);
  return `${num}${plus ? "+" : ""}${space ? " " : ""}${precipUnit(system)}${suffix}`;
}

/** Earth radius used by the engine for global grid geometry (`km`). */
const EARTH_RADIUS_KM = 6371;

export function formatDistanceKm(km: number, system: UnitSystem): string {
  return `${Math.round(distanceToDisplay(km, system))}${distanceUnit(system)}`;
}

/** Angular and equatorial cell size of a 2:1 global grid: `2° · ~222 km`. */
export function formatGridSpacing(width: number, system: UnitSystem): string {
  const safeWidth = Math.max(1, width);
  const deg = 360 / safeWidth;
  const degLabel = Number.isInteger(deg) ? String(deg) : String(Number(deg.toFixed(2)));
  const cellKm = (2 * Math.PI * EARTH_RADIUS_KM) / safeWidth;
  const dist = Math.round(distanceToDisplay(cellKm, system));
  return `${degLabel}° · ~${dist} ${distanceUnit(system)}`;
}

/** Width and height of a map: `820 × 610 km`. */
export function formatFrameSize(widthKm: number, heightKm: number, system: UnitSystem): string {
  const [width, height] = [widthKm, heightKm].map((km) =>
    Math.round(distanceToDisplay(km, system)),
  );
  return `${width} × ${height} ${distanceUnit(system)}`;
}

/** Side of a map cell: `500 m`. */
export function formatCellSize(cellM: number, system: UnitSystem): string {
  if (system === "imperial") return formatElevation(cellM, system, { grouped: true });
  return cellM < 1000 ? `${cellM} m` : `${cellM / 1000} km`;
}

/** Longest round length that fits into `maxM`, for a scale bar. */
export function scaleBarLength(maxM: number, system: UnitSystem): { lengthM: number; label: string } {
  const imperial = system === "imperial";
  const mileM = 1000 / MI_PER_KM;
  const [unitM, unit] = imperial
    ? maxM >= mileM
      ? [mileM, "mi"]
      : [1 / FT_PER_M, "ft"]
    : maxM >= 1000
      ? [1000, "km"]
      : [1, "m"];
  const most = maxM / unitM;
  const decade = 10 ** Math.floor(Math.log10(most));
  const count = decade * ([5, 2, 1].find((step) => step * decade <= most) ?? 1);
  return { lengthM: count * unitM, label: `${count} ${unit}` };
}

/** Speed of a tectonic plate. */
export function formatPlateSpeed(cmPerYr: number, system: UnitSystem): string {
  const val = system === "imperial" ? cmPerYr * 10 * IN_PER_MM : cmPerYr;
  return `${formatNumber(val, 1, false, false)} ${system === "imperial" ? "in/yr" : "cm/yr"}`;
}

export function formatWindSpeed(mps: number, system: UnitSystem): string {
  const val = system === "imperial" ? mpsToMph(mps) : mps;
  return `${formatNumber(val, 1, false, false)} ${speedUnit(system)}`;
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

const KM2_PER_MI2 = 1 / MI_PER_KM ** 2;

/** Rounds to three significant digits, which is all that the numbers of a generated map are worth. */
function roughly(value: number): number {
  return Number(value.toPrecision(3));
}

/** A number of people: `1.27 billion`, `1.84 million`, `440,000`. */
export function formatPeople(people: number): string {
  if (people >= 999_500_000) return `${roughly(people / 1e9).toLocaleString()} billion`;
  if (people >= 999_500) return `${roughly(people / 1e6).toLocaleString()} million`;
  return Math.round(roughly(people)).toLocaleString();
}

function areaToDisplay(km2: number, system: UnitSystem): [area: number, unit: string] {
  return system === "imperial" ? [km2 / KM2_PER_MI2, "mi²"] : [km2, "km²"];
}

export function formatArea(km2: number, system: UnitSystem): string {
  const [area, unit] = areaToDisplay(km2, system);
  if (area <= 0) return `0 ${unit}`;
  if (area < 0.01) return `< 0.01 ${unit}`;
  if (area < 1) return `${formatNumber(area, 2, false, false)} ${unit}`;
  if (area < 10) return `${formatNumber(area, 1, false, false)} ${unit}`;
  return `${Math.round(roughly(area)).toLocaleString()} ${unit}`;
}

export function formatDensity(
  people: number,
  km2: number,
  system: UnitSystem,
  { plus = false } = {},
): string {
  if (km2 <= 0) return "—";
  const [area, unit] = areaToDisplay(km2, system);
  const density = people / area;
  return `${density < 10 ? density.toFixed(1) : Math.round(density)}${plus ? "+" : ""} people/${unit}`;
}

/** Travel time in whole days. */
export function formatDays(days: number): string {
  const rounded = Math.round(days);
  return rounded < 1 ? "under a day" : `${rounded} ${rounded === 1 ? "day" : "days"}`;
}
