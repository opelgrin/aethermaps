import { memo, useCallback, useImperativeHandle, useLayoutEffect, useRef } from "react";

import { degreesPerPixel } from "../webgl/camera";
import { fromScreen, surfaceRing, type MapView, type ScreenPoint } from "../webgl/mapView";

export interface BrushRingHandle {
  /** Follows the pointer; returns whether it is above the ground. */
  follow: (pointer: ScreenPoint | null) => boolean;
}

interface BrushRingProps extends MapView {
  ref?: React.Ref<BrushRingHandle>;
  /** Reach of the brush on the ground. */
  radiusDeg: number;
}

/** Keeps the ring of a tiny brush visible around the pointer (`px`). */
const MIN_RADIUS_PX = 8;

/**
 * Outline of the ground that the brush reaches. It lies on the surface, so it narrows towards the
 * edge of the globe and widens towards the poles of the map.
 *
 * The ring is updated in place, because a React render for every pointer event would be too slow.
 */
export const BrushRing = memo(function BrushRing(props: BrushRingProps) {
  const { ref, radiusDeg, viewMode, widthPx, heightPx, cam2d, cam3d } = props;
  const svgRef = useRef<SVGSVGElement | null>(null);
  const pointerRef = useRef<ScreenPoint | null>(null);

  const draw = useCallback((): boolean => {
    const svg = svgRef.current;
    if (!svg) return false;
    const pointer = pointerRef.current;
    const view = { viewMode, widthPx, heightPx, cam2d, cam3d };
    const center = pointer && widthPx > 0 && heightPx > 0 ? fromScreen(view, pointer) : null;
    svg.style.display = center ? "" : "none";
    if (!pointer || !center) return false;
    const degPerPx = degreesPerPixel(viewMode, widthPx, heightPx, cam2d, cam3d);
    const ring = surfaceRing(view, center, Math.max(radiusDeg, MIN_RADIUS_PX * degPerPx));
    for (const path of svg.querySelectorAll("path")) path.setAttribute("d", ring);
    svg
      .querySelector("circle")
      ?.setAttribute("transform", `translate(${pointer.x} ${pointer.y})`);
    return true;
  }, [cam2d, cam3d, heightPx, radiusDeg, viewMode, widthPx]);

  // The ground below a resting pointer changes with the view.
  useLayoutEffect(() => {
    draw();
  }, [draw]);

  useImperativeHandle(
    ref,
    () => ({
      follow: (pointer) => {
        pointerRef.current = pointer;
        return draw();
      },
    }),
    [draw],
  );

  return (
    <svg
      ref={svgRef}
      data-testid="brush-ring"
      className="pointer-events-none absolute inset-0 h-full w-full overflow-hidden"
      style={{ display: "none" }}
      fill="none"
    >
      <path stroke="#0d0e0f" strokeOpacity={0.65} strokeWidth={3.5} />
      <path className="stroke-brass" strokeWidth={1.5} />
      <circle r={2} className="fill-pin-ring" />
    </svg>
  );
});
