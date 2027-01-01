import type { CityRole } from "../webgl/mapLabels";
import {
  CAPITAL_RGB,
  CITY_OUTLINE_RGB,
  CITY_RGB,
  RIVER_ROUTE_RGB,
  SEAT_RGB,
  type Rgb,
} from "./palette.generated";

/** Colours of the symbol of each kind of city, on maps and in their keys. Edges are dark around
 * light symbols, and the other way round. */
export const CITY_SYMBOL_RGB: Record<CityRole, { fill: Rgb; edge: Rgb }> = {
  capital: { fill: CAPITAL_RGB, edge: CITY_OUTLINE_RGB },
  seat: { fill: SEAT_RGB, edge: CITY_OUTLINE_RGB },
  city: { fill: CITY_RGB, edge: CITY_OUTLINE_RGB },
  town: { fill: CITY_RGB, edge: CITY_OUTLINE_RGB },
  village: { fill: CITY_OUTLINE_RGB, edge: CITY_RGB },
  hamlet: { fill: CITY_OUTLINE_RGB, edge: CITY_RGB },
};

/** Drowned cities are hollow rings in the colour of water. */
export const FLOODED_CITY_RGB = RIVER_ROUTE_RGB;
