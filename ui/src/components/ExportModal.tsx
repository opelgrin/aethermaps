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

import { DISPLAY_LAYERS, errorText, isRegionLayer } from "../bridge";
import type {
  BundleEncoding,
  BundleResolution,
  ExportFormat,
  ExportMonthlyLayer,
  ExportOutcome,
  ExportOverlayConfig,
  ExportRequest,
  LayerId,
  RegionMeta,
  ViewportBookmark,
} from "../bridge";
import { useUnitSystem } from "../hooks/useUnitSystem";
import { formatCellSize, formatFrameSize } from "../lib/units";
import { MONTH_LABELS } from "../lib/colorscales";
import { ModalDialog } from "./ui/ModalDialog";

interface ExportModalProps {
  open: boolean;
  hasSimulation: boolean;
  activeLayer: LayerId;
  selectedMonth: number | null;
  bookmarks: readonly ViewportBookmark[];
  /** When set, exports this open regional map instead of the whole world. */
  region?: RegionMeta | null;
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

const OVERLAY_TOGGLES: readonly { key: keyof ExportOverlayConfig; label: string }[] = [
  { key: "hillshade", label: "Hillshade" },
  { key: "coastlines", label: "Coastlines" },
  { key: "lakes", label: "Lakes" },
  { key: "rivers", label: "Rivers" },
  { key: "include_legend", label: "Legend Strip" },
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
  region = null,
  isTauri,
  onClose,
  onRunExport,
}: ExportModalProps) {
  const units = useUnitSystem();
  const isRegional = region !== null;
  const effectiveHasSim = isRegional || hasSimulation;
  const [format, setFormat] = useState<ExportFormat>("png_render");
  const [layer, setLayer] = useState<LayerId>(
    isRegional && !isRegionLayer(activeLayer) ? "elevation" : activeLayer,
  );
  const [monthlySequence, setMonthlySequence] = useState(false);
  const [overlays, setOverlays] = useState<ExportOverlayConfig>({
    hillshade: true,
    coastlines: true,
    lakes: true,
    rivers: true,
    include_legend: true,
  });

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
    FORMAT_CARDS.some((card) => card.id === format && card.requiresSim) ||
    (format === "png_render" && (layer !== "elevation" || monthlySequence));
  const simBlocked = formatRequiresSim && !effectiveHasSim;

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
        overlays,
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
      setError(errorText(err));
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
      <div className="flex items-center justify-between border-b border-line bg-panel px-5 py-3.5">
        <div>
          <h2 className="text-sm font-semibold text-ink">
            {region ? `Export ${region.name}` : "Creator & Game-Dev Export Pack"}
          </h2>
          <p className="text-[11px] text-ink-muted">
            {region ? (
              <>
                Lambert azimuthal equal-area · {formatFrameSize(region.width_km, region.height_km, units)} ·{" "}
                {formatCellSize(region.cell_m, units)} cells
              </>
            ) : (
              <>
                Powered by the shared Rust export pipeline (also headless via{" "}
                <code className="font-mono text-ink">aether-cli export</code>).
              </>
            )}
          </p>
        </div>
        <button
          type="button"
          aria-label="Close export modal"
          onClick={onClose}
          className="rounded-sm p-1 text-ink-muted transition hover:bg-hover hover:text-ink"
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
            const disabled = card.requiresSim && !effectiveHasSim;
            const active = format === card.id;
            return (
              <button
                key={card.id}
                type="button"
                data-testid={`export-format-${card.id}`}
                disabled={disabled}
                onClick={() => handleSelectFormat(card.id)}
                className={`flex items-start gap-2.5 rounded-sm border p-2.5 text-left transition ${
                  active
                    ? "border-brass-line bg-brass-soft/65 text-ink"
                    : "border-line bg-sunken/60 text-ink-muted hover:border-line-strong hover:text-ink"
                } disabled:cursor-not-allowed disabled:opacity-40`}
              >
                <Icon
                  className={`mt-0.5 h-4 w-4 shrink-0 ${active ? "text-brass" : "text-ink-subtle"}`}
                />
                <div className="min-w-0">
                  <div className="font-semibold text-ink">{card.label}</div>
                  <div className="text-[10px] text-ink-muted">{card.desc}</div>
                </div>
              </button>
            );
          })}
        </div>

        {/* Regional Crop Selector (full globe or a saved view) */}
        {!isRegional && (
          <div className="flex items-center justify-between gap-3 rounded-sm border border-line bg-sunken/60 px-3 py-2">
            <div>
              <div className="font-medium text-ink">Geographic Extent</div>
              <div className="text-[10px] text-ink-muted">
                Export the full globe or crop it to one of your saved views.
              </div>
            </div>
            <select
              data-testid="export-crop-select"
              value={bookmarkCropId}
              onChange={(e) => setBookmarkCropId(e.target.value)}
              className="rounded-sm border border-line-strong bg-panel-raised px-2.5 py-1.5 text-xs text-ink focus:border-brass focus:outline-none"
            >
              <option value="__full__">Full Globe (−90°..90°)</option>
              {cropBookmarks.map((bm) => (
                <option key={bm.id} value={bm.id}>
                  View: {bm.name}
                </option>
              ))}
            </select>
          </div>
        )}

        {/* Format-Specific Controls */}
        {format === "png_render" && (
          <div className="flex flex-col gap-3 rounded-sm border border-line bg-sunken/50 p-3.5">
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-[11px] text-ink-muted">Rendered Layer</label>
                <select
                  data-testid="export-layer-select"
                  value={layer}
                  onChange={(e) => setLayer(e.target.value as LayerId)}
                  className="w-full rounded-sm border border-line-strong bg-panel-raised px-2.5 py-1.5 text-xs text-ink focus:border-brass focus:outline-none"
                >
                  {DISPLAY_LAYERS.filter((spec) => !isRegional || isRegionLayer(spec.id)).map((spec) => (
                    <option
                      key={spec.id}
                      value={spec.id}
                      disabled={spec.requiresSimulation && !effectiveHasSim}
                    >
                      {spec.label}
                    </option>
                  ))}
                </select>
              </div>
              <div className="flex flex-col justify-end">
                <label className="flex cursor-pointer items-center gap-2 rounded-sm border border-line bg-panel-raised px-2.5 py-1.5 text-[11px] text-ink-muted hover:text-ink">
                  <input
                    type="checkbox"
                    disabled={!effectiveHasSim}
                    checked={monthlySequence}
                    onChange={(e) => setMonthlySequence(e.target.checked)}
                    className="h-3.5 w-3.5 accent-brass"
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

            <div className="flex flex-wrap gap-3 text-[11px] text-ink-muted">
              {OVERLAY_TOGGLES.map((opt) => (
                <label key={opt.key} className="flex cursor-pointer items-center gap-1.5 hover:text-ink">
                  <input
                    type="checkbox"
                    checked={overlays[opt.key]}
                    onChange={(e) =>
                      setOverlays((prev) => ({ ...prev, [opt.key]: e.target.checked }))
                    }
                    className="h-3.5 w-3.5 accent-verdigris"
                  />
                  <span>{opt.label}</span>
                </label>
              ))}
            </div>
          </div>
        )}

        {format === "heightmap16_bit" && (
          <div className="rounded-sm border border-line bg-sunken/50 p-3.5 text-[11px] leading-relaxed text-ink-muted">
            Exports a lossless 16-bit grayscale PNG (<code>0..65535</code>) linearly mapped across
            your world&apos;s exact elevation range plus a sidecar{" "}
            <code className="font-mono text-verdigris">heightmap.json</code> recording{" "}
            <code className="font-mono text-ink">min_elevation_m</code>,{" "}
            <code className="font-mono text-ink">max_elevation_m</code>, and{" "}
            <code className="font-mono text-ink">sea_level_offset_m</code> for Unreal, Unity, Godot,
            or Blender.
          </div>
        )}

        {format === "categorical_masks" && (
          <div className="rounded-sm border border-line bg-sunken/50 p-3.5 text-[11px] leading-relaxed text-ink-muted">
            Exports raw class-ID 8-bit PNG masks (
            <code className="font-mono text-verdigris">biome_mask.png</code>,{" "}
            <code className="font-mono text-verdigris">koppen_mask.png</code>,{" "}
            <code className="font-mono text-verdigris">land_sea_lake_mask.png</code>,{" "}
            <code className="font-mono text-verdigris">river_network_mask.png</code>) with{" "}
            <code className="font-mono text-verdigris">masks_manifest.json</code> ID-to-RGB lookup
            tables.
          </div>
        )}

        {format === "game_data_bundle" && (
          <div className="flex flex-col gap-3 rounded-sm border border-line bg-sunken/50 p-3.5">
            <div className="grid grid-cols-2 gap-3">
              <div>
                <div className="mb-1 text-[11px] text-ink-muted">Raster Encoding</div>
                <div className="grid grid-cols-2 gap-0.5 rounded-sm border border-line bg-panel p-0.5 text-[11px]">
                  <button
                    type="button"
                    onClick={() => setEncoding("raw_binary")}
                    className={`rounded-xs py-1 font-medium transition ${
                      encoding === "raw_binary"
                        ? "bg-brass-soft text-brass"
                        : "text-ink-muted hover:text-ink"
                    }`}
                  >
                    Raw f32 / u8
                  </button>
                  <button
                    type="button"
                    onClick={() => setEncoding("png16_bit")}
                    className={`rounded-xs py-1 font-medium transition ${
                      encoding === "png16_bit"
                        ? "bg-brass-soft text-brass"
                        : "text-ink-muted hover:text-ink"
                    }`}
                  >
                    16-bit PNGs
                  </button>
                </div>
              </div>
            {!isRegional && (
              <div>
                <div className="mb-1 text-[11px] text-ink-muted">Monthly Layer Resolution</div>
                <div className="grid grid-cols-2 gap-0.5 rounded-sm border border-line bg-panel p-0.5 text-[11px]">
                  <button
                    type="button"
                    onClick={() => setBundleResolution("sim_grid")}
                    className={`rounded-xs py-1 font-medium transition ${
                      bundleResolution === "sim_grid"
                        ? "bg-brass-soft text-brass"
                        : "text-ink-muted hover:text-ink"
                    }`}
                  >
                    Sim Grid
                  </button>
                  <button
                    type="button"
                    onClick={() => setBundleResolution("edit_grid")}
                    className={`rounded-xs py-1 font-medium transition ${
                      bundleResolution === "edit_grid"
                        ? "bg-brass-soft text-brass"
                        : "text-ink-muted hover:text-ink"
                    }`}
                  >
                    Edit Grid
                  </button>
                </div>
              </div>
            )}
            </div>

            <div>
              <div className="mb-1.5 text-[11px] text-ink-muted">
                Streamed 12-Month Layers (<code className="font-mono">monthly/01..12/</code>)
              </div>
              <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-3">
                {MONTHLY_LAYER_OPTIONS.filter(
                  (opt) => !isRegional || opt.id === "temperature" || opt.id === "precipitation",
                ).map((opt) => {
                  const checked = monthlyLayers.includes(opt.id);
                  return (
                    <label
                      key={opt.id}
                      className={`flex cursor-pointer items-center justify-between rounded-sm border px-2 py-1 text-[11px] transition ${
                        checked
                          ? "border-verdigris-line bg-verdigris-soft text-ink"
                          : "border-line bg-panel-raised/70 text-ink-muted hover:border-line-strong"
                      }`}
                    >
                      <span className="flex items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleMonthlyLayer(opt.id)}
                          className="h-3 w-3 accent-verdigris"
                        />
                        <span>{opt.label}</span>
                      </span>
                      <span className="font-mono text-[9px] text-ink-subtle">{opt.unit}</span>
                    </label>
                  );
                })}
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-4 text-[11px] text-ink-muted">
              <label className="flex cursor-pointer items-center gap-1.5 hover:text-ink">
                <input
                  type="checkbox"
                  checked={includeRiversJson}
                  onChange={(e) => setIncludeRiversJson(e.target.checked)}
                  className="h-3.5 w-3.5 accent-verdigris"
                />
                <span>Include vector rivers.json</span>
              </label>
            </div>
          </div>
        )}

        {isTauri && isMultiFile && (
          <label className="flex cursor-pointer items-center gap-2 rounded-sm border border-line bg-sunken/60 px-3 py-2 text-[11px] text-ink-muted hover:text-ink">
            <input
              type="checkbox"
              data-testid="export-as-zip-checkbox"
              checked={asZip}
              onChange={(e) => setAsZip(e.target.checked)}
              className="h-3.5 w-3.5 accent-brass"
            />
            <span>
              {format === "heightmap16_bit"
                ? "Package as single .zip archive (unchecked = direct 16-bit PNG + JSON sidecar)"
                : "Package as single .zip archive (unchecked = output folder)"}
            </span>
          </label>
        )}

        {error && (
          <div className="rounded-sm border border-danger-line bg-danger-soft px-3 py-2 text-[11px] text-danger">
            {error}
          </div>
        )}

        {lastOutcome && (
          <div
            data-testid="export-success-banner"
            className="flex items-center gap-2 rounded-sm border border-success-line bg-success-soft px-3 py-2 text-[11px] text-success"
          >
            <CheckCircle2 className="h-4 w-4 shrink-0" />
            <span className="truncate">
              Exported <strong className="font-mono">{lastOutcome.label}</strong> (
              {(lastOutcome.bytes / 1024).toFixed(1)} KB)
            </span>
          </div>
        )}
      </div>

      {/* Footer */}
      <div className="flex items-center justify-end gap-2 border-t border-line bg-panel px-5 py-3">
        <button
          type="button"
          onClick={onClose}
          className="rounded-sm border border-line-strong px-3 py-1.5 text-xs font-medium text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          Close
        </button>
        <button
          type="button"
          data-testid="export-submit-btn"
          disabled={busy || simBlocked}
          onClick={() => void handleExport()}
          className="inline-flex items-center gap-1.5 rounded-sm bg-ink px-4 py-1.5 text-xs font-semibold text-ink-on-solid transition hover:bg-ink/90 disabled:cursor-not-allowed disabled:opacity-50"
        >
          <Download className="h-3.5 w-3.5 text-brass" />
          <span>{busy ? "Exporting..." : isTauri ? "Export…" : "Export & Download"}</span>
        </button>
      </div>
    </ModalDialog>
  );
}
