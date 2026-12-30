/** A press that moves less than this is a click (`px`). */
export const CLICK_SLOP_PX = 5;
/** Zoom of one press of a zoom button or key. */
export const ZOOM_STEP = 1.45;
/** Zoom per pixel that the wheel turns, as an exponent. */
const WHEEL_ZOOM_PER_PX = 0.0014;

/** Zoom that a turn of the mouse wheel asks for. */
export function wheelZoomFactor(deltaY: number): number {
  return Math.exp(-deltaY * WHEEL_ZOOM_PER_PX);
}
