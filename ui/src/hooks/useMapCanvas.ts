import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

import type { GpuCapabilities } from "../webgl/SurfaceTextures";

/** What draws a map into a canvas. */
interface CanvasRenderer {
  getGpuCapabilities(): GpuCapabilities;
  dispose(): void;
}

type RendererClass<R> = new (
  canvas: HTMLCanvasElement,
  options: { preserveDrawingBuffer: boolean },
) => R;

/**
 * Creates the renderer of a canvas, and creates it again when the GPU takes its context away.
 * `contextVersion` changes each time: everything uploaded before is gone by then.
 */
export function useGlRenderer<R extends CanvasRenderer>(
  canvasRef: RefObject<HTMLCanvasElement | null>,
  Renderer: RendererClass<R>,
) {
  const rendererRef = useRef<R | null>(null);
  const [glError, setGlError] = useState<string | null>(null);
  const [gpuCaps, setGpuCaps] = useState<GpuCapabilities | null>(null);
  const [contextVersion, setContextVersion] = useState(0);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const initRenderer = () => {
      try {
        rendererRef.current?.dispose();
        // `?glReadback=1` keeps the drawing buffer readable for Playwright pixel assertions.
        const preserveDrawingBuffer = new URLSearchParams(window.location.search).has("glReadback");
        const renderer = new Renderer(canvas, { preserveDrawingBuffer });
        rendererRef.current = renderer;
        setGpuCaps(renderer.getGpuCapabilities());
        setGlError(null);
        setContextVersion((v) => v + 1);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        queueMicrotask(() => setGlError(msg));
      }
    };

    const handleContextLost = (e: Event) => {
      e.preventDefault();
      rendererRef.current = null;
      setGpuCaps(null);
      setGlError("WebGL2 graphics context was lost — waiting for recovery…");
    };

    canvas.addEventListener("webglcontextlost", handleContextLost);
    canvas.addEventListener("webglcontextrestored", initRenderer);
    initRenderer();

    return () => {
      canvas.removeEventListener("webglcontextlost", handleContextLost);
      canvas.removeEventListener("webglcontextrestored", initRenderer);
      rendererRef.current?.dispose();
      rendererRef.current = null;
    };
  }, [Renderer, canvasRef]);

  return { rendererRef, glError, gpuCaps, contextVersion };
}

/** Tracks the size of a map's container, its pixel density, and where the canvas is on the page. */
export function useCanvasSize(
  containerRef: RefObject<HTMLElement | null>,
  canvasRef: RefObject<HTMLCanvasElement | null>,
) {
  const canvasRectRef = useRef<DOMRect | null>(null);
  const [viewport, setViewport] = useState<{ width: number; height: number; dpr: number }>({
    width: 0,
    height: 0,
    dpr: 1,
  });

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const updateSize = () => {
      const rect = container.getBoundingClientRect();
      canvasRectRef.current = canvasRef.current?.getBoundingClientRect() ?? rect;
      const dpr = window.devicePixelRatio || 1;
      setViewport({
        width: Math.max(1, Math.floor(rect.width)),
        height: Math.max(1, Math.floor(rect.height)),
        dpr,
      });
    };

    updateSize();
    const observer = new ResizeObserver(updateSize);
    observer.observe(container);
    window.addEventListener("resize", updateSize);

    let dprMedia: MediaQueryList | null = null;
    const subscribeDpr = () => {
      dprMedia?.removeEventListener("change", onDprChange);
      if (typeof window.matchMedia === "function") {
        dprMedia = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
        dprMedia.addEventListener("change", onDprChange);
      }
    };
    const onDprChange = () => {
      updateSize();
      subscribeDpr();
    };
    subscribeDpr();

    return () => {
      observer.disconnect();
      window.removeEventListener("resize", updateSize);
      dprMedia?.removeEventListener("change", onDprChange);
    };
  }, [canvasRef, containerRef]);

  return { viewport, canvasRectRef };
}

/** Lets everything that changes a map share one frame, drawn by the latest `redrawRef`. */
export function useRedrawFrame() {
  const frameRef = useRef<number | null>(null);
  const redrawRef = useRef<() => void>(() => {});
  const scheduleRedraw = useCallback(() => {
    if (frameRef.current !== null) return;
    frameRef.current = window.requestAnimationFrame(() => {
      frameRef.current = null;
      redrawRef.current();
    });
  }, []);
  useEffect(
    () => () => {
      if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    },
    [],
  );
  return { scheduleRedraw, redrawRef };
}
