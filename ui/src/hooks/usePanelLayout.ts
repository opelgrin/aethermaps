import { useCallback, useRef, useState } from "react";

const LEFT_PANEL_DEFAULT_PX = 240;
const LEFT_PANEL_MIN_PX = 216;
const LEFT_PANEL_MAX_PX = 380;
const RIGHT_PANEL_DEFAULT_PX = 288;
const RIGHT_PANEL_MIN_PX = 256;
const RIGHT_PANEL_MAX_PX = 480;
const MIN_CENTER_CANVAS_PX = 320;

const LEFT_PANEL_STORAGE_KEY = "aethermaps.leftPanelWidthPx";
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
  const [leftPanelOpen, setLeftPanelOpen] = useState(true);
  const [rightPanelOpen, setRightPanelOpen] = useState(false);
  const [leftTab, setLeftTab] = useState<"layers" | "planet">("layers");
  const [leftPanelWidth, setLeftPanelWidth] = useState<number>(() =>
    readStoredWidth(
      LEFT_PANEL_STORAGE_KEY,
      LEFT_PANEL_DEFAULT_PX,
      LEFT_PANEL_MIN_PX,
      LEFT_PANEL_MAX_PX,
    ),
  );
  const [rightPanelWidth, setRightPanelWidth] = useState<number>(() =>
    readStoredWidth(
      RIGHT_PANEL_STORAGE_KEY,
      RIGHT_PANEL_DEFAULT_PX,
      RIGHT_PANEL_MIN_PX,
      RIGHT_PANEL_MAX_PX,
    ),
  );
  const [resizingPanel, setResizingPanel] = useState<"left" | "right" | null>(null);
  const resizeSessionRef = useRef<{
    side: "left" | "right";
    startX: number;
    startWidth: number;
    pointerId: number;
  } | null>(null);
  const savedPanelsRef = useRef<{ left: boolean; right: boolean }>({ left: true, right: false });

  const toggleZenMode = useCallback(() => {
    if (leftPanelOpen || rightPanelOpen) {
      savedPanelsRef.current = { left: leftPanelOpen, right: rightPanelOpen };
      setLeftPanelOpen(false);
      setRightPanelOpen(false);
    } else {
      const prev = savedPanelsRef.current;
      setLeftPanelOpen(prev.left || !prev.right);
      setRightPanelOpen(prev.right);
    }
  }, [leftPanelOpen, rightPanelOpen]);

  const startPanelResize = useCallback(
    (side: "left" | "right", event: React.PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      event.currentTarget.setPointerCapture(event.pointerId);
      resizeSessionRef.current = {
        side,
        startX: event.clientX,
        startWidth: side === "left" ? leftPanelWidth : rightPanelWidth,
        pointerId: event.pointerId,
      };
      setResizingPanel(side);
    },
    [leftPanelWidth, rightPanelWidth],
  );

  const movePanelResize = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      const session = resizeSessionRef.current;
      if (!session || session.pointerId !== event.pointerId) return;
      const dx = event.clientX - session.startX;
      const viewportW = window.innerWidth;
      if (session.side === "left") {
        const rightOccupied = rightPanelOpen ? rightPanelWidth + 24 : 12;
        const maxAvailable = Math.max(
          LEFT_PANEL_MIN_PX,
          Math.min(LEFT_PANEL_MAX_PX, viewportW - 64 - rightOccupied - MIN_CENTER_CANVAS_PX),
        );
        setLeftPanelWidth(
          Math.round(Math.max(LEFT_PANEL_MIN_PX, Math.min(maxAvailable, session.startWidth + dx))),
        );
      } else {
        const leftOccupied = leftPanelOpen ? 64 + leftPanelWidth + 12 : 68;
        const maxAvailable = Math.max(
          RIGHT_PANEL_MIN_PX,
          Math.min(RIGHT_PANEL_MAX_PX, viewportW - leftOccupied - 12 - MIN_CENTER_CANVAS_PX),
        );
        setRightPanelWidth(
          Math.round(Math.max(RIGHT_PANEL_MIN_PX, Math.min(maxAvailable, session.startWidth - dx))),
        );
      }
    },
    [leftPanelOpen, leftPanelWidth, rightPanelOpen, rightPanelWidth],
  );

  const endPanelResize = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      const session = resizeSessionRef.current;
      if (!session || session.pointerId !== event.pointerId) return;
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      if (session.side === "left") {
        writeStoredWidth(LEFT_PANEL_STORAGE_KEY, leftPanelWidth);
      } else {
        writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, rightPanelWidth);
      }
      resizeSessionRef.current = null;
      setResizingPanel(null);
    },
    [leftPanelWidth, rightPanelWidth],
  );

  const resetPanelWidth = useCallback((side: "left" | "right") => {
    if (side === "left") {
      setLeftPanelWidth(LEFT_PANEL_DEFAULT_PX);
      writeStoredWidth(LEFT_PANEL_STORAGE_KEY, LEFT_PANEL_DEFAULT_PX);
    } else {
      setRightPanelWidth(RIGHT_PANEL_DEFAULT_PX);
      writeStoredWidth(RIGHT_PANEL_STORAGE_KEY, RIGHT_PANEL_DEFAULT_PX);
    }
  }, []);

  const isZen = !leftPanelOpen && !rightPanelOpen;
  const hudInsetLeftPx = leftPanelOpen ? 64 + leftPanelWidth + 12 : 68;
  const hudInsetRightPx = rightPanelOpen ? 12 + rightPanelWidth + 12 : 12;

  return {
    leftPanelOpen,
    setLeftPanelOpen,
    rightPanelOpen,
    setRightPanelOpen,
    leftTab,
    setLeftTab,
    leftPanelWidth,
    rightPanelWidth,
    resizingPanel,
    isZen,
    hudInsetLeftPx,
    hudInsetRightPx,
    toggleZenMode,
    startPanelResize,
    movePanelResize,
    endPanelResize,
    resetPanelWidth,
  };
}
