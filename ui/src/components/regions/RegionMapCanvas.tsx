import {
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type PointerEvent,
  type ReactNode,
  type Ref,
} from "react";

import {
  LAYER_SPECS,
  rasterAsFloat32,
  type PoliticalMap,
  type RegionMeta,
  type RegionRealmsView,
} from "../../bridge";
import { useCanvasSize, useGlRenderer, useRedrawFrame } from "../../hooks/useMapCanvas";
import { useMapInteraction } from "../../hooks/useMapInteraction";
import type { RegionLayer, RegionSurface } from "../../hooks/useRegionMap";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { presentClassIds } from "../../lib/climateClasses";
import type { LatLon } from "../../lib/globe";
import { CLICK_SLOP_PX, wheelZoomFactor, ZOOM_STEP } from "../../lib/mapGestures";
import {
  footprintAt,
  locateOnMap,
  pickOfPlace,
  placeOfPick,
  regionalLayout,
  regionalPlaces,
} from "../../lib/regionalPolitical";
import type { RegionalPick } from "../../lib/realmSelection";
import { mapResolution, type RenderPreferences } from "../../lib/renderQuality";
import type { ResolvedTheme } from "../../lib/theme";
import { buildLayerLut, getLayerLegendLabels } from "../../webgl/luts";
import type { ScreenPoint } from "../../webgl/mapView";
import type { NamesView } from "../../webgl/namesView";
import { buildRegionalLines, buildRegionalOutline } from "../../webgl/politicalLines";
import {
  clampRegionCamera,
  DEFAULT_REGION_CAMERA,
  kmPerPx,
  mapPointAt,
  regionCellAt,
  regionPointOnScreen,
  regionProjector,
  zoomRegionAt,
  type RegionMapView,
} from "../../webgl/regionCamera";
import { RegionRenderer } from "../../webgl/RegionRenderer";
import type { OverlayOptions } from "../../webgl/types";
import { MapHudOverlay } from "../MapHudOverlay";
import { MapPin } from "../MapPin";
import { PoliticalNames, type PoliticalNamesHandle } from "../PoliticalNames";
import type { HoverSample } from "../WebGLMapCanvas";
import { RegionFootprints } from "./RegionFootprints";
import { RegionScale } from "./RegionScale";

const NO_PROVINCES: readonly number[] = [];

export interface RegionCanvasHandle {
  zoomIn: () => void;
  zoomOut: () => void;
  resetCamera: () => void;
  /** Brings a selection into view, with the provinces that make it up if it is land. */
  locate: (pick: RegionalPick, provinces: readonly number[]) => void;
}

interface RegionMapCanvasProps {
  ref?: Ref<RegionCanvasHandle>;
  region: RegionMeta;
  surface: RegionSurface | null;
  raster: RegionLayer | null;
  worldPolitical?: PoliticalMap | null;
  regionRealms?: RegionRealmsView | null;
  selection?: RegionalPick | null;
  /** Provinces that make up the selection. */
  selectedProvinces?: readonly number[];
  overlays: OverlayOptions;
  theme: ResolvedTheme;
  rendering: RenderPreferences;
  playing: boolean;
  pin: LatLon | null;
  hudInsetLeftPx: number;
  hudInsetRightPx: number;
  hudTransitionDisabled: boolean;
  layerPopoverOpen: boolean;
  layerPopoverContent: ReactNode;
  onToggleLayerPopover: () => void;
  onCloseLayerPopover: () => void;
  bottomCenterSlot: ReactNode;
  onHover: (sample: HoverSample | null) => void;
  /** Called with what the map draws at the click: a city or settlement, or `null`. */
  onClickMap: (point: LatLon & { isLand: boolean }, hit: RegionalPick | null) => void;
}

/** Pans, zooms, and picks cells with the pointer. */
function useRegionPointer(
  view: RegionMapView,
  onSelect: (pointer: ScreenPoint) => void,
  setCamera: (camera: RegionMapView["camera"]) => void,
) {
  const { active, zoom: markZoom, startDrag, endDrag } = useMapInteraction();
  const drag = useRef<{ id: number; last: ScreenPoint; movedPx: number } | null>(null);
  const [panning, setPanning] = useState(false);
  // Several events can arrive before the next render, and each goes on from the last.
  const latest = useRef(view);
  useEffect(() => {
    latest.current = view;
  }, [view]);
  const move = useCallback(
    (camera: RegionMapView["camera"]) => {
      latest.current = { ...latest.current, camera };
      setCamera(camera);
    },
    [setCamera],
  );

  const zoomAt = useCallback(
    (factor: number, at?: ScreenPoint) => {
      const now = latest.current;
      markZoom();
      move(zoomRegionAt(now, at ?? { x: now.widthPx / 2, y: now.heightPx / 2 }, factor));
    },
    [markZoom, move],
  );

  const down = (event: PointerEvent<HTMLCanvasElement>, at: ScreenPoint) => {
    if (event.button > 2) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { id: event.pointerId, last: at, movedPx: 0 };
    setPanning(true);
  };
  const follow = (event: PointerEvent<HTMLCanvasElement>, at: ScreenPoint) => {
    const held = drag.current;
    if (!held || held.id !== event.pointerId) return;
    const [dx, dy] = [at.x - held.last.x, at.y - held.last.y];
    held.last = at;
    held.movedPx += Math.hypot(dx, dy);
    if (held.movedPx < CLICK_SLOP_PX) return;
    startDrag();
    const now = latest.current;
    const scale = kmPerPx(now);
    const { eastKm, northKm, zoom } = now.camera;
    const camera = { eastKm: eastKm - dx * scale, northKm: northKm + dy * scale, zoom };
    move(clampRegionCamera(now.region, now, camera));
  };
  const up = (event: PointerEvent<HTMLCanvasElement>, at: ScreenPoint) => {
    const held = drag.current;
    if (!held || held.id !== event.pointerId) return;
    drag.current = null;
    setPanning(false);
    endDrag();
    const clicked = event.type === "pointerup" && event.button === 0;
    if (clicked && held.movedPx < CLICK_SLOP_PX) onSelect(at);
  };
  return { active, panning, zoomAt, move, down, follow, up };
}

/** A regional map on the screen: flat, north up, and with an edge all around. */
export const RegionMapCanvas = memo(function RegionMapCanvas({
  ref,
  region,
  surface,
  raster,
  worldPolitical = null,
  regionRealms = null,
  selection = null,
  selectedProvinces = NO_PROVINCES,
  overlays,
  theme,
  rendering,
  playing,
  pin,
  onHover,
  onClickMap,
  hudInsetRightPx,
  ...hud
}: RegionMapCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const { rendererRef, glError, gpuCaps, contextVersion } = useGlRenderer(canvasRef, RegionRenderer);
  const { viewport, canvasRectRef } = useCanvasSize(containerRef, canvasRef);
  const { scheduleRedraw, redrawRef } = useRedrawFrame();
  const [camera, setCamera] = useState(DEFAULT_REGION_CAMERA);
  const unitSystem = useUnitSystem();

  const view = useMemo<RegionMapView>(
    () => ({ region, camera, widthPx: viewport.width, heightPx: viewport.height }),
    [camera, region, viewport.height, viewport.width],
  );
  const layoutAt = useMemo(() => regionalLayout(region), [region]);
  const namesView = useMemo<NamesView>(
    () => ({
      widthPx: view.widthPx,
      heightPx: view.heightPx,
      kmPerPx: kmPerPx(view),
      project: regionProjector(view),
      periodPx: null,
      layoutAt,
    }),
    [layoutAt, view],
  );
  const places = useMemo(
    () => regionRealms && worldPolitical && regionalPlaces(regionRealms, worldPolitical),
    [regionRealms, worldPolitical],
  );
  const namesRef = useRef<PoliticalNamesHandle | null>(null);
  const featureAt = (pointer: ScreenPoint): RegionalPick | null => {
    const place = namesRef.current?.placeAt(pointer) ?? null;
    if (place !== null) return pickOfPlace(place);
    return regionRealms && overlays.cities ? footprintAt(view, regionRealms, pointer) : null;
  };
  const heights = useMemo(() => surface && rasterAsFloat32(surface.elevation.bytes), [surface]);
  const cellAt = (pointer: ScreenPoint) => regionCellAt(region, mapPointAt(view, pointer));
  const pointer = useRegionPointer(
    view,
    (at) => {
      const cell = cellAt(at);
      if (!cell) return;
      const elevationM = heights?.[cell.y * region.width + cell.x] ?? 0;
      onClickMap({ lat: cell.lat, lon: cell.lon, isLand: elevationM >= 0 }, featureAt(at));
    },
    setCamera,
  );
  const { zoomAt, move } = pointer;

  const zoomIn = useCallback(() => zoomAt(ZOOM_STEP), [zoomAt]);
  const zoomOut = useCallback(() => zoomAt(1 / ZOOM_STEP), [zoomAt]);
  const resetCamera = useCallback(() => move(DEFAULT_REGION_CAMERA), [move]);
  const locate = useCallback(
    (pick: RegionalPick, provinces: readonly number[]) => {
      const target = regionRealms && locateOnMap(view, regionRealms, pick, provinces);
      if (target) move(target);
    },
    [move, regionRealms, view],
  );
  useImperativeHandle(ref, () => ({ zoomIn, zoomOut, resetCamera, locate }), [
    locate,
    resetCamera,
    zoomIn,
    zoomOut,
  ]);

  // React's own wheel listeners cannot keep the page from scrolling.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const rect = canvas.getBoundingClientRect();
      const at = { x: event.clientX - rect.left, y: event.clientY - rect.top };
      zoomAt(wheelZoomFactor(event.deltaY), at);
    };
    canvas.addEventListener("wheel", onWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", onWheel);
  }, [zoomAt]);

  const layer = raster?.layer ?? "elevation";
  const isMonthly = raster !== null && raster.month !== null;
  const lut = useMemo(() => buildLayerLut(layer, isMonthly), [isMonthly, layer]);
  const labels = getLayerLegendLabels(layer, isMonthly, unitSystem);
  const values = useMemo(
    () =>
      raster && (LAYER_SPECS[raster.layer].dtype === "u8" ? raster.bytes : rasterAsFloat32(raster.bytes)),
    [raster],
  );
  const classKey = useMemo(
    () =>
      (layer === "biome" || layer === "koppen") && values instanceof Uint8Array
        ? { layer, presentIds: presentClassIds(values) }
        : null,
    [layer, values],
  );

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !surface) return;
    const { elevation, cover, rivers } = surface;
    renderer.textures.setElevation(elevation.bytes, elevation.width, elevation.height);
    renderer.textures.setLakeMask(cover.bytes, cover.width, cover.height);
    renderer.setRivers(rivers);
  }, [contextVersion, rendererRef, surface]);
  useEffect(() => {
    if (!raster) return;
    rendererRef.current?.textures.setDataLayer(raster.bytes, raster.width, raster.height, lut);
  }, [contextVersion, lut, raster, rendererRef]);

  useEffect(() => {
    rendererRef.current?.setPoliticalLines(
      regionRealms && worldPolitical && buildRegionalLines(regionRealms, worldPolitical),
    );
  }, [contextVersion, regionRealms, rendererRef, worldPolitical]);
  useEffect(() => {
    rendererRef.current?.setSelection(
      regionRealms && selectedProvinces.length > 0
        ? buildRegionalOutline(regionRealms.projected, selectedProvinces)
        : null,
    );
  }, [contextVersion, regionRealms, rendererRef, selectedProvinces]);

  const moving = pointer.active || playing;
  const { width, height, supersampling } = gpuCaps
    ? mapResolution(viewport, gpuCaps, rendering, moving)
    : { width: 0, height: 0, supersampling: 1 };
  const { classification } = rendering;
  const interactive = rendering.adaptive && moving && classification === "cartographic";
  useEffect(() => {
    redrawRef.current = () => {
      const canvas = canvasRef.current;
      if (!canvas || !width || !height) return;
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      const sampling = { supersampling, classification, interactive };
      rendererRef.current?.render(view, { width, height }, overlays, theme, sampling);
    };
    scheduleRedraw();
  }, [
    classification, contextVersion, height, interactive, lut, overlays, raster, redrawRef,
    regionRealms, rendererRef, scheduleRedraw, selectedProvinces, supersampling, surface, theme, view, width,
    worldPolitical,
  ]);

  const place = (event: PointerEvent<HTMLCanvasElement>): ScreenPoint => {
    const rect = canvasRectRef.current ?? event.currentTarget.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  };
  const hover = (at: ScreenPoint) => {
    const cell = cellAt(at);
    const index = cell && cell.y * region.width + cell.x;
    const value = index === null ? undefined : values?.[index];
    onHover(
      cell && index !== null && value !== undefined
        ? { lat: cell.lat, lon: cell.lon, value, elevationM: heights?.[index] ?? null }
        : null,
    );
  };
  const pinned = pin && regionPointOnScreen(view, pin);
  const isReady = surface !== null && raster !== null;
  const politicalKey = useMemo(
    () =>
      places && (overlays.cities || overlays.routes)
        ? {
            showCities: overlays.cities,
            showRoutes: overlays.routes,
            hasFloodedCities: false,
            regional: true,
          }
        : null,
    [overlays.cities, overlays.routes, places],
  );

  return (
    <div ref={containerRef} className="relative h-full w-full overflow-hidden bg-canvas select-none">
      <canvas
        ref={canvasRef}
        data-testid="region-canvas"
        data-rendered-layer={isReady ? layer : ""}
        data-rendered-month={raster?.month ?? ""}
        data-camera-zoom={camera.zoom.toFixed(2)}
        className={`block h-full w-full ${pointer.panning ? "cursor-grabbing" : "cursor-crosshair"}`}
        onContextMenu={(e) => e.preventDefault()}
        onPointerDown={(e) => {
          canvasRectRef.current = e.currentTarget.getBoundingClientRect();
          pointer.down(e, place(e));
        }}
        onPointerMove={(e) => {
          pointer.follow(e, place(e));
          hover(place(e));
        }}
        onPointerUp={(e) => pointer.up(e, place(e))}
        onPointerCancel={(e) => pointer.up(e, place(e))}
        onLostPointerCapture={(e) => pointer.up(e, place(e))}
        onPointerLeave={() => onHover(null)}
      />
      {(glError ?? !isReady) && (
        <div
          role={glError ? "alert" : "status"}
          className="pointer-events-none absolute inset-0 flex items-center justify-center text-sm text-ink-muted"
        >
          {glError ? `The map cannot be drawn: ${glError}` : "Loading the map…"}
        </div>
      )}
      {isReady && regionRealms && overlays.cities && (
        <RegionFootprints view={view} realms={regionRealms} pixelRatio={viewport.dpr} />
      )}
      {isReady && places && (overlays.cities || overlays.labels || selection !== null) && (
        <PoliticalNames
          ref={namesRef}
          places={places}
          view={namesView}
          pixelRatio={viewport.dpr}
          showCities={overlays.cities}
          showLabels={overlays.labels}
          selected={selection && placeOfPick(selection)}
        />
      )}
      {pinned && <MapPin testId="region-pin" left={pinned.x} top={pinned.y} />}
      <div
        style={{ right: hudInsetRightPx }}
        className={`pointer-events-none absolute bottom-14 ${
          hud.hudTransitionDisabled ? "" : "transition-[right] duration-150"
        }`}
      >
        <RegionScale view={view} />
      </div>
      <MapHudOverlay
        {...hud}
        hudInsetRightPx={hudInsetRightPx}
        layerLabel={LAYER_SPECS[layer].label}
        viewMode="2d"
        zoom2d={camera.zoom}
        lutPreview={lut}
        legendMinLabel={labels.minLabel}
        legendMaxLabel={labels.maxLabel}
        classKey={classKey}
        politicalKey={politicalKey}
        onZoomIn={zoomIn}
        onZoomOut={zoomOut}
        onResetCamera={resetCamera}
      />
    </div>
  );
});
