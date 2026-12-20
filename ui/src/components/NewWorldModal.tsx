import { useEffect, useRef, useState } from "react";
import * as Slider from "@radix-ui/react-slider";
import * as Tabs from "@radix-ui/react-tabs";
import { Dices, ImageUp, Mountain, Waves, X } from "lucide-react";

import type { HeightmapImportConfig, NewWorldSpec } from "../bridge";

interface NewWorldModalProps {
  open: boolean;
  busy: boolean;
  onClose: () => void;
  onCreateWorld: (spec: NewWorldSpec) => Promise<void>;
  onImportHeightmap: (pngBytes: ArrayBuffer, cfg: HeightmapImportConfig) => Promise<void>;
}

const RESOLUTIONS: readonly { width: number; height: number; label: string; hint: string }[] = [
  { width: 1024, height: 512, label: "1024 × 512", hint: "Default · Fast (~2 MB)" },
  { width: 2048, height: 1024, label: "2048 × 1024", hint: "Detailed (~8 MB)" },
  { width: 4096, height: 2048, label: "4096 × 2048", hint: "Power User (~33 MB)" },
];

type ProceduralArchetype = "procedural" | "cordillera" | "supercontinent" | "archipelago";

const ARCHETYPES: readonly { id: ProceduralArchetype; label: string; desc: string }[] = [
  { id: "procedural", label: "Procedural Seed", desc: "FBM continents + ridged mountain chains" },
  { id: "cordillera", label: "N–S Cordillera", desc: "Continuous alpine spine & rain shadows" },
  { id: "supercontinent", label: "Supercontinent", desc: "Pangea-like landmass & monsoons" },
  { id: "archipelago", label: "Archipelago", desc: "Equatorial volcanic island chains" },
];

export function NewWorldModal({
  open,
  busy,
  onClose,
  onCreateWorld,
  onImportHeightmap,
}: NewWorldModalProps) {
  const [tab, setTab] = useState<"procedural" | "import" | "blank">("procedural");
  const [resIdx, setResIdx] = useState(0);

  // Procedural state
  const [worldName, setWorldName] = useState("New Aether World");
  const [archetype, setArchetype] = useState<ProceduralArchetype>("procedural");
  const [seed, setSeed] = useState(42_001);

  // Blank ocean state
  const [blankName, setBlankName] = useState("Blank Ocean");
  const [blankDepthM, setBlankDepthM] = useState(-2500);

  // PNG Heightmap import state
  const [importName, setImportName] = useState("Imported World");
  const [pngBytes, setPngBytes] = useState<ArrayBuffer | null>(null);
  const [pngFilename, setPngFilename] = useState<string | null>(null);
  const [previewBitmap, setPreviewBitmap] = useState<ImageData | null>(null);
  const [seaLevelNorm, setSeaLevelNorm] = useState(0.45);
  const [minElevM, setMinElevM] = useState(-5000);
  const [maxElevM, setMaxElevM] = useState(6000);
  const [autoBathymetry, setAutoBathymetry] = useState(true);
  const [localError, setLocalError] = useState<string | null>(null);

  const previewCanvasRef = useRef<HTMLCanvasElement | null>(null);

  // Re-render live sea-level calibration preview whenever slider or uploaded PNG changes
  useEffect(() => {
    const canvas = previewCanvasRef.current;
    if (!canvas || !previewBitmap) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    canvas.width = previewBitmap.width;
    canvas.height = previewBitmap.height;

    const src = previewBitmap.data;
    const out = ctx.createImageData(previewBitmap.width, previewBitmap.height);
    const dst = out.data;
    const seaByte = seaLevelNorm * 255;

    for (let i = 0; i < src.length; i += 4) {
      const gray = src[i] ?? 0;
      if (gray >= seaByte) {
        const t = Math.min(1, (gray - seaByte) / Math.max(1, 255 - seaByte));
        // Hypsometric green -> tan -> snow preview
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

  if (!open) return null;

  const selectedRes = RESOLUTIONS[resIdx] ?? RESOLUTIONS[0];
  const width = selectedRes?.width ?? 1024;
  const height = selectedRes?.height ?? 512;

  const handleFileSelected = async (file: File | undefined) => {
    if (!file) return;
    setLocalError(null);
    try {
      const buf = await file.arrayBuffer();
      setPngBytes(buf);
      setPngFilename(file.name);
      const base = file.name.replace(/\.png$/i, "");
      if (base.length > 0) setImportName(base);

      // Decode downscaled thumbnail into ImageData for instant sea-level calibration preview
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
          setPreviewBitmap(ctx.getImageData(0, 0, tw, th));
        }
      } finally {
        URL.revokeObjectURL(url);
      }
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSubmit = async () => {
    setLocalError(null);
    try {
      if (tab === "blank") {
        await onCreateWorld({
          mode: "blank_ocean",
          name: blankName.trim() || "Blank Ocean",
          width,
          height,
          depth_m: blankDepthM,
        });
      } else if (tab === "procedural") {
        if (archetype === "procedural") {
          await onCreateWorld({
            mode: "procedural",
            name: worldName.trim() || `Seed ${seed}`,
            width,
            height,
            seed,
          });
        } else {
          await onCreateWorld({
            mode: "synthetic",
            preset: archetype,
            width,
            height,
            seed,
          });
        }
      } else {
        if (!pngBytes) {
          setLocalError("Choose an 8-bit or 16-bit PNG heightmap file first.");
          return;
        }
        await onImportHeightmap(pngBytes, {
          name: importName.trim() || "Imported Heightmap",
          target_width: width,
          target_height: height,
          min_elevation_m: minElevM,
          max_elevation_m: maxElevM,
          sea_level_norm: seaLevelNorm,
          auto_bathymetry: autoBathymetry,
        });
      }
      onClose();
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div
      data-testid="new-world-modal"
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="flex w-full max-w-xl flex-col overflow-hidden rounded-xl border border-slate-700/80 bg-slate-900 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-slate-800 px-5 py-3.5">
          <h2 className="text-sm font-semibold text-slate-100">Create New World</h2>
          <button
            type="button"
            aria-label="Close modal"
            onClick={onClose}
            className="rounded-md p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <Tabs.Root
          value={tab}
          onValueChange={(v) =>
            setTab(v === "import" ? "import" : v === "blank" ? "blank" : "procedural")
          }
          className="flex flex-col"
        >
          <Tabs.List className="grid grid-cols-3 gap-1 border-b border-slate-800 bg-slate-950/60 px-5 py-2 text-xs">
            <Tabs.Trigger
              value="procedural"
              data-testid="new-world-tab-procedural"
              className="inline-flex items-center justify-center gap-1.5 rounded-md px-3 py-1.5 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
            >
              <Mountain className="h-3.5 w-3.5" />
              <span>Procedural</span>
            </Tabs.Trigger>
            <Tabs.Trigger
              value="import"
              data-testid="new-world-tab-import"
              className="inline-flex items-center justify-center gap-1.5 rounded-md px-3 py-1.5 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
            >
              <ImageUp className="h-3.5 w-3.5" />
              <span>Heightmap PNG</span>
            </Tabs.Trigger>
            <Tabs.Trigger
              value="blank"
              data-testid="new-world-tab-blank"
              className="inline-flex items-center justify-center gap-1.5 rounded-md px-3 py-1.5 font-medium text-slate-400 transition data-[state=active]:bg-sky-500/20 data-[state=active]:text-sky-300"
            >
              <Waves className="h-3.5 w-3.5" />
              <span>Blank Ocean</span>
            </Tabs.Trigger>
          </Tabs.List>

          <div className="flex flex-col gap-4 p-5 text-xs">
            {/* Shared Resolution Selector */}
            <div>
              <div className="mb-1.5 text-[11px] font-medium text-slate-400">
                Edit Grid Resolution
              </div>
              <div className="grid grid-cols-3 gap-2">
                {RESOLUTIONS.map((r, idx) => (
                  <button
                    key={r.label}
                    type="button"
                    data-testid={`res-btn-${r.width}`}
                    onClick={() => setResIdx(idx)}
                    className={`flex flex-col items-start rounded-lg border px-2.5 py-2 text-left transition ${
                      resIdx === idx
                        ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                        : "border-slate-800 bg-slate-950/60 text-slate-300 hover:border-slate-700"
                    }`}
                  >
                    <span className="font-mono font-semibold">{r.label}</span>
                    <span className="text-[10px] text-slate-400">{r.hint}</span>
                  </button>
                ))}
              </div>
            </div>

            <Tabs.Content value="procedural" className="flex flex-col gap-3.5">
              <div className="grid grid-cols-2 gap-2">
                {ARCHETYPES.map((arch) => (
                  <button
                    key={arch.id}
                    type="button"
                    data-testid={`archetype-${arch.id}`}
                    onClick={() => setArchetype(arch.id)}
                    className={`flex flex-col items-start rounded-lg border px-3 py-2 text-left transition ${
                      archetype === arch.id
                        ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                        : "border-slate-800 bg-slate-950/60 text-slate-300 hover:border-slate-700"
                    }`}
                  >
                    <span className="font-medium">{arch.label}</span>
                    <span className="text-[10px] text-slate-400">{arch.desc}</span>
                  </button>
                ))}
              </div>

              <div className="grid grid-cols-2 gap-3">
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-slate-400">World Name</span>
                  <input
                    type="text"
                    value={worldName}
                    onChange={(e) => setWorldName(e.target.value)}
                    className="rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-slate-100 focus:border-sky-500 focus:outline-none"
                  />
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-slate-400">Deterministic Seed</span>
                  <div className="flex gap-1.5">
                    <input
                      type="number"
                      data-testid="procedural-seed-input"
                      value={seed}
                      onChange={(e) => setSeed(Math.max(0, Number(e.target.value) || 0))}
                      className="min-w-0 flex-1 rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                    />
                    <button
                      type="button"
                      title="Randomize seed"
                      onClick={() => setSeed(Math.floor(Math.random() * 999_999) + 1)}
                      className="rounded-md border border-slate-700 bg-slate-800 px-2 text-slate-200 hover:bg-slate-700"
                    >
                      <Dices className="h-4 w-4" />
                    </button>
                  </div>
                </label>
              </div>
            </Tabs.Content>

            <Tabs.Content value="import" className="flex flex-col gap-3.5">
              <div className="flex items-center gap-3">
                <label className="flex flex-1 cursor-pointer items-center justify-center gap-2 rounded-lg border border-dashed border-slate-700 bg-slate-950/60 px-3 py-3 text-slate-300 hover:border-sky-500/60 hover:text-sky-200">
                  <ImageUp className="h-4 w-4 text-sky-400" />
                  <span>{pngFilename ? pngFilename : "Select 8-bit or 16-bit PNG heightmap…"}</span>
                  <input
                    type="file"
                    data-testid="heightmap-file-input"
                    accept="image/png,.png"
                    className="hidden"
                    onChange={(e) => void handleFileSelected(e.target.files?.[0])}
                  />
                </label>
              </div>

              {previewBitmap && (
                <div className="overflow-hidden rounded-lg border border-slate-800 bg-slate-950">
                  <canvas
                    ref={previewCanvasRef}
                    data-testid="heightmap-preview-canvas"
                    className="aspect-[2/1] w-full object-contain"
                  />
                </div>
              )}

              <div className="flex flex-col gap-1.5">
                <div className="flex justify-between">
                  <span className="text-slate-300">Sea-Level Calibration Threshold</span>
                  <span className="font-mono text-sky-300">{Math.round(seaLevelNorm * 100)}%</span>
                </div>
                <Slider.Root
                  className="relative flex h-4 w-full touch-none items-center select-none"
                  value={[seaLevelNorm]}
                  min={0.02}
                  max={0.95}
                  step={0.01}
                  onValueChange={(vals) => {
                    const v = vals[0];
                    if (v !== undefined) setSeaLevelNorm(v);
                  }}
                >
                  <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
                    <Slider.Range className="absolute h-full rounded-full bg-sky-500" />
                  </Slider.Track>
                  <Slider.Thumb
                    aria-label="Sea-level threshold"
                    className="block h-3.5 w-3.5 rounded-full border border-sky-300 bg-slate-950 shadow"
                  />
                </Slider.Root>
              </div>

              <div className="grid grid-cols-3 gap-2.5">
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-slate-400">Name</span>
                  <input
                    type="text"
                    value={importName}
                    onChange={(e) => setImportName(e.target.value)}
                    className="rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-slate-100 focus:border-sky-500 focus:outline-none"
                  />
                </label>
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-slate-400">Min Depth (m)</span>
                  <input
                    type="number"
                    value={minElevM}
                    onChange={(e) => setMinElevM(Math.min(-100, Number(e.target.value) || -5000))}
                    className="rounded-md border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                  />
                </label>
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-slate-400">Peak Height (m)</span>
                  <input
                    type="number"
                    value={maxElevM}
                    onChange={(e) => setMaxElevM(Math.max(100, Number(e.target.value) || 6000))}
                    className="rounded-md border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-slate-100 focus:border-sky-500 focus:outline-none"
                  />
                </label>
              </div>

              <label className="flex cursor-pointer items-center gap-2 text-slate-300">
                <input
                  type="checkbox"
                  data-testid="auto-bathymetry-checkbox"
                  checked={autoBathymetry}
                  onChange={(e) => setAutoBathymetry(e.target.checked)}
                  className="h-3.5 w-3.5 rounded border-slate-600 bg-slate-950 accent-sky-500"
                />
                <span>
                  Auto-generate continental shelf & abyssal bathymetry for ocean pixels
                </span>
              </label>
            </Tabs.Content>

            <Tabs.Content value="blank" className="flex flex-col gap-3.5">
              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-slate-400">World Name</span>
                <input
                  type="text"
                  value={blankName}
                  onChange={(e) => setBlankName(e.target.value)}
                  className="rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-slate-100 focus:border-sky-500 focus:outline-none"
                />
              </label>
              <div className="flex flex-col gap-1.5">
                <div className="flex justify-between">
                  <span className="text-slate-300">Initial Seabed Depth</span>
                  <span className="font-mono text-sky-300">{blankDepthM} m</span>
                </div>
                <Slider.Root
                  className="relative flex h-4 w-full touch-none items-center select-none"
                  value={[blankDepthM]}
                  min={-5000}
                  max={-200}
                  step={100}
                  onValueChange={(vals) => {
                    const v = vals[0];
                    if (v !== undefined) setBlankDepthM(v);
                  }}
                >
                  <Slider.Track className="relative h-1.5 grow rounded-full bg-slate-800">
                    <Slider.Range className="absolute h-full rounded-full bg-sky-500" />
                  </Slider.Track>
                  <Slider.Thumb
                    aria-label="Seabed depth"
                    className="block h-3.5 w-3.5 rounded-full border border-sky-300 bg-slate-950 shadow"
                  />
                </Slider.Root>
              </div>
              <p className="text-slate-400">
                Starts from an open global ocean ready for sculpting continents and island arcs from
                scratch.
              </p>
            </Tabs.Content>

            {localError && (
              <div className="rounded-md border border-rose-800 bg-rose-950/80 px-3 py-2 text-rose-200">
                {localError}
              </div>
            )}
          </div>
        </Tabs.Root>

        {/* Footer */}
        <div className="flex items-center justify-end gap-2 border-t border-slate-800 bg-slate-950/60 px-5 py-3">
          <button
            type="button"
            onClick={onClose}
            className="rounded-md border border-slate-700 px-3 py-1.5 text-xs font-medium text-slate-300 hover:bg-slate-800"
          >
            Cancel
          </button>
          <button
            type="button"
            data-testid="create-world-submit-btn"
            disabled={busy}
            onClick={() => void handleSubmit()}
            className="rounded-md bg-sky-500 px-3.5 py-1.5 text-xs font-semibold text-slate-950 transition hover:bg-sky-400 disabled:opacity-50"
          >
            {busy ? "Creating..." : tab === "import" ? "Import Heightmap" : "Create World"}
          </button>
        </div>
      </div>
    </div>
  );
}
