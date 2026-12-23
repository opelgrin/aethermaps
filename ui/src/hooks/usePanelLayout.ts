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

const REMEMBER_WIDTH_KEY = "aethermaps.rememberPanelWidth";

export function usePanelLayout() {
  const [rememberWidth, setRememberWidth] = useState(() => {
    try {
      return localStorage.getItem(REMEMBER_WIDTH_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [layersPopoverOpen, setLayersPopoverOpen] = useState(false);
  const [rightPanelOpen, setRightPanelOpen] = useState(false);
  const [rightTab, setRightTab] = useState<"inspector" | "planet">("inspector");
  const [rightPanelWidth, setRightPanelWidth] = useState<number>(() =>
    !rememberWidth
      ? RIGHT_PANEL_DEFAULT_PX
      : readStoredWidth(
          RIGHT_PANEL_STORAGE_KEY,
          RIGHT_PANEL_DEFAULT_PX,
          RIGHT_PANEL_MIN_PX,
          RIGHT_PANEL_MAX_PX,
        ),
  );
  const [resizing, setResizing] = useState(false);
  const isZen = !rightPanelOpen && !layersPopoverOpen;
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
    setLayersPopoverOpen((o) => !o);
  }, []);

  const closeLayersPopover = useCallback(() => {
    setLayersPopoverOpen(false);
  }, []);

  const toggleRightPanel = useCallback(() => {
    setRightPanelOpen((o) => !o);
  }, []);

  const openInspectorPanel = useCallback(() => {
    setRightTab("inspector");
    setRightPanelOpen(true);
  }, []);

  const closeRightPanel = useCallback(() => {
    setRightPanelOpen(false);
  }, []);

  const toggleZenMode = useCallback(() => {
    if (isZen) {
      setLayersPopoverOpen(savedPanelsRef.current.layers);
      setRightPanelOpen(savedPanelsRef.current.right);
    } else {
      savedPanelsRef.current = { layers: layersPopoverOpen, right: rightPanelOpen };
      setLayersPopoverOpen(false);
      setRightPanelOpen(false);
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
      setResizing(true);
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
      if (rememberWidth) writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, rightPanelWidth);
      resizeSessionRef.current = null;
      setResizing(false);
    },
    [rememberWidth, rightPanelWidth],
  );

  function changeRememberWidth(enabled: boolean) {
    setRememberWidth(enabled);
    try {
      localStorage.setItem(REMEMBER_WIDTH_KEY, String(enabled));
      if (enabled) writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, rightPanelWidth);
      else localStorage.removeItem(RIGHT_PANEL_STORAGE_KEY);
    } catch {
      // Keep the session preference even if storage is unavailable.
    }
  }

  const resetRightWidth = useCallback(() => {
    setRightPanelWidth(RIGHT_PANEL_DEFAULT_PX);
    writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, RIGHT_PANEL_DEFAULT_PX);
  }, []);

  const hudInsetLeftPx = TOOL_RAIL_CLEARANCE_PX;
  const hudInsetRightPx = rightPanelOpen ? 12 + rightPanelWidth + 12 : 12;

  return {
    rememberWidth,
    changeRememberWidth,
    layersPopoverOpen,
    toggleLayersPopover,
    closeLayersPopover,
    rightPanelOpen,
    toggleRightPanel,
    openInspectorPanel,
    closeRightPanel,
    rightTab,
    setRightTab,
    rightPanelWidth,
    resizing,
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
