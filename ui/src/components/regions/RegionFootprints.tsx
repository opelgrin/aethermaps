import { memo, useEffect, useRef } from "react";

import type { RegionRealmsView, UrbanFootprint } from "../../bridge";
import { cssRgb } from "../../lib/colorscales";
import { CITY_OUTLINE_RGB } from "../../lib/palette.generated";
import { showsFootprint } from "../../lib/regionalPolitical";
import {
  kmPerPx,
  mapPointOnScreen,
  regionSizeKm,
  type RegionMapView,
} from "../../webgl/regionCamera";

const FILL_ALPHA = 0.28;
const EDGE_ALPHA = 0.7;

function traceRings(ctx: CanvasRenderingContext2D, view: RegionMapView, { rings_m }: UrbanFootprint) {
  for (const ring of rings_m) {
    ring.forEach(([eastM, northM], i) => {
      const { x, y } = mapPointOnScreen(view, { eastKm: eastM / 1000, northKm: northM / 1000 });
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.closePath();
  }
}

/** Keeps drawings within the edges of the map. */
function clipToMap(ctx: CanvasRenderingContext2D, view: RegionMapView) {
  const { widthKm, heightKm } = regionSizeKm(view.region);
  const corner = mapPointOnScreen(view, { eastKm: -widthKm / 2, northKm: heightKm / 2 });
  const scale = kmPerPx(view);
  ctx.beginPath();
  ctx.rect(corner.x, corner.y, widthKm / scale, heightKm / scale);
  ctx.clip();
}

interface RegionFootprintsProps {
  view: RegionMapView;
  realms: RegionRealmsView;
  pixelRatio: number;
}

/** Built-up areas of cities and towns, which a regional map is close enough to show. */
export const RegionFootprints = memo(function RegionFootprints({
  view,
  realms,
  pixelRatio,
}: RegionFootprintsProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const [width, height] = [view.widthPx, view.heightPx].map((px) => Math.round(px * pixelRatio));
    if (canvas.width !== width) canvas.width = width ?? 0;
    if (canvas.height !== height) canvas.height = height ?? 0;
    ctx.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    ctx.clearRect(0, 0, view.widthPx, view.heightPx);
    ctx.save();
    clipToMap(ctx, view);
    ctx.fillStyle = ctx.strokeStyle = cssRgb(CITY_OUTLINE_RGB);
    ctx.lineWidth = 1;
    const scale = kmPerPx(view);
    for (const { footprint } of [...realms.settlements, ...realms.projected.cities]) {
      if (!showsFootprint(footprint, scale)) continue;
      ctx.beginPath();
      traceRings(ctx, view, footprint);
      ctx.globalAlpha = FILL_ALPHA;
      ctx.fill("evenodd");
      ctx.globalAlpha = EDGE_ALPHA;
      ctx.stroke();
    }
    ctx.restore();
  }, [view, realms, pixelRatio]);

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      data-testid="region-footprints"
      className="pointer-events-none absolute inset-0 h-full w-full"
    />
  );
});
