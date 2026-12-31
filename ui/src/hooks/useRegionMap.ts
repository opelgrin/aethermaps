import { useCallback, useEffect, useRef, useState } from "react";

import {
  isRegionLayer,
  LAYER_SPECS,
  type CellClimateReport,
  type EngineBridge,
  type LayerId,
  type LayerRaster,
  type RegionMeta,
  type RegionRivers,
} from "../bridge";
import type { LatLon } from "../lib/globe";
import { MONTH_ON_SHOW_MS } from "./useWorldSession";

/** What a region shows whatever the layer. */
export interface RegionSurface {
  elevation: LayerRaster;
  /** Ids of `REGION_COVER`. */
  cover: LayerRaster;
  rivers: RegionRivers;
}

export interface RegionLayer extends LayerRaster {
  layer: LayerId;
  month: number | null;
}

/** Data of a region, marked with the `key` of its build: it must never show up in another one. */
interface Of<T> {
  key: string;
  data: T;
}

function dataOf<T>(key: string | null, held: Of<T> | null): T | null {
  return held && held.key === key ? held.data : null;
}

interface UseRegionMapArgs {
  bridge: EngineBridge;
  /** The region on show; `null` while the world is. */
  region: RegionMeta | null;
  /** Number of worlds opened so far, to tell their regions apart. */
  worldCount: number;
  /** Layer of the world map, which the region starts with if it has it. */
  worldLayer: LayerId;
  onOpenInspector: () => void;
  onError: (err: unknown) => void;
}

/** What the open regional map shows: its layer, month, and the cell under inspection. */
export function useRegionMap({
  bridge,
  region,
  worldCount,
  worldLayer,
  onOpenInspector,
  onError,
}: UseRegionMapArgs) {
  // Tells every build of every region apart. IDs and revisions start over in each world.
  const key = region ? `${worldCount}/${region.id}/${region.revision}` : null;
  const [chosen, setChosen] = useState<Of<LayerId> | null>(null);
  const [month, setMonth] = useState<number | null>(null);
  const [lastMonth, setLastMonth] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [heldSurface, setSurface] = useState<Of<RegionSurface> | null>(null);
  const [heldRaster, setRaster] = useState<Of<RegionLayer> | null>(null);
  const [heldPin, setPin] = useState<Of<LatLon> | null>(null);
  const [heldReport, setReport] = useState<Of<CellClimateReport> | null>(null);

  const layer = dataOf(key, chosen) ?? (isRegionLayer(worldLayer) ? worldLayer : "elevation");
  const hasMonths = LAYER_SPECS[layer].supportsMonth;
  const layerMonth = hasMonths ? month : null;
  const surface = dataOf(key, heldSurface);
  const raster = dataOf(key, heldRaster);

  // The surface of every region needs its heights, so the layer that shows them can share them.
  const heights = useRef<Of<Promise<LayerRaster>> | null>(null);
  const fetchHeights = useCallback(
    (key: string) => {
      if (heights.current?.key !== key) {
        const data = bridge.fetchRegionLayer("elevation");
        heights.current = { key, data };
        // Another try may succeed.
        data.catch(() => {
          if (heights.current?.data === data) heights.current = null;
        });
      }
      return heights.current.data;
    },
    [bridge],
  );

  useEffect(() => {
    if (key === null) return;
    let current = true;
    Promise.all([
      fetchHeights(key),
      bridge.fetchRegionCover(),
      bridge.fetchRegionRivers(),
    ])
      .then(([elevation, cover, rivers]) => {
        if (current) setSurface({ key, data: { elevation, cover, rivers } });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, fetchHeights, onError, key]);

  // The last layer stays on show until the next one has arrived.
  useEffect(() => {
    if (key === null) return;
    let current = true;
    const request =
      layer === "elevation"
        ? fetchHeights(key)
        : bridge.fetchRegionLayer(layer, layerMonth ?? undefined);
    request
      .then((data) => {
        if (current) setRaster({ key, data: { ...data, layer, month: layerMonth } });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, fetchHeights, layer, layerMonth, onError, key]);

  const selectMonth = useCallback((next: number | null) => {
    setMonth(next);
    if (next !== null) setLastMonth(next);
  }, []);

  const isPlaying = playing && region !== null && hasMonths;
  const shownMonth = raster?.layer === layer ? raster.month : undefined;
  // A month only gives way to the next once it is on show, however long it took to load.
  useEffect(() => {
    if (!isPlaying || shownMonth !== month) return;
    const next = month === null ? 0 : (month + 1) % 12;
    const timer = window.setTimeout(() => selectMonth(next), MONTH_ON_SHOW_MS);
    return () => window.clearTimeout(timer);
  }, [isPlaying, month, selectMonth, shownMonth]);

  const selectLayer = useCallback(
    (next: LayerId) => {
      if (key !== null) setChosen({ key, data: next });
    },
    [key],
  );
  const pickMonth = useCallback(
    (next: number | null) => {
      setPlaying(false);
      selectMonth(next);
    },
    [selectMonth],
  );
  const togglePlaying = useCallback(() => setPlaying((on) => !on), []);

  const inspections = useRef(0);
  const inspect = useCallback(
    async (point: LatLon) => {
      if (key === null) return;
      const inspection = ++inspections.current;
      setPin({ key, data: point });
      onOpenInspector();
      try {
        const data = await bridge.inspectRegionPoint(point.lat, point.lon);
        // A later click may have been answered first.
        if (inspection === inspections.current) setReport({ key, data });
      } catch (err) {
        onError(err);
      }
    },
    [bridge, onError, onOpenInspector, key],
  );

  return {
    layer,
    hasMonths,
    month,
    lastMonth,
    playing: isPlaying,
    surface,
    raster,
    pin: dataOf(key, heldPin),
    report: dataOf(key, heldReport),
    selectLayer,
    pickMonth,
    togglePlaying,
    inspect,
  };
}

export type RegionMap = ReturnType<typeof useRegionMap>;
