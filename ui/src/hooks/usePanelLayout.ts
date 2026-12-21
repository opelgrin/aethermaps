import { useCallback, useRef, useState } from "react";

const RIGHT_PANEL_DEFAULT_PX = 288;
const RIGHT_PANEL_MIN_PX = 256;
const RIGHT_PANEL_MAX_PX = 480;
const MIN_CENTER_CANVAS_PX = 320;
const TOOL_RAIL_CLEARANCE_PX = 68;

const RIGHT_PANEL_STORAGE_KEY = "aethermaps.rightPanelWidthPx";

function readStoredWidth(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return fallback;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) return fallback;
    return Math.round(Math.max(min, Math.min(max, parsed)));
  } catch {
    return fallback;
  }
}

function writeStoredWidth(key: string, widthPx: number): void {
  try {
    window.localStorage.setItem(key, String(Math.round(widthPx)));
  } catch {
    // Ignore restricted storage environments.
  }
}

export function usePanelLayout() {
  const [layersPopoverOpen, setLayersPopoverOpen] = useState(false);
  const [rightPanelOpen, setRightPanelOpen] = useState(false);
  const [rightTab, setRightTab] = useState<"inspector" | "planet">("inspector");
  const [rightPanelWidth, setRightPanelWidth] = useState<number>(() =>
    readStoredWidth(
      RIGHT_PANEL_STORAGE_KEY,
      RIGHT_PANEL_DEFAULT_PX,
      RIGHT_PANEL_MIN_PX,
      RIGHT_PANEL_MAX_PX,
    ),
  );
  const [resizingPanel, setResizingPanel] = useState<"right" | null>(null);
  const [isZen, setIsZen] = useState(false);
  const resizeSessionRef = useRef<{
    startX: number;
    startWidth: number;
    pointerId: number;
  } | null>(null);
  const savedPanelsRef = useRef<{ layers: boolean; right: boolean }>({
    layers: false,
    right: true,
  });

  const toggleLayersPopover = useCallback(() => {
    setIsZen(false);
    setLayersPopoverOpen((o) => !o);
  }, []);

  const closeLayersPopover = useCallback(() => {
    setLayersPopoverOpen(false);
  }, []);

  const toggleRightPanel = useCallback(() => {
    setIsZen(false);
    setRightPanelOpen((o) => !o);
  }, []);

  const openInspectorPanel = useCallback(() => {
    setIsZen(false);
    setRightTab("inspector");
    setRightPanelOpen(true);
  }, []);

  const closeRightPanel = useCallback(() => {
    setRightPanelOpen(false);
  }, []);

  const toggleZenMode = useCallback(() => {
    if (!isZen && (rightPanelOpen || layersPopoverOpen)) {
      savedPanelsRef.current = { layers: layersPopoverOpen, right: rightPanelOpen };
      setLayersPopoverOpen(false);
      setRightPanelOpen(false);
      setIsZen(true);
    } else if (isZen) {
      const prev = savedPanelsRef.current;
      setLayersPopoverOpen(prev.layers);
      setRightPanelOpen(prev.right || !prev.layers);
      setIsZen(false);
    } else {
      // Panels are already closed and not in Zen; toggle into Zen to mark focus mode clearly.
      savedPanelsRef.current = { layers: false, right: true };
      setIsZen(true);
    }
  }, [isZen, layersPopoverOpen, rightPanelOpen]);

  const startRightResize = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      event.currentTarget.setPointerCapture(event.pointerId);
      resizeSessionRef.current = {
        startX: event.clientX,
        startWidth: rightPanelWidth,
        pointerId: event.pointerId,
      };
      setResizingPanel("right");
    },
    [rightPanelWidth],
  );

  const movePanelResize = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    const session = resizeSessionRef.current;
    if (!session || session.pointerId !== event.pointerId) return;
    const dx = event.clientX - session.startX;
    const viewportW = window.innerWidth;
    const maxAvailable = Math.max(
      RIGHT_PANEL_MIN_PX,
      Math.min(RIGHT_PANEL_MAX_PX, viewportW - TOOL_RAIL_CLEARANCE_PX - 12 - MIN_CENTER_CANVAS_PX),
    );
    setRightPanelWidth(
      Math.round(Math.max(RIGHT_PANEL_MIN_PX, Math.min(maxAvailable, session.startWidth - dx))),
    );
  }, []);

  const endPanelResize = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      const session = resizeSessionRef.current;
      if (!session || session.pointerId !== event.pointerId) return;
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, rightPanelWidth);
      resizeSessionRef.current = null;
      setResizingPanel(null);
    },
    [rightPanelWidth],
  );

  const resetRightWidth = useCallback(() => {
    setRightPanelWidth(RIGHT_PANEL_DEFAULT_PX);
    writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, RIGHT_PANEL_DEFAULT_PX);
  }, []);

  const hudInsetLeftPx = TOOL_RAIL_CLEARANCE_PX;
  const hudInsetRightPx = rightPanelOpen ? 12 + rightPanelWidth + 12 : 12;

  return {
    layersPopoverOpen,
    setLayersPopoverOpen,
    toggleLayersPopover,
    closeLayersPopover,
    rightPanelOpen,
    setRightPanelOpen,
    toggleRightPanel,
    openInspectorPanel,
    closeRightPanel,
    rightTab,
    setRightTab,
    rightPanelWidth,
    resizingPanel,
    isZen,
    hudInsetLeftPx,
    hudInsetRightPx,
    toggleZenMode,
    startRightResize,
    movePanelResize,
    endPanelResize,
    resetRightWidth,
  };
}
