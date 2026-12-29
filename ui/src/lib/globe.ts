import { wrapLonDeg } from "../webgl/camera";

const DEG_TO_RAD = Math.PI / 180;
/** Length of a degree along a great circle. */
export const KM_PER_DEG = 111.195;

export interface LatLon {
  lat: number;
  lon: number;
}

/** Points on the globe that form a line, and the one in its middle. */
export interface GlobePath {
  points: readonly LatLon[];
  middle: number;
}

/** Point reached from `from` after `distanceDeg` along the great circle that starts at `bearingDeg`. */
export function destination(from: LatLon, bearingDeg: number, distanceDeg: number): LatLon {
  const [lat, bearing, distance] = [from.lat, bearingDeg, distanceDeg].map((d) => d * DEG_TO_RAD) as [
    number,
    number,
    number,
  ];
  const sinLat =
    Math.sin(lat) * Math.cos(distance) + Math.cos(lat) * Math.sin(distance) * Math.cos(bearing);
  const turn = Math.atan2(
    Math.sin(bearing) * Math.sin(distance) * Math.cos(lat),
    Math.cos(distance) - Math.sin(lat) * sinLat,
  );
  return {
    lat: Math.asin(Math.max(-1, Math.min(1, sinLat))) / DEG_TO_RAD,
    lon: wrapLonDeg(from.lon + turn / DEG_TO_RAD),
  };
}

/** Length and starting direction of the shortest path between two points (`deg`). */
export function courseTo(from: LatLon, to: LatLon): { distanceDeg: number; bearingDeg: number } {
  const [lat1, lat2, dLon] = [from.lat, to.lat, to.lon - from.lon].map((d) => d * DEG_TO_RAD) as [
    number,
    number,
    number,
  ];
  const east = Math.sin(dLon) * Math.cos(lat2);
  const north =
    Math.cos(lat1) * Math.sin(lat2) - Math.sin(lat1) * Math.cos(lat2) * Math.cos(dLon);
  const along = Math.sin(lat1) * Math.sin(lat2) + Math.cos(lat1) * Math.cos(lat2) * Math.cos(dLon);
  return {
    distanceDeg: Math.atan2(Math.hypot(east, north), along) / DEG_TO_RAD,
    bearingDeg: (Math.atan2(east, north) / DEG_TO_RAD + 360) % 360,
  };
}
