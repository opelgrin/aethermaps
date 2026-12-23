import { useCallback, useEffect, useRef, useState } from "react";

// Keep the cheaper backing buffer across wheel bursts and adjoining strokes.
const SETTLE_MS = 220;

export function useMapInteraction() {
  const [active, setActive] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  const dragging = useRef(false);

  const settle = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setActive(false), SETTLE_MS);
  }, []);

  const zoom = useCallback(() => {
    setActive(true);
    if (!dragging.current) settle();
  }, [settle]);

  const startDrag = useCallback(() => {
    if (dragging.current) return;
    dragging.current = true;
    window.clearTimeout(timer.current);
    setActive(true);
  }, []);

  const endDrag = useCallback(() => {
    if (!dragging.current) return;
    dragging.current = false;
    settle();
  }, [settle]);

  useEffect(() => () => window.clearTimeout(timer.current), []);
  return { active, zoom, startDrag, endDrag };
}
