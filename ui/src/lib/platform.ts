export type Platform = "macos" | "windows" | "linux";

/** Anything that is neither macOS nor Windows follows the Linux (Ctrl-based) conventions. */
export function detectPlatform(userAgent: string): Platform {
  if (/Mac/i.test(userAgent)) return "macos";
  if (/Windows/i.test(userAgent)) return "windows";
  return "linux";
}

export const PLATFORM: Platform = detectPlatform(
  typeof navigator === "undefined" ? "" : navigator.userAgent,
);
