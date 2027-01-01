import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { toBridgeError } from "../../bridge";
import type { EngineBridge, PlateEdit, PlateEditRequest, PlatePreview } from "../../bridge";
import type { PlateStep } from "../../lib/plates";

/** Grid of the live preview: the largest the engine offers, still about ten a second. */
export const PREVIEW_WIDTH = 512;
export const PREVIEW_HEIGHT = 256;

/** What the preview should show. */
interface Wanted extends PlateEditRequest {
  /** Whether a stroke is still being painted, so that it does not count as a change yet. */
  isDraft: boolean;
}

interface UsePlatePreviewArgs {
  bridge: EngineBridge;
  /** Whether plates are being edited; nothing is asked of the engine otherwise. */
  active: boolean;
  steps: readonly PlateStep[];
  /** The stroke being painted, shown on top of the changes made so far. */
  draft: PlateEdit | null;
  /** Must take back a change the engine rejects; `isLatest` tells whether others followed it. */
  onReject: (edit: PlateEdit, message: string, isLatest: boolean) => void;
  /** Called when there is no preview at all, not even without changes. */
  onFail: (message: string) => void;
}

/** The changes as a request to the engine, and a live preview of what they lead to. */
export function usePlatePreview(args: UsePlatePreviewArgs) {
  const { bridge, active, steps, draft, onReject, onFail } = args;
  const [preview, setPreview] = useState<PlatePreview | null>(null);
  /** Sea level at the start of the task, held while plates change. */
  const [startSeaLevelKm, setStartSeaLevelKm] = useState<number | null>(null);
  const [keepOceanShare, setKeepOceanShare] = useState(false);

  const request = useMemo<PlateEditRequest | null>(() => {
    if (!active) return null;
    const edits = steps.map((step) => step.edit);
    return keepOceanShare || startSeaLevelKm === null
      ? { edits }
      : { edits, sea_level_crust_km: startSeaLevelKm };
  }, [active, keepOceanShare, startSeaLevelKm, steps]);
  /** The same, with the stroke being painted. */
  const wanted = useMemo<Wanted | null>(() => {
    if (!request) return null;
    const edits = draft ? [...request.edits, draft] : request.edits;
    return { ...request, edits, isDraft: draft !== null };
  }, [draft, request]);

  // One preview runs at a time; when it is done, the latest request follows and older ones are skipped.
  const wantedRef = useRef<Wanted | null>(null);
  const runningRef = useRef(false);
  /** Counts how often the task was started, so that a late preview cannot reach the next one. */
  const taskRef = useRef(0);

  const clear = useCallback(() => setPreview(null), []);

  /** Starts over for a new task. */
  const reset = useCallback(() => {
    taskRef.current += 1;
    setPreview(null);
    setStartSeaLevelKm(null);
    setKeepOceanShare(false);
  }, []);

  const runPreviews = useCallback(async () => {
    if (runningRef.current) return;
    runningRef.current = true;
    let shown: Wanted | null = null;
    /** Changes already taken back, which requests from before that may still hold. */
    const takenBack = new Set<PlateEdit>();
    while (wantedRef.current !== null && wantedRef.current !== shown) {
      const next: Wanted = wantedRef.current;
      shown = next;
      const { isDraft, ...plates } = next;
      const task = taskRef.current;
      try {
        const result = await bridge.previewPlates({
          ...plates,
          width: PREVIEW_WIDTH,
          height: PREVIEW_HEIGHT,
        });
        if (wantedRef.current === null || task !== taskRef.current) continue;
        setPreview(result);
        setStartSeaLevelKm((level) => level ?? result.sea_level_crust_km);
      } catch (err) {
        const latest = wantedRef.current;
        if (latest === null || task !== taskRef.current) continue;
        const { editIndex, message } = toBridgeError(err);
        // Changes made since then may be fine, so only the engine can tell which one is at fault.
        if (editIndex === undefined && latest !== next) continue;
        const last = plates.edits.length - 1;
        // A stroke may well start on land and only then lead to open water.
        if (isDraft && (editIndex ?? last) === last) continue;
        const rejected = plates.edits[editIndex ?? last];
        if (!rejected) {
          if (latest !== next) continue;
          setPreview(null);
          onFail(message);
          continue;
        }
        if (takenBack.has(rejected) || !latest.edits.includes(rejected)) continue;
        takenBack.add(rejected);
        onReject(rejected, message, latest.edits[latest.edits.length - 1] === rejected);
      }
    }
    runningRef.current = false;
  }, [bridge, onFail, onReject]);

  useEffect(() => {
    wantedRef.current = wanted;
    if (wanted) void runPreviews();
  }, [runPreviews, wanted]);
  useEffect(
    () => () => {
      wantedRef.current = null;
    },
    [],
  );

  return { preview, request, keepOceanShare, setKeepOceanShare, clear, reset };
}
