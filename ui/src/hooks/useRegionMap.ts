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

/** Data of a region, marked with its revision: it must never show up in another one. */
interface Of<T> {
  revision: number;
  data: T;
}

function dataOf<T>(region: RegionMeta | null, held: Of<T> | null): T | null {
  return held && held.revision === region?.revision ? held.data : null;
}

/** Time each month stays on show while the year plays. */
const MONTH_MS = 650;

interface UseRegionMapArgs {
  bridge: EngineBridge;
  /** The region on show; `null` while the world is. */
  region: RegionMeta | null;
  /** Layer of the world map, which the region starts with if it has it. */
  worldLayer: LayerId;
  onOpenInspector: () => void;
  onError: (err: unknown) => void;
}

/** What the open regional map shows: its layer, month, and the cell under inspection. */
export function useRegionMap({
  bridge,
  region,
  worldLayer,
  onOpenInspector,
  onError,
}: UseRegionMapArgs) {
  const revision = region?.revision ?? null;
  const [chosen, setChosen] = useState<Of<LayerId> | null>(null);
  const [month, setMonth] = useState<number | null>(null);
  const [lastMonth, setLastMonth] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [heldSurface, setSurface] = useState<Of<RegionSurface> | null>(null);
  const [heldRaster, setRaster] = useState<Of<RegionLayer> | null>(null);
  const [heldPin, setPin] = useState<Of<LatLon> | null>(null);
  const [heldReport, setReport] = useState<Of<CellClimateReport> | null>(null);

  const layer = dataOf(region, chosen) ?? (isRegionLayer(worldLayer) ? worldLayer : "elevation");
  const hasMonths = LAYER_SPECS[layer].supportsMonth;
  const layerMonth = hasMonths ? month : null;
  const surface = dataOf(region, heldSurface);
  const raster = dataOf(region, heldRaster);

  useEffect(() => {
    if (revision === null) return;
    let current = true;
    Promise.all([
      bridge.fetchRegionLayer("elevation"),
      bridge.fetchRegionCover(),
      bridge.fetchRegionRivers(),
    ])
      .then(([elevation, cover, rivers]) => {
        if (current) setSurface({ revision, data: { elevation, cover, rivers } });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, onError, revision]);

  // The last layer stays on show until the next one has arrived.
  useEffect(() => {
    if (revision === null) return;
    let current = true;
    bridge
      .fetchRegionLayer(layer, layerMonth ?? undefined)
      .then((data) => {
        if (current) setRaster({ revision, data: { ...data, layer, month: layerMonth } });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, layer, layerMonth, onError, revision]);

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
    const timer = window.setTimeout(() => selectMonth(next), MONTH_MS);
    return () => window.clearTimeout(timer);
  }, [isPlaying, month, selectMonth, shownMonth]);

  const selectLayer = useCallback(
    (next: LayerId) => {
      if (revision !== null) setChosen({ revision, data: next });
    },
    [revision],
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
      if (revision === null) return;
      const inspection = ++inspections.current;
      setPin({ revision, data: point });
      onOpenInspector();
      try {
        const data = await bridge.inspectRegionPoint(point.lat, point.lon);
        // A later click may have been answered first.
        if (inspection === inspections.current) setReport({ revision, data });
      } catch (err) {
        onError(err);
      }
    },
    [bridge, onError, onOpenInspector, revision],
  );

  return {
    layer,
    hasMonths,
    month,
    lastMonth,
    playing: isPlaying,
    surface,
    raster,
    pin: dataOf(region, heldPin),
    report: dataOf(region, heldReport),
    selectLayer,
    pickMonth,
    togglePlaying,
    inspect,
  };
}

export type RegionMap = ReturnType<typeof useRegionMap>;
