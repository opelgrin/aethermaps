export const SEED_ERROR = "The seed must be a non-negative whole number.";

/** Seeds are `u64` in the engine but travel as JSON numbers. */
export function parseSeed(text: string): number | null {
  const seed = /^\d+$/.test(text.trim()) ? Number(text.trim()) : Number.NaN;
  return Number.isSafeInteger(seed) ? seed : null;
}

export function randomSeed(): number {
  return Math.floor(Math.random() * 999_999) + 1;
}
