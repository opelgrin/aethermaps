/**
 * Effect body for an async event subscription: returns a cleanup that also unlistens when teardown
 * happens before the subscription has resolved. `isActive` lets handlers ignore late events.
 */
export function listenUntilCleanup(
  subscribe: (isActive: () => boolean) => Promise<() => void> | undefined,
): () => void {
  let active = true;
  let unlisten: (() => void) | null = null;
  void subscribe(() => active)?.then((fn) => {
    if (!active) {
      fn();
      return;
    }
    unlisten = fn;
  });
  return () => {
    active = false;
    unlisten?.();
  };
}
