import type { LatLon } from "../lib/globe";
import { flatLayoutProjection, type LabelProjection } from "./mapLabels";
import {
  kmPerPixel,
  screenProjector,
  worldWidthPx,
  type MapView,
  type ScreenPoint,
} from "./mapView";

/** How a map or the globe shows places on the screen. */
export interface NamesView {
  widthPx: number;
  heightPx: number;
  kmPerPx: number;
  /** Position of a place, or `null` where it cannot be seen. */
  project: (place: LatLon) => ScreenPoint | null;
  /** Width after which the map repeats sideways; `null` if it does not. */
  periodPx: number | null;
  /** On a flat map, where names only depend on the scale: the projection to lay them out on. The
   * function stays the same while the map moves. */
  layoutAt: ((kmPerPx: number) => LabelProjection) | null;
}

/** View of the world, on the map or the globe. */
export function worldNamesView(view: MapView): NamesView {
  const isFlat = view.viewMode === "2d";
  return {
    widthPx: view.widthPx,
    heightPx: view.heightPx,
    kmPerPx: kmPerPixel(view),
    project: screenProjector(view),
    periodPx: isFlat ? worldWidthPx(view) : null,
    layoutAt: isFlat ? flatLayoutProjection : null,
  };
}
