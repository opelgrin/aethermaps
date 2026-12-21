import { useEffect } from "react";

/**
 * Warns before closing the tab/window while `dirty` (browser dev + Tauri desktop).
 *
 * Kept out of `App` so the long-lived listener does not retain a render's session and rasters.
 */
export function useUnsavedChangesWarning(dirty: boolean): void {
  useEffect(() => {
    if (!dirty) return;
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [dirty]);
}
