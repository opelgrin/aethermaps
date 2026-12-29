import { useEffect, useRef, useState } from "react";

import { dispatchHotkey, isEditableEventTarget, type HotkeyHandlers } from "../lib/hotkeys";

/**
 * Listens for the app's keys while `enabled`; returns whether Space is held, which pans the map
 * whatever the tool.
 */
export function useGlobalHotkeys(handlers: HotkeyHandlers, enabled: boolean): boolean {
  const [spaceHeld, setSpaceHeld] = useState(false);
  // One subscription for good; the latest handlers are synced after each render.
  const latestRef = useRef({ handlers, enabled });
  useEffect(() => {
    latestRef.current = { handlers, enabled };
  });

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const latest = latestRef.current;
      if (!latest.enabled) return;
      if (event.code === "Space" && !isEditableEventTarget(event.target)) {
        event.preventDefault();
        setSpaceHeld(true);
        return;
      }
      if (dispatchHotkey(event, latest.handlers)) event.preventDefault();
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.code === "Space") setSpaceHeld(false);
    };
    const onBlur = () => setSpaceHeld(false);

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  return spaceHeld;
}
