/**
 * Stamps that may wait for the engine. A quick stroke with a small brush across the whole globe
 * needs about this many, and the engine takes around a second for them on the largest maps.
 */
export const MAX_WAITING_STAMPS = 128;

/**
 * Adds a stamp to those waiting for the engine. If the engine falls behind, every other waiting
 * stamp is left out, so a stroke gets lighter instead of breaking up into dots.
 */
export function queueStamp<T>(waiting: readonly T[], stamp: T): T[] {
  const kept =
    waiting.length < MAX_WAITING_STAMPS ? waiting : waiting.filter((_, i) => i % 2 === 1);
  return [...kept, stamp];
}
