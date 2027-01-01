import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  isRegionLayer,
  LAYER_SPECS,
  type CellClimateReport,
  type EngineBridge,
  type LayerId,
  type LayerRaster,
  type PoliticalMap,
  type RealmEdit,
  type RegionalEdit,
  type RegionalRealmSettings,
  type RegionMeta,
  type RegionRealmsView,
  type RegionRivers,
  type WorldMeta,
} from "../bridge";
import type { LatLon } from "../lib/globe";
import {
  createPoliticalGuide,
  pickedProvinces,
  pickLand,
  type RegionalPick,
} from "../lib/realmSelection";
import {
  hasRegionalPick,
  placeOnMap,
  provinceFinder,
  type RegionalTool,
} from "../lib/regionalPolitical";
import { frameCenter, RegionProjection } from "../lib/regions";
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
  /** Revision of the world's saved political map, so live projection refreshes on world edits. */
  worldRealmsRevision?: number;
  /** The world's political map, which names the land and the cities of the region. */
  worldPolitical?: PoliticalMap | null;
  onApplyMeta?: (meta: WorldMeta) => void;
  onEditWorldRealm?: (edit: RealmEdit) => Promise<boolean>;
  onOpenInspector: () => void;
  onError: (err: unknown) => void;
}

/** What the open regional map shows: its layer, month, political overlay, and cell under inspection. */
export function useRegionMap({
  bridge,
  region,
  worldCount,
  worldLayer,
  worldRealmsRevision = 0,
  worldPolitical = null,
  onApplyMeta,
  onEditWorldRealm,
  onOpenInspector,
  onError,
}: UseRegionMapArgs) {
  // Tells every build of every region apart. IDs and revisions start over in each world.
  const key = region ? `${worldCount}/${region.id}/${region.revision}` : null;
  const realmsKey =
    key && worldRealmsRevision > 0
      ? `${key}/${worldRealmsRevision}/${region?.realms_meta?.revision ?? 0}`
      : null;
  const [chosen, setChosen] = useState<Of<LayerId> | null>(null);
  const [month, setMonth] = useState<number | null>(null);
  const [lastMonth, setLastMonth] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [heldSurface, setSurface] = useState<Of<RegionSurface> | null>(null);
  const [heldRaster, setRaster] = useState<Of<RegionLayer> | null>(null);
  const [heldPin, setPin] = useState<Of<LatLon> | null>(null);
  const [heldReport, setReport] = useState<Of<CellClimateReport> | null>(null);
  const [heldRealms, setRealms] = useState<Of<RegionRealmsView | null> | null>(null);
  const [heldSelection, setSelection] = useState<Of<RegionalPick | null> | null>(null);
  const [heldEditingRealms, setHeldEditingRealms] = useState<Of<boolean> | null>(null);
  const [tool, setTool] = useState<RegionalTool>("inspect");
  const [realmsBusy, setRealmsBusy] = useState(false);

  const hasWorldRealms = worldRealmsRevision > 0;
  const editingRealms = hasWorldRealms && (dataOf(key, heldEditingRealms) ?? false);
  const defaultLayer =
    isRegionLayer(worldLayer) && (hasWorldRealms || (worldLayer !== "realms" && worldLayer !== "population"))
      ? worldLayer
      : "elevation";
  const layer = dataOf(key, chosen) ?? defaultLayer;
  const hasMonths = LAYER_SPECS[layer].supportsMonth;
  const layerMonth = hasMonths ? month : null;
  const surface = dataOf(key, heldSurface);
  const raster = dataOf(key, heldRaster);
  // The last political map of the region stays on show until the next one has arrived.
  const regionRealms =
    realmsKey !== null && heldRealms?.key.startsWith(`${key}/`) ? heldRealms.data : null;
  const guide = useMemo(
    () => worldPolitical && createPoliticalGuide(worldPolitical),
    [worldPolitical],
  );
  const picked = dataOf(key, heldSelection);
  // An edit may have removed what was picked. Before the first map arrives, there is no telling.
  const selection =
    picked && guide && (!regionRealms || hasRegionalPick(guide, regionRealms, picked))
      ? picked
      : null;
  const selectedProvinces = useMemo(
    () =>
      guide && selection && selection.kind !== "settlement" ? pickedProvinces(guide, selection) : [],
    [guide, selection],
  );
  /** Province at a place of the region; `null` where nobody rules. */
  const provinceOf = useMemo(() => {
    if (!region || !regionRealms) return null;
    const projection = new RegionProjection(frameCenter(region));
    const find = provinceFinder(regionRealms.projected);
    return (point: LatLon) => find(projection.toMap(point));
  }, [region, regionRealms]);
  const pin = dataOf(key, heldPin);

  // Cache fetched regional layers for the open region so switching back to Population/Realms is instant.
  const layerCache = useRef<{ scope: string; entries: Map<string, LayerRaster> }>({
    scope: "",
    entries: new Map(),
  });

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
    const isPoliticalLayer = layer === "realms" || layer === "population";
    const scope = `${key}/${worldRealmsRevision}`;
    if (layerCache.current.scope !== scope) {
      layerCache.current = { scope, entries: new Map() };
    }
    const cacheId = `${layer}/${layerMonth ?? "annual"}/${isPoliticalLayer ? worldRealmsRevision : 0}`;
    const cached = layerCache.current.entries.get(cacheId);
    if (cached) {
      setRaster({ key, data: { ...cached, layer, month: layerMonth } });
      return () => {
        current = false;
      };
    }
    const request =
      layer === "elevation"
        ? fetchHeights(key)
        : bridge.fetchRegionLayer(layer, layerMonth ?? undefined);
    request
      .then((data) => {
        if (layerCache.current.scope === scope) {
          layerCache.current.entries.set(cacheId, data);
        }
        if (current) setRaster({ key, data: { ...data, layer, month: layerMonth } });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, fetchHeights, layer, layerMonth, onError, key, worldRealmsRevision]);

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

  // Fetch live-projected world features and any generated regional towns/villages.
  useEffect(() => {
    if (realmsKey === null || !bridge.fetchRegionRealms) return;
    let current = true;
    bridge
      .fetchRegionRealms()
      .then((data) => {
        if (current) setRealms({ key: realmsKey, data });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, onError, realmsKey]);

  const runRealmsOp = useCallback(
    async (op: () => Promise<WorldMeta>) => {
      setRealmsBusy(true);
      try {
        const meta = await op();
        onApplyMeta?.(meta);
      } catch (err) {
        onError(err);
      } finally {
        setRealmsBusy(false);
      }
    },
    [onApplyMeta, onError],
  );

  const generateRealms = useCallback(
    (settings: RegionalRealmSettings) => {
      void runRealmsOp(() => bridge.generateRegionRealms(settings));
    },
    [bridge, runRealmsOp],
  );

  const updateRealms = useCallback(() => {
    void runRealmsOp(() => bridge.updateRegionRealms());
  }, [bridge, runRealmsOp]);

  const editRealms = useCallback(
    (edit: RegionalEdit) => {
      void runRealmsOp(() => bridge.editRegionRealms(edit));
    },
    [bridge, runRealmsOp],
  );

  const undoRealms = useCallback(() => {
    void runRealmsOp(() => bridge.undoRegionRealms());
  }, [bridge, runRealmsOp]);

  const redoRealms = useCallback(() => {
    void runRealmsOp(() => bridge.redoRegionRealms());
  }, [bridge, runRealmsOp]);

  const renameWorldCity = useCallback(
    (cityId: number, name: string) => {
      if (!onEditWorldRealm) return;
      void onEditWorldRealm({ kind: "rename_city", id: cityId, name });
    },
    [onEditWorldRealm],
  );

  const enterEditRealms = useCallback(() => {
    if (key === null || !hasWorldRealms) return;
    setHeldEditingRealms({ key, data: true });
    setTool("inspect");
  }, [hasWorldRealms, key]);

  /** Goes back to browsing, where the inspector shows what was selected. */
  const leaveEditRealms = useCallback(() => {
    if (key === null) return;
    setHeldEditingRealms({ key, data: false });
    setTool("inspect");
    if (selection) onOpenInspector();
  }, [key, onOpenInspector, selection]);

  const toggleEditRealms = editingRealms ? leaveEditRealms : enterEditRealms;

  const putDownTool = useCallback(() => {
    setTool("inspect");
  }, []);

  /** Selects something, or nothing. Its facts take the place of those of a clicked cell. */
  const select = useCallback(
    (pick: RegionalPick | null) => {
      if (key === null) return;
      setSelection({ key, data: pick });
      setPin(null);
      if (pick && !editingRealms) onOpenInspector();
    },
    [editingRealms, key, onOpenInspector],
  );

  /** Takes one step back, like on the world map; `false` when Escape is not for the region. */
  const escape = useCallback((): boolean => {
    if (tool !== "inspect") setTool("inspect");
    else if (selection) select(null);
    else if (editingRealms) leaveEditRealms();
    else return false;
    return true;
  }, [editingRealms, leaveEditRealms, select, selection, tool]);

  /** Uses the tool in hand on a place; `false` if the click is there to select. */
  const applyToolAt = useCallback(
    ({ lat, lon }: LatLon, hit: RegionalPick | null): boolean => {
      if (!editingRealms || tool === "inspect") return false;
      const at = { lat_deg: lat, lon_deg: lon };
      if (tool !== "move") {
        editRealms({ kind: "add", tier: tool === "add_town" ? "town" : "village", ...at });
      } else if (selection?.kind === "settlement") {
        editRealms({ kind: "move", settlement: selection.id, ...at });
      } else {
        // The first click picks what to move, which only works for settlements of the region.
        if (hit?.kind === "settlement") select(hit);
        return true;
      }
      setTool("inspect");
      return true;
    },
    [editRealms, editingRealms, select, selection, tool],
  );

  const isPoliticalLayer = layer === "realms" || layer === "population";
  /** A click on the map, on the city or settlement `hit` or beside all of them. */
  const clickMap = useCallback(
    ({ lat, lon, isLand }: LatLon & { isLand: boolean }, hit: RegionalPick | null) => {
      if (key === null || applyToolAt({ lat, lon }, hit)) return;
      if (hit) {
        select(hit);
      } else if (isPoliticalLayer && isLand && guide && provinceOf) {
        select(pickLand(guide, selection, provinceOf({ lat, lon })));
      } else {
        select(null);
        if (editingRealms) return;
        setPin({ key, data: { lat, lon } });
        onOpenInspector();
      }
    },
    [
      applyToolAt, editingRealms, guide, isPoliticalLayer, key, onOpenInspector, provinceOf, select,
      selection,
    ],
  );

  const selectedPlace = selection && regionRealms && placeOnMap(regionRealms, selection);
  const reportAt = editingRealms ? null : (selectedPlace ?? pin);
  const [lat, lon] = [reportAt?.lat ?? null, reportAt?.lon ?? null];
  const reportKey = key === null || lat === null || lon === null ? null : `${key}/${lat}/${lon}`;
  useEffect(() => {
    if (reportKey === null || lat === null || lon === null) return;
    let current = true;
    bridge
      .inspectRegionPoint(lat, lon)
      .then((data) => {
        if (current) setReport({ key: reportKey, data });
      })
      .catch((err: unknown) => {
        if (current) onError(err);
      });
    return () => {
      current = false;
    };
  }, [bridge, lat, lon, onError, reportKey]);

  const [undoDepth, redoDepth] = [regionRealms?.undo_depth ?? 0, regionRealms?.redo_depth ?? 0];
  /** History of the settlements, which only changes while editing them. */
  const history = {
    canUndo: editingRealms && undoDepth > 0 && !realmsBusy,
    canRedo: editingRealms && redoDepth > 0 && !realmsBusy,
    undo: () => {
      if (editingRealms && undoDepth > 0 && !realmsBusy) undoRealms();
    },
    redo: () => {
      if (editingRealms && redoDepth > 0 && !realmsBusy) redoRealms();
    },
  };

  return {
    layer,
    isPoliticalLayer,
    hasMonths,
    month,
    lastMonth,
    playing: isPlaying,
    surface,
    raster,
    pin,
    report: dataOf(reportKey, heldReport),
    regionRealms,
    guide,
    provinceOf,
    selection,
    selectedProvinces,
    editingRealms,
    tool,
    setTool,
    putDownTool,
    enterEditRealms,
    leaveEditRealms,
    toggleEditRealms,
    escape,
    realmsBusy,
    generateRealms,
    updateRealms,
    editRealms,
    history,
    renameWorldCity,
    select,
    clickMap,
    selectLayer,
    pickMonth,
    togglePlaying,
  };
}

export type RegionMap = ReturnType<typeof useRegionMap>;
