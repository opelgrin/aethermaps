import { useEffect, useState } from "react";

import type { EngineBridge, PoliticalMap, RealmsMeta } from "../bridge";

interface UsePoliticalMapArgs {
  bridge: EngineBridge;
  /** Summary of the map of the open world; `null` if it has none. */
  realms: RealmsMeta | null;
  /** Tells the worlds apart that were opened one after another. */
  worldCount: number;
  onError: (err: unknown) => void;
}

/** Keeps the political map of the open world loaded. */
export function usePoliticalMap({
  bridge,
  realms,
  worldCount,
  onError,
}: UsePoliticalMapArgs): PoliticalMap | null {
  const [loaded, setLoaded] = useState<{ world: number; map: PoliticalMap } | null>(null);
  // The sea can drown cities and lands of a map that is otherwise the same.
  const version = realms
    ? `${realms.revision}/${realms.outdated}/${realms.flooded_city_count}`
    : null;

  useEffect(() => {
    if (version === null) return;
    let isCurrent = true;
    bridge.fetchPoliticalMap().then(
      (map) => {
        if (isCurrent) setLoaded({ world: worldCount, map });
      },
      (err: unknown) => {
        if (isCurrent) onError(err);
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [bridge, version, worldCount, onError]);

  return version !== null && loaded?.world === worldCount ? loaded.map : null;
}
