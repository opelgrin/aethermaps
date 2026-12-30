import type { GpuCapabilities } from "../webgl/SurfaceTextures";
import type { ClassificationMode } from "../webgl/types";

export type RenderQuality = "auto" | "performance" | "balanced" | "high";

export interface RenderPreferences {
  classification: ClassificationMode;
  quality: RenderQuality;
  adaptive: boolean;
}

export const DEFAULT_RENDER_PREFERENCES: RenderPreferences = {
  quality: "auto",
  adaptive: true,
  classification: "scientific",
};
const STORAGE_KEY = "aethermaps.rendering";

export function readRenderPreferences(): RenderPreferences {
  try {
    const { quality, adaptive, classification }: Partial<Record<keyof RenderPreferences, unknown>> =
      JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    return {
      classification: classification === "cartographic" ? classification : "scientific",
      quality:
        quality === "performance" || quality === "balanced" || quality === "high"
          ? quality
          : "auto",
      adaptive: typeof adaptive === "boolean" ? adaptive : true,
    };
  } catch {
    return DEFAULT_RENDER_PREFERENCES;
  }
}

export function saveRenderPreferences(value: RenderPreferences) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
    // The in-memory choice still applies when storage is restricted.
  }
}

// Auto budgets 2.4 megapixels for extra samples. Manual float filtering
// needs several texture fetches per sample, so use a smaller budget there.
const AUTO_PIXELS = 2_400_000;
const MAX_PIXELS = 3840 * 2160;

export function mapResolution(
  viewport: { width: number; height: number; dpr: number },
  caps: GpuCapabilities,
  preferences: Pick<RenderPreferences, "quality" | "adaptive">,
  interacting: boolean,
) {
  const { width, height, dpr } = viewport;
  const pixels = Math.max(1, width * height);
  const native = Math.min(dpr, 2);
  const budget = caps.floatLinearSupported ? AUTO_PIXELS : AUTO_PIXELS / 2;
  const targets = {
    performance: native,
    balanced: 1.5,
    high: 2,
    auto: pixels * 4 <= budget ? 2 : pixels * 2.25 <= budget ? 1.5 : native,
  };
  // Targets are absolute pixels per CSS pixel, never multipliers on top of DPR.
  const target = preferences.adaptive && interacting ? native : targets[preferences.quality];
  const scale = Math.min(
    Math.max(native, target),
    Math.sqrt(MAX_PIXELS / pixels),
    caps.maxCanvasSize / Math.max(1, width, height),
  );
  return {
    width: Math.max(1, Math.floor(width * scale)),
    height: Math.max(1, Math.floor(height * scale)),
    supersampling: Math.max(1, scale / native),
  };
}
