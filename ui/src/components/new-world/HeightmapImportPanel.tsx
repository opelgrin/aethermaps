import { useEffect, useRef } from "react";

import { errorText } from "../../bridge";
import { useUnitSystem } from "../../hooks/useUnitSystem";
import { elevationUnit } from "../../lib/units";
import { StudioSlider } from "../ui/StudioSlider";
import type { HeightmapImportForm } from "./heightmapImport";

interface HeightmapImportPanelProps {
  form: HeightmapImportForm;
  onChange: (next: HeightmapImportForm) => void;
  onFilenameSelected: (filename: string) => void;
  onError: (message: string | null) => void;
}

export function HeightmapImportPanel({
  form,
  onChange,
  onFilenameSelected,
  onError,
}: HeightmapImportPanelProps) {
  const unitSystem = useUnitSystem();
  const elevUnit = elevationUnit(unitSystem);
  const previewCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const { previewBitmap, seaLevelNorm } = form;

  useEffect(() => {
    const canvas = previewCanvasRef.current;
    if (!canvas || !previewBitmap) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    if (canvas.width !== previewBitmap.width) canvas.width = previewBitmap.width;
    if (canvas.height !== previewBitmap.height) canvas.height = previewBitmap.height;

    const src = previewBitmap.data;
    const out = ctx.createImageData(previewBitmap.width, previewBitmap.height);
    const dst = out.data;
    const seaByte = seaLevelNorm * 255;

    for (let i = 0; i < src.length; i += 4) {
      const gray = src[i] ?? 0;
      if (gray >= seaByte) {
        const t = Math.min(1, (gray - seaByte) / Math.max(1, 255 - seaByte));
        dst[i] = Math.round(66 + t * 175);
        dst[i + 1] = Math.round(138 + t * 92);
        dst[i + 2] = Math.round(74 + t * 140);
      } else {
        const t = gray / Math.max(1, seaByte);
        dst[i] = Math.round(14 + t * 44);
        dst[i + 1] = Math.round(40 + t * 88);
        dst[i + 2] = Math.round(84 + t * 96);
      }
      dst[i + 3] = 255;
    }
    ctx.putImageData(out, 0, 0);
  }, [previewBitmap, seaLevelNorm]);

  const handleFileSelected = async (file: File | undefined) => {
    if (!file) return;
    onError(null);
    try {
      const buf = await file.arrayBuffer();
      let previewBitmap: ImageData | null = null;
      const blob = new Blob([buf], { type: "image/png" });
      const url = URL.createObjectURL(blob);
      try {
        const img = new Image();
        await new Promise<void>((resolve, reject) => {
          img.onload = () => resolve();
          img.onerror = () => reject(new Error("Could not decode PNG preview"));
          img.src = url;
        });
        const tw = 320;
        const th = 160;
        const off = document.createElement("canvas");
        off.width = tw;
        off.height = th;
        const ctx = off.getContext("2d");
        if (ctx) {
          ctx.drawImage(img, 0, 0, tw, th);
          previewBitmap = ctx.getImageData(0, 0, tw, th);
        }
      } finally {
        URL.revokeObjectURL(url);
      }
      onChange({ ...form, pngBytes: buf, pngFilename: file.name, previewBitmap });
      onFilenameSelected(file.name);
    } catch (err) {
      onError(errorText(err));
    }
  };

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2 rounded-sm border border-dashed border-line-strong bg-sunken/60 px-3 py-2.5">
        <div className="min-w-0">
          <div className="font-medium text-ink">
            {form.pngFilename ?? "Select 8-bit or 16-bit PNG heightmap"}
          </div>
          <div className="text-[10px] text-ink-muted">
            Equirectangular grayscale; bilinear-resampled with seamless ±180° wrap
          </div>
        </div>
        <label className="shrink-0 cursor-pointer rounded-sm border border-line-strong bg-panel-raised px-3 py-1.5 font-medium text-ink transition hover:bg-hover">
          <span>Browse…</span>
          <input
            type="file"
            accept="image/png"
            data-testid="heightmap-file-input"
            onChange={(e) => void handleFileSelected(e.target.files?.[0])}
            className="sr-only"
          />
        </label>
      </div>

      {form.previewBitmap && (
        <div className="overflow-hidden rounded-sm border border-line bg-sunken">
          <canvas
            ref={previewCanvasRef}
            data-testid="heightmap-preview-canvas"
            className="block aspect-2/1 w-full object-cover"
          />
        </div>
      )}

      <div className="grid grid-cols-2 gap-2.5">
        <div>
          <label className="mb-1 block text-[11px] text-ink-muted">Min Depth ({elevUnit})</label>
          <input
            type="number"
            value={form.minElevText}
            onChange={(e) => onChange({ ...form, minElevText: e.target.value })}
            className="w-full rounded-sm border border-line-strong bg-sunken px-2 py-1 font-mono text-ink focus:border-brass focus:outline-none"
          />
        </div>
        <div>
          <label className="mb-1 block text-[11px] text-ink-muted">Max Peak ({elevUnit})</label>
          <input
            type="number"
            value={form.maxElevText}
            onChange={(e) => onChange({ ...form, maxElevText: e.target.value })}
            className="w-full rounded-sm border border-line-strong bg-sunken px-2 py-1 font-mono text-ink focus:border-brass focus:outline-none"
          />
        </div>
      </div>

      <StudioSlider
        label="Sea-Level Calibration Threshold"
        value={form.seaLevelNorm}
        min={0}
        max={0.95}
        step={0.01}
        valueText={`${Math.round(form.seaLevelNorm * 100)}% gray`}
        onChange={(seaLevelNorm) => onChange({ ...form, seaLevelNorm })}
      />

      <label className="flex cursor-pointer items-center gap-2 rounded-sm border border-line bg-sunken/60 px-3 py-2 text-[11px] text-ink-muted">
        <input
          type="checkbox"
          data-testid="auto-bathymetry-checkbox"
          checked={form.autoBathymetry}
          onChange={(e) => onChange({ ...form, autoBathymetry: e.target.checked })}
          className="h-3.5 w-3.5 rounded-xs accent-verdigris"
        />
        <span>
          <strong className="font-medium text-ink">Auto-Bathymetry:</strong> synthesize continental
          shelves &amp; abyssal relief from coastlines
        </span>
      </label>
    </div>
  );
}
