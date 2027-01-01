import { useEffect, useImperativeHandle, useMemo, useRef } from "react";

import { CITY_SYMBOL_RGB, FLOODED_CITY_RGB } from "../lib/citySymbols";
import { cssRgb } from "../lib/colorscales";
import { CITY_RGB, SELECTION_HALO_RGB, SELECTION_RGB } from "../lib/palette.generated";
import {
  layoutLabels,
  layoutScale,
  SELECTED_RING_PX,
  type CityRole,
  type LabelStyle,
  type MapLabels,
  type MeasureText,
  type NamedPlaces,
  type PlacedCity,
  type PlaceId,
} from "../webgl/mapLabels";
import type { ScreenPoint } from "../webgl/mapView";
import type { NamesView } from "../webgl/namesView";

const SERIF = `"Iowan Old Style", "Palatino Linotype", "Book Antiqua", Palatino, Georgia, serif`;
const SANS = `"Inter Variable", Inter, "SF Pro Text", system-ui, -apple-system, "Segoe UI", sans-serif`;

/** Look of each kind of name, as on a printed atlas. */
const TEXT: Record<LabelStyle, { weight: string; family: string; ink: string; spaced?: true }> = {
  realm: { weight: "600", family: SERIF, ink: "rgb(40 28 26)", spaced: true },
  province: { weight: "italic 500", family: SERIF, ink: "rgb(84 64 58)" },
  capital: { weight: "600", family: SANS, ink: "rgb(28 22 24)" },
  seat: { weight: "500", family: SANS, ink: "rgb(36 30 32)" },
  city: { weight: "400", family: SANS, ink: "rgb(48 42 44)" },
  town: { weight: "400", family: SANS, ink: "rgb(48 42 44)" },
  village: { weight: "400", family: SANS, ink: "rgb(76 66 62)" },
  hamlet: { weight: "italic 400", family: SANS, ink: "rgb(92 80 74)" },
};
/** Size at which names are measured (px). */
const MEASURED_PX = 100;
const HALO = `rgb(${CITY_RGB.join(" ")} / 0.82)`;
const HALO_PX = 3;
const CITY_EDGE_PX: Record<CityRole, number> = {
  capital: 1.2,
  seat: 1.2,
  city: 0.9,
  town: 0.9,
  village: 0.8,
  hamlet: 0.6,
};

function fontOf(style: LabelStyle, sizePx: number): string {
  const { weight, family } = TEXT[style];
  return `${weight} ${sizePx}px ${family}`;
}

/** Names of realms are in spaced capitals, which stand apart from those of cities. */
function drawnText(text: string, style: LabelStyle): string {
  return TEXT[style].spaced ? [...text.toUpperCase()].join("\u200A") : text;
}

/** Measures names, each of them once. */
function createMeasure(): MeasureText {
  const ctx = document.createElement("canvas").getContext("2d");
  const widths = new Map<string, number>();
  return (text, style) => {
    const key = `${style}/${text}`;
    let width = widths.get(key);
    if (width === undefined) {
      if (ctx) ctx.font = fontOf(style, MEASURED_PX);
      const drawn = drawnText(text, style);
      width = (ctx?.measureText(drawn).width ?? 0.6 * MEASURED_PX * drawn.length) / MEASURED_PX;
      widths.set(key, width);
    }
    return width;
  };
}

function drawCity(
  ctx: CanvasRenderingContext2D,
  { place, radiusPx }: PlacedCity,
  { x, y }: ScreenPoint,
): void {
  ctx.beginPath();
  ctx.arc(x, y, radiusPx, 0, 2 * Math.PI);
  if (place.isFlooded) {
    ctx.strokeStyle = HALO;
    ctx.lineWidth = 3;
    ctx.stroke();
    ctx.strokeStyle = cssRgb(FLOODED_CITY_RGB);
    ctx.lineWidth = 1.4;
    ctx.stroke();
    return;
  }
  const { fill, edge } = CITY_SYMBOL_RGB[place.role];
  ctx.fillStyle = cssRgb(fill);
  ctx.fill();
  ctx.strokeStyle = cssRgb(edge);
  ctx.lineWidth = CITY_EDGE_PX[place.role];
  ctx.stroke();
}

/** Circles the selected city. */
function drawRing(ctx: CanvasRenderingContext2D, radiusPx: number, { x, y }: ScreenPoint): void {
  const ringPx = radiusPx + SELECTED_RING_PX - 1.5;
  for (const [rgb, widthPx] of [
    [SELECTION_HALO_RGB, 4.5],
    [SELECTION_RGB, 2.2],
  ] as const) {
    ctx.beginPath();
    ctx.arc(x, y, ringPx, 0, 2 * Math.PI);
    ctx.strokeStyle = cssRgb(rgb);
    ctx.lineWidth = widthPx;
    ctx.stroke();
  }
}

/** Calls a function for every copy of a place on the screen that reaches into the view: a flat map
 * repeats sideways, and so does everything on it. */
function screenCopies({ widthPx, heightPx, periodPx }: NamesView) {
  return (at: ScreenPoint, reachPx: number, visit: (copy: ScreenPoint) => void) => {
    if (at.y <= -reachPx || at.y >= heightPx + reachPx) return;
    for (const shift of periodPx === null ? [0] : [-periodPx, 0, periodPx]) {
      const x = at.x + shift;
      if (x > -reachPx && x < widthPx + reachPx) visit({ x, y: at.y });
    }
  };
}

function draw(
  ctx: CanvasRenderingContext2D,
  view: NamesView,
  { cities, labels }: MapLabels,
  selected: PlaceId | null,
): void {
  const forEachCopy = screenCopies(view);
  for (const city of cities) {
    const at = view.project(city.place.at);
    if (!at) continue;
    forEachCopy(at, city.radiusPx + SELECTED_RING_PX, (copy) => {
      if (city.place.id === selected) drawRing(ctx, city.radiusPx, copy);
      drawCity(ctx, city, copy);
    });
  }
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.lineJoin = "round";
  ctx.lineWidth = HALO_PX;
  ctx.strokeStyle = HALO;
  for (const { at, text, style, sizePx, offset } of labels) {
    const place = view.project(at);
    if (!place) continue;
    ctx.font = fontOf(style, sizePx);
    ctx.fillStyle = TEXT[style].ink;
    const drawn = drawnText(text, style);
    forEachCopy({ x: place.x + offset.x, y: place.y + offset.y }, 120, ({ x, y }) => {
      ctx.strokeText(drawn, x, y);
      ctx.fillText(drawn, x, y);
    });
  }
}

/** Distance from the edge of a symbol at which a click still means that city. */
const CITY_REACH_PX = 6;

/** Id of the place whose symbol is closest to a point on the screen, if one is within reach. */
function placeAt(view: NamesView, { cities }: MapLabels, pointer: ScreenPoint): PlaceId | null {
  const forEachCopy = screenCopies(view);
  let closestPx = CITY_REACH_PX;
  let found: PlaceId | null = null;
  for (const { place, radiusPx } of cities) {
    const at = view.project(place.at);
    if (!at) continue;
    forEachCopy(at, radiusPx, ({ x, y }) => {
      const px = Math.hypot(x - pointer.x, y - pointer.y) - radiusPx;
      if (px > closestPx) return;
      closestPx = px;
      found = place.id;
    });
  }
  return found;
}

export interface PoliticalNamesHandle {
  /** Id of the city or settlement that is drawn at a point on the screen, or close to it. */
  placeAt: (pointer: ScreenPoint) => PlaceId | null;
}

interface PoliticalNamesProps {
  ref?: React.Ref<PoliticalNamesHandle>;
  places: NamedPlaces;
  view: NamesView;
  pixelRatio: number;
  showCities: boolean;
  showLabels: boolean;
  /** Place to mark, which is on show even if others hide it. */
  selected: PlaceId | null;
}

/** Settlements and names of a political map, drawn above a map or the globe. */
export function PoliticalNames({
  ref,
  places,
  view,
  pixelRatio,
  showCities,
  showLabels,
  selected,
}: PoliticalNamesProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const measure = useMemo(() => createMeasure(), []);
  const { layoutAt } = view;
  const flatScale = layoutAt && layoutScale(view.kmPerPx);
  // On a flat map, names only change with the scale, not while it moves.
  const flatLayout = useMemo(
    () => (layoutAt && flatScale !== null ? layoutAt(flatScale) : null),
    [layoutAt, flatScale],
  );
  const layout = flatLayout ?? view;
  const labels = useMemo(
    () =>
      layoutLabels(places, layout, measure, { cities: showCities, labels: showLabels }, selected),
    [places, layout, measure, showCities, showLabels, selected],
  );
  useImperativeHandle(ref, () => ({ placeAt: (pointer) => placeAt(view, labels, pointer) }), [
    view,
    labels,
  ]);

  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const [width, height] = [view.widthPx, view.heightPx].map((px) => Math.round(px * pixelRatio));
    if (canvas.width !== width) canvas.width = width ?? 0;
    if (canvas.height !== height) canvas.height = height ?? 0;
    ctx.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    ctx.clearRect(0, 0, view.widthPx, view.heightPx);
    draw(ctx, view, labels, selected);
  }, [view, labels, pixelRatio, selected]);

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      data-testid="political-names"
      data-cities={labels.cities.length}
      data-labels={labels.labels.length}
      className="pointer-events-none absolute inset-0 h-full w-full"
    />
  );
}
