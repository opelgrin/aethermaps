import { useEffect, useState } from "react";

import { errorText } from "../../bridge";

interface DebouncedPreviewState<Res> {
  data: Res | null;
  loading: boolean;
  error: string | null;
}

/**
 * Fetches a debounced preview whenever `request` changes, discarding stale responses and clearing
 * the loading flag if `request` becomes `null` (e.g. while a seed input is invalid).
 */
export function useDebouncedPreview<Req, Res>(
  request: Req | null,
  fetcher: (req: Req) => Promise<Res>,
  debounceMs: number,
): DebouncedPreviewState<Res> {
  const [data, setData] = useState<Res | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!request) return;
    let stale = false;
    const timer = window.setTimeout(() => {
      setLoading(true);
      void fetcher(request)
        .then((next) => {
          if (stale) return;
          setData(next);
          setError(null);
        })
        .catch((err: unknown) => {
          if (!stale) setError(errorText(err));
        })
        .finally(() => {
          if (!stale) setLoading(false);
        });
    }, debounceMs);
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
  }, [request, fetcher, debounceMs]);

  return { data, loading: request !== null && loading, error };
}
