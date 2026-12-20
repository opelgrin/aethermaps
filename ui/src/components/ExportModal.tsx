import { useState } from "react";
import {
  Archive,
  CheckCircle2,
  Download,
  Image as ImageIcon,
  Layers,
  Mountain,
  X,
} from "lucide-react";

import { DISPLAY_LAYERS } from "../bridge";
import type {
  BundleEncoding,
  BundleResolution,
  ExportFormat,
  ExportMonthlyLayer,
  ExportOutcome,
  ExportRequest,
  LayerId,
  ViewportBookmark,
} from "../bridge";
import { MONTH_LABELS } from "../lib/colorscales";
import { ModalDialog } from "./ui/ModalDialog";

interface ExportModalProps {
  open: boolean;
  hasSimulation: boolean;
  activeLayer: LayerId;
  selectedMonth: number | null;
  bookmarks: readonly ViewportBookmark[];
  isTauri: boolean;
  onClose: () => void;
  onRunExport: (req: ExportRequest) => Promise<ExportOutcome | null>;
}

const FORMAT_CARDS: readonly {
  id: ExportFormat;
  label: string;
  desc: string;
  requiresSim: boolean;
  icon: typeof ImageIcon;
}[] = [
  {
    id: "png_render",
    label: "Visual PNG Render",
    desc: "Colorized map with overlays, legend & optional 12-month sequence",
    requiresSim: false,
    icon: ImageIcon,
  },
  {
    id: "heightmap16_bit",
    label: "16-bit Heightmap",
    desc: "Lossless 16-bit grayscale PNG + heightmap.json meter bounds",
    requiresSim: false,
    icon: Mountain,
  },
  {
    id: "categorical_masks",
    label: "Categorical Masks",
    desc: "Biome, Köppen, Land/Sea/Lake & River PNG masks + JSON tables",
    requiresSim: true,
    icon: Layers,
  },
  {
    id: "game_data_bundle",
    label: "Game Data Bundle",
    desc: "Self-describing static + 12-month rasters, manifest.json & rivers.json",
    requiresSim: true,
    icon: Archive,
  },
];

const MONTHLY_LAYER_OPTIONS: readonly { id: ExportMonthlyLayer; label: string; unit: string }[] = [
  { id: "temperature", label: "Temperature", unit: "°C" },
  { id: "precipitation", label: "Precipitation", unit: "mm/mo" },
  { id: "soil_moisture", label: "Soil Moisture", unit: "0..1" },
  { id: "runoff", label: "Surface Runoff", unit: "mm/mo" },
  { id: "wind_u", label: "Wind U (East)", unit: "m/s" },
  { id: "wind_v", label: "Wind V (North)", unit: "m/s" },
  { id: "sst", label: "Ocean SST", unit: "°C" },
  { id: "sea_ice_mask", label: "Sea Ice Mask", unit: "u8" },
  { id: "ocean_current_u", label: "Ocean Current U", unit: "m/s" },
  { id: "ocean_current_v", label: "Ocean Current V", unit: "m/s" },
];

export function ExportModal({
  open,
  hasSimulation,
  activeLayer,
  selectedMonth,
  bookmarks,
  isTauri,
  onClose,
  onRunExport,
}: ExportModalProps) {
  const [format, setFormat] = useState<ExportFormat>("png_render");
  const [layer, setLayer] = useState<LayerId>(activeLayer);
  const [monthlySequence, setMonthlySequence] = useState(false);
  const [hillshade, setHillshade] = useState(true);
  const [coastlines, setCoastlines] = useState(true);
  const [lakes, setLakes] = useState(true);
  const [rivers, setRivers] = useState(true);
  const [includeLegend, setIncludeLegend] = useState(true);

  const [bookmarkCropId, setBookmarkCropId] = useState<string>("__full__");
  const [encoding, setEncoding] = useState<BundleEncoding>("raw_binary");
  const [bundleResolution, setBundleResolution] = useState<BundleResolution>("sim_grid");
  const [asZip, setAsZip] = useState(true);
  const handleSelectFormat = (next: ExportFormat) => {
    setFormat(next);
    if (isTauri) {
      setAsZip(next !== "heightmap16_bit");
    }
  };
  const [includeRiversJson, setIncludeRiversJson] = useState(true);
  const [monthlyLayers, setMonthlyLayers] = useState<ExportMonthlyLayer[]>([
    "temperature",
    "precipitation",
  ]);

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lastOutcome, setLastOutcome] = useState<ExportOutcome | null>(null);

  if (!open) return null;

  const cropBookmarks = bookmarks.filter((b) => b.crop_bounds !== null);
  const selectedCrop =
    bookmarkCropId === "__full__"
      ? null
      : (cropBookmarks.find((b) => b.id === bookmarkCropId)?.crop_bounds ?? null);

  const toggleMonthlyLayer = (id: ExportMonthlyLayer) => {
    setMonthlyLayers((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const formatRequiresSim =
    format === "categorical_masks" ||
    format === "game_data_bundle" ||
    (format === "png_render" && (layer !== "elevation" || monthlySequence));
  const simBlocked = formatRequiresSim && !hasSimulation;

  const isMultiFile =
    format === "game_data_bundle" ||
    format === "categorical_masks" ||
    format === "heightmap16_bit" ||
    (format === "png_render" && monthlySequence);

  const handleExport = async () => {
    setError(null);
    setLastOutcome(null);
    setBusy(true);
    try {
      const req: ExportRequest = {
        format,
        destination_path: "",
        layer,
        month: monthlySequence ? null : selectedMonth,
        include_monthly_sequence: format === "png_render" && monthlySequence,
        overlays: {
          hillshade,
          coastlines,
          lakes,
          rivers,
          include_legend: includeLegend,
        },
        crop: selectedCrop,
        bundle_encoding: encoding,
        bundle_resolution: bundleResolution,
        as_zip: isTauri ? asZip : true,
        include_rivers_json: includeRiversJson,
        monthly_layers: format === "game_data_bundle" ? monthlyLayers : [],
      };
      const outcome = await onRunExport(req);
      if (outcome) {
        setLastOutcome(outcome);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ModalDialog
      open={open}
      onClose={onClose}
      testId="export-modal"
      ariaLabel="Creator and Game-Dev Export Pack"
      maxWidthClass="max-w-2xl"
    >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-slate-800 px-5 py-3.5">
          <div>
            <h2 className="text-sm font-semibold text-slate-100">Creator & Game-Dev Export Pack</h2>
            <p className="text-[11px] text-slate-400">
              Powered by the shared Rust export pipeline (also headless via{" "}
              <code className="font-mono text-slate-300">aether-cli export</code>).
            </p>
          </div>
          <button
            type="button"
            aria-label="Close export modal"
            onClick={onClose}
            className="rounded-md p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Body */}
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-5 text-xs">
          {/* Format Selector Grid */}
          <div className="grid grid-cols-2 gap-2">
            {FORMAT_CARDS.map((card) => {
              const Icon = card.icon;
              const disabled = card.requiresSim && !hasSimulation;
              const active = format === card.id;
              return (
                <button
                  key={card.id}
                  type="button"
                  data-testid={`export-format-${card.id}`}
                  disabled={disabled}
                  onClick={() => handleSelectFormat(card.id)}
                  className={`flex items-start gap-2.5 rounded-lg border p-2.5 text-left transition ${
                    active
                      ? "border-sky-500/60 bg-sky-500/15 text-sky-200"
                      : "border-slate-800 bg-slate-950/60 text-slate-300 hover:border-slate-700"
                  } disabled:cursor-not-allowed disabled:opacity-40`}
                >
                  <Icon className="mt-0.5 h-4 w-4 shrink-0 text-sky-400" />
                  <div className="min-w-0">
                    <div className="font-semibold">{card.label}</div>
                    <div className="text-[10px] text-slate-400">{card.desc}</div>
                  </div>
                </button>
              );
            })}
          </div>

          {/* Regional Crop Selector (Full Globe or Saved Viewport Bookmark) */}
          <div className="flex items-center justify-between gap-3 rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2">
            <div>
              <div className="font-medium text-slate-200">Geographic Extent</div>
              <div className="text-[10px] text-slate-400">
                Export the full globe or crop to any saved Viewport Bookmark.
              </div>
            </div>
            <select
              data-testid="export-crop-select"
              value={bookmarkCropId}
              onChange={(e) => setBookmarkCropId(e.target.value)}
              className="rounded-md border border-slate-700 bg-slate-900 px-2.5 py-1.5 text-xs text-slate-200 focus:border-sky-500 focus:outline-none"
            >
              <option value="__full__">Full Globe (−90°..90°)</option>
              {cropBookmarks.map((bm) => (
                <option key={bm.id} value={bm.id}>
                  Bookmark: {bm.name}
                </option>
              ))}
            </select>
          </div>

          {/* Format-Specific Controls */}
          {format === "png_render" && (
            <div className="flex flex-col gap-3 rounded-lg border border-slate-800 bg-slate-950/50 p-3.5">
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label className="mb-1 block text-[11px] text-slate-400">Rendered Layer</label>
                  <select
                    data-testid="export-layer-select"
                    value={layer}
                    onChange={(e) => setLayer(e.target.value as LayerId)}
                    className="w-full rounded-md border border-slate-700 bg-slate-900 px-2.5 py-1.5 text-xs text-slate-100"
                  >
                    {DISPLAY_LAYERS.map((spec) => (
                      <option
                        key={spec.id}
                        value={spec.id}
                        disabled={spec.requiresSimulation && !hasSimulation}
                      >
                        {spec.label}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="flex flex-col justify-end">
                  <label className="flex cursor-pointer items-center gap-2 rounded-md border border-slate-800 bg-slate-900/70 px-2.5 py-1.5 text-[11px] text-slate-300">
                    <input
                      type="checkbox"
                      disabled={!hasSimulation}
                      checked={monthlySequence}
                      onChange={(e) => setMonthlySequence(e.target.checked)}
                      className="h-3.5 w-3.5 accent-sky-500"
                    />
                    <span>
                      12-month PNG sequence{" "}
                      {!monthlySequence && selectedMonth !== null
                        ? `(${MONTH_LABELS[selectedMonth]})`
                        : "(01–12 .zip)"}
                    </span>
                  </label>
                </div>
              </div>

              <div className="flex flex-wrap gap-3 text-[11px] text-slate-300">
                {[
                  { label: "Hillshade", checked: hillshade, set: setHillshade },
                  { label: "Coastlines", checked: coastlines, set: setCoastlines },
                  { label: "Lakes", checked: lakes, set: setLakes },
                  { label: "Rivers", checked: rivers, set: setRivers },
                  { label: "Legend Strip", checked: includeLegend, set: setIncludeLegend },
                ].map((opt) => (
                  <label key={opt.label} className="flex cursor-pointer items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={opt.checked}
                      onChange={(e) => opt.set(e.target.checked)}
                      className="h-3.5 w-3.5 accent-sky-500"
                    />
                    <span>{opt.label}</span>
                  </label>
                ))}
              </div>
            </div>
          )}

          {format === "heightmap16_bit" && (
            <div className="rounded-lg border border-slate-800 bg-slate-950/50 p-3.5 text-[11px] text-slate-300">
              Exports a lossless 16-bit grayscale PNG (`0..65535`) linearly mapped across your
              world&apos;s exact elevation range plus a sidecar{" "}
              <code className="font-mono text-sky-300">heightmap.json</code> recording{" "}
              <code className="font-mono">min_elevation_m</code>,{" "}
              <code className="font-mono">max_elevation_m</code>, and{" "}
              <code className="font-mono">sea_level_offset_m</code> for Unreal, Unity, Godot, or
              Blender.
            </div>
          )}

          {format === "categorical_masks" && (
            <div className="rounded-lg border border-slate-800 bg-slate-950/50 p-3.5 text-[11px] text-slate-300">
              Exports raw class-ID 8-bit PNG masks (
              <code className="font-mono text-sky-300">biome_mask.png</code>,{" "}
              <code className="font-mono text-sky-300">koppen_mask.png</code>,{" "}
              <code className="font-mono text-sky-300">land_sea_lake_mask.png</code>,{" "}
              <code className="font-mono text-sky-300">river_network_mask.png</code>) with{" "}
              <code className="font-mono text-sky-300">masks_manifest.json</code> ID-to-RGB lookup
              tables.
            </div>
          )}

          {format === "game_data_bundle" && (
            <div className="flex flex-col gap-3 rounded-lg border border-slate-800 bg-slate-950/50 p-3.5">
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <div className="mb-1 text-[11px] text-slate-400">Raster Encoding</div>
                  <div className="grid grid-cols-2 gap-1 rounded-md bg-slate-900 p-0.5 text-[11px]">
                    <button
                      type="button"
                      onClick={() => setEncoding("raw_binary")}
                      className={`rounded py-1 font-medium ${
                        encoding === "raw_binary"
                          ? "bg-sky-500/20 text-sky-300"
                          : "text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      Raw f32 / u8
                    </button>
                    <button
                      type="button"
                      onClick={() => setEncoding("png16_bit")}
                      className={`rounded py-1 font-medium ${
                        encoding === "png16_bit"
                          ? "bg-sky-500/20 text-sky-300"
                          : "text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      16-bit PNGs
                    </button>
                  </div>
                </div>
                <div>
                  <div className="mb-1 text-[11px] text-slate-400">Monthly Layer Resolution</div>
                  <div className="grid grid-cols-2 gap-1 rounded-md bg-slate-900 p-0.5 text-[11px]">
                    <button
                      type="button"
                      onClick={() => setBundleResolution("sim_grid")}
                      className={`rounded py-1 font-medium ${
                        bundleResolution === "sim_grid"
                          ? "bg-sky-500/20 text-sky-300"
                          : "text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      Sim Grid
                    </button>
                    <button
                      type="button"
                      onClick={() => setBundleResolution("edit_grid")}
                      className={`rounded py-1 font-medium ${
                        bundleResolution === "edit_grid"
                          ? "bg-sky-500/20 text-sky-300"
                          : "text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      Edit Grid
                    </button>
                  </div>
                </div>
              </div>

              <div>
                <div className="mb-1.5 text-[11px] text-slate-400">
                  Streamed 12-Month Layers (<code className="font-mono">monthly/01..12/</code>)
                </div>
                <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-3">
                  {MONTHLY_LAYER_OPTIONS.map((opt) => {
                    const checked = monthlyLayers.includes(opt.id);
                    return (
                      <label
                        key={opt.id}
                        className={`flex cursor-pointer items-center justify-between rounded-md border px-2 py-1 text-[11px] transition ${
                          checked
                            ? "border-sky-500/50 bg-sky-500/12 text-sky-200"
                            : "border-slate-800 bg-slate-900/60 text-slate-400"
                        }`}
                      >
                        <span className="flex items-center gap-1.5">
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => toggleMonthlyLayer(opt.id)}
                            className="h-3 w-3 accent-sky-500"
                          />
                          <span>{opt.label}</span>
                        </span>
                        <span className="font-mono text-[9px] text-slate-500">{opt.unit}</span>
                      </label>
                    );
                  })}
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-4 text-[11px] text-slate-300">
                <label className="flex cursor-pointer items-center gap-1.5">
                  <input
                    type="checkbox"
                    checked={includeRiversJson}
                    onChange={(e) => setIncludeRiversJson(e.target.checked)}
                    className="h-3.5 w-3.5 accent-sky-500"
                  />
                  <span>Include vector rivers.json</span>
                </label>
              </div>
            </div>
          )}

          {isTauri && isMultiFile && (
            <label className="flex cursor-pointer items-center gap-2 rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2 text-[11px] text-slate-300">
              <input
                type="checkbox"
                data-testid="export-as-zip-checkbox"
                checked={asZip}
                onChange={(e) => setAsZip(e.target.checked)}
                className="h-3.5 w-3.5 accent-sky-500"
              />
              <span>
                {format === "heightmap16_bit"
                  ? "Package as single .zip archive (unchecked = direct 16-bit PNG + JSON sidecar)"
                  : "Package as single .zip archive (unchecked = output folder)"}
              </span>
            </label>
          )}

          {error && (
            <div className="rounded-md border border-rose-800 bg-rose-950/80 px-3 py-2 text-[11px] text-rose-200">
              {error}
            </div>
          )}

          {lastOutcome && (
            <div
              data-testid="export-success-banner"
              className="flex items-center gap-2 rounded-md border border-emerald-700/70 bg-emerald-950/70 px-3 py-2 text-[11px] text-emerald-200"
            >
              <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-400" />
              <span className="truncate">
                Exported <strong className="font-mono">{lastOutcome.label}</strong> (
                {(lastOutcome.bytes / 1024).toFixed(1)} KB)
              </span>
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-end gap-2 border-t border-slate-800 bg-slate-950/60 px-5 py-3">
          <button
            type="button"
            onClick={onClose}
            className="rounded-md border border-slate-700 px-3 py-1.5 text-xs font-medium text-slate-300 hover:bg-slate-800"
          >
            Close
          </button>
          <button
            type="button"
            data-testid="export-submit-btn"
            disabled={busy || simBlocked}
            onClick={() => void handleExport()}
            className="inline-flex items-center gap-1.5 rounded-md bg-sky-500 px-4 py-1.5 text-xs font-semibold text-slate-950 hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
          >
            <Download className="h-3.5 w-3.5" />
            <span>{busy ? "Exporting..." : isTauri ? "Export…" : "Export & Download"}</span>
          </button>
        </div>
    </ModalDialog>
  );
}
