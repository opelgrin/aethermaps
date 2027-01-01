import { useEffect, useMemo, useRef, useState } from "react";

import type { EngineBridge, PlatePreview } from "../bridge";
import { buildBoundaryGeometry, buildPlateLut, plateClassIds } from "../webgl/plateLayer";
import { PREVIEW_HEIGHT, PREVIEW_WIDTH } from "./plate-editor/usePlatePreview";

interface UsePlateSnapshotArgs {
  bridge: EngineBridge;
  worldCount: number;
  hasPlates: boolean;
  rebuilding: boolean;
  /** Only fetches when the read-only Plates layer or Plate Lines overlay is turned on. */
  enabled: boolean;
  onError: (err: unknown) => void;
}

/**
 * Lazily loads the world's base tectonic plates and boundary lines for read-only viewing
 * (the Plates layer and Plate Lines overlay). Refetches after a new world or plate rebuild.
 */
export function usePlateSnapshot({
  bridge,
  worldCount,
  hasPlates,
  rebuilding,
  enabled,
  onError,
}: UsePlateSnapshotArgs) {
  const [loaded, setLoaded] = useState<{ key: string; preview: PlatePreview } | null>(null);
  const [revision, setRevision] = useState(0);
  const wasRebuilding = useRef(false);

  useEffect(() => {
    if (wasRebuilding.current && !rebuilding) {
      setRevision((r) => r + 1);
    }
    wasRebuilding.current = rebuilding;
  }, [rebuilding]);

  const key = `${worldCount}/${revision}`;
  const isFresh = loaded?.key === key;

  useEffect(() => {
    if (!enabled || !hasPlates || rebuilding || isFresh) return;
    let isCurrent = true;
    bridge.previewPlates({ edits: [], width: PREVIEW_WIDTH, height: PREVIEW_HEIGHT }).then(
      (preview) => {
        if (isCurrent) setLoaded({ key, preview });
      },
      (err: unknown) => {
        if (isCurrent) onError(err);
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [bridge, enabled, hasPlates, isFresh, key, onError, rebuilding]);

  const preview = hasPlates && isFresh ? loaded.preview : null;
  const classIds = useMemo(() => (preview ? plateClassIds(preview.plate) : null), [preview]);
  const boundaries = useMemo(
    () => (preview ? buildBoundaryGeometry(preview, null) : null),
    [preview],
  );
  const lut = useMemo(() => buildPlateLut(null), []);

  return useMemo(
    () => (preview && classIds ? { preview, classIds, boundaries, lut } : null),
    [boundaries, classIds, lut, preview],
  );
}
