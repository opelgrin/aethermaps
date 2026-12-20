import { decodeDirtyPatchWire } from "./types";
import type {
  BrushStroke,
  CellClimateReport,
  DirtyPatch,
  EngineBridge,
  ExportOutcome,
  ExportReport,
  ExportRequest,
  HeightmapImportConfig,
  LayerId,
  NewWorldSpec,
  PlanetParams,
  ProgressCb,
  RiverNetwork,
  SaveProjectOutcome,
  SimProgress,
  SimSummary,
  ViewportBookmark,
  WorldMeta,
} from "./types";

interface ErrorPayload {
  error?: string;
}

type SimStreamEvent =
  | { type: "progress"; progress: SimProgress }
  | { type: "complete"; summary: SimSummary }
  | { type: "error"; error: string };

const DEFAULT_DEV_API_URL = "http://127.0.0.1:41731";

export class HttpDevBridge implements EngineBridge {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;

  constructor(baseUrl?: string, fetchImpl: typeof fetch = globalThis.fetch.bind(globalThis)) {
    const envUrl = import.meta.env?.VITE_AETHER_DEV_URL as string | undefined;
    this.baseUrl = (baseUrl ?? envUrl ?? DEFAULT_DEV_API_URL).replace(/\/+$/, "");
    this.fetchImpl = fetchImpl;
  }

  async getWorldMeta(): Promise<WorldMeta> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/meta`);
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async fetchLayerBinary(layer: LayerId, month?: number): Promise<ArrayBuffer> {
    const query = month !== undefined ? `?month=${encodeURIComponent(String(month))}` : "";
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/layer/${layer}${query}`);
    await assertOk(resp);
    return resp.arrayBuffer();
  }

  async fetchRiverNetwork(minDischargeM3ps?: number): Promise<RiverNetwork> {
    const query =
      minDischargeM3ps !== undefined
        ? `?min_discharge_m3ps=${encodeURIComponent(String(minDischargeM3ps))}`
        : "";
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/rivers${query}`);
    await assertOk(resp);
    return (await resp.json()) as RiverNetwork;
  }

  async applyBrush(stroke: BrushStroke): Promise<DirtyPatch> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/brush`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(stroke),
    });
    await assertOk(resp);
    return decodeDirtyPatchWire(await resp.arrayBuffer());
  }

  async undoTerrain(): Promise<DirtyPatch | null> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/undo`, {
      method: "POST",
    });
    if (resp.status === 204) return null;
    await assertOk(resp);
    const buf = await resp.arrayBuffer();
    return buf.byteLength === 0 ? null : decodeDirtyPatchWire(buf);
  }

  async redoTerrain(): Promise<DirtyPatch | null> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/redo`, {
      method: "POST",
    });
    if (resp.status === 204) return null;
    await assertOk(resp);
    const buf = await resp.arrayBuffer();
    return buf.byteLength === 0 ? null : decodeDirtyPatchWire(buf);
  }

  async createWorld(spec: NewWorldSpec): Promise<WorldMeta> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/new`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(spec),
    });
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async importHeightmap(
    pngBytes: ArrayBuffer,
    cfg: HeightmapImportConfig,
  ): Promise<WorldMeta> {
    const params = new URLSearchParams({
      name: cfg.name,
      width: String(cfg.target_width),
      height: String(cfg.target_height),
      min_elevation_m: String(cfg.min_elevation_m),
      max_elevation_m: String(cfg.max_elevation_m),
      sea_level_norm: String(cfg.sea_level_norm),
      auto_bathymetry: String(cfg.auto_bathymetry),
    });
    const resp = await this.fetchImpl(
      `${this.baseUrl}/api/world/import-heightmap?${params.toString()}`,
      {
        method: "POST",
        headers: { "Content-Type": "image/png" },
        body: pngBytes,
      },
    );
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async renameWorld(name: string): Promise<WorldMeta> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/rename`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name }),
    });
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async setBookmarks(bookmarks: ViewportBookmark[]): Promise<WorldMeta> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/bookmarks`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ bookmarks }),
    });
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async saveProject(): Promise<SaveProjectOutcome | null> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/project/save`);
    await assertOk(resp);
    const buf = await resp.arrayBuffer();
    const filename = resp.headers.get("X-Aether-Filename") ?? "world.aether";
    triggerBrowserDownload(buf, filename, "application/octet-stream");
    return { path: null, filename, bytes: buf.byteLength };
  }

  openProjectDialog(): Promise<{ meta: WorldMeta; path: string | null } | null> {
    // Browser mode uses the hidden <input type="file" accept=".aether"> element.
    return Promise.resolve(null);
  }

  async loadProjectFromBytes(bytes: ArrayBuffer): Promise<WorldMeta> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/project/load`, {
      method: "POST",
      headers: { "Content-Type": "application/octet-stream" },
      body: bytes,
    });
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async runSimulation(
    params: PlanetParams,
    onProgress: ProgressCb,
    simGrid?: { width: number; height: number },
  ): Promise<SimSummary> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/simulate`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        params,
        sim_width: simGrid?.width ?? null,
        sim_height: simGrid?.height ?? null,
      }),
    });
    await assertOk(resp);

    if (!resp.body) {
      const text = await resp.text();
      return parseSimulationStreamLines(text.split("\n"), onProgress);
    }

    const reader = resp.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    let summary: SimSummary | null = null;

    while (true) {
      const { value, done } = await reader.read();
      if (value) {
        buffer += decoder.decode(value, { stream: !done });
        const lines = buffer.split("\n");
        buffer = lines.pop() ?? "";
        summary = consumeStreamLines(lines, onProgress, summary);
      }
      if (done) {
        buffer += decoder.decode();
        if (buffer.trim().length > 0) {
          summary = consumeStreamLines([buffer], onProgress, summary);
        }
        break;
      }
    }

    if (!summary) {
      throw new Error("Simulation stream ended without a completion summary");
    }
    return summary;
  }

  async inspectPoint(lat: number, lon: number): Promise<CellClimateReport> {
    const query = `?lat=${encodeURIComponent(String(lat))}&lon=${encodeURIComponent(String(lon))}`;
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/inspect${query}`);
    await assertOk(resp);
    return (await resp.json()) as CellClimateReport;
  }

  async exportFile(req: ExportRequest): Promise<ExportReport> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/export`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    await assertOk(resp);
    return (await resp.json()) as ExportReport;
  }

  async exportInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/export-download`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    await assertOk(resp);
    const buf = await resp.arrayBuffer();
    const filename = resp.headers.get("X-Aether-Filename") ?? "aethermaps_export.zip";
    const contentType = resp.headers.get("Content-Type") ?? "application/octet-stream";
    triggerBrowserDownload(buf, filename, contentType);
    return { label: filename, fileCount: 1, bytes: buf.byteLength };
  }
}

function triggerBrowserDownload(bytes: ArrayBuffer, filename: string, contentType: string): void {
  if (typeof document === "undefined" || typeof URL === "undefined") {
    return;
  }
  const blob = new Blob([bytes], { type: contentType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.style.display = "none";
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function consumeStreamLines(
  lines: readonly string[],
  onProgress: ProgressCb,
  currentSummary: SimSummary | null,
): SimSummary | null {
  let summary = currentSummary;
  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (trimmed.length === 0) {
      continue;
    }
    const event = JSON.parse(trimmed) as SimStreamEvent;
    if (event.type === "progress") {
      onProgress(event.progress);
    } else if (event.type === "complete") {
      summary = event.summary;
    } else if (event.type === "error") {
      throw new Error(event.error);
    }
  }
  return summary;
}

function parseSimulationStreamLines(
  lines: readonly string[],
  onProgress: ProgressCb,
): SimSummary {
  const summary = consumeStreamLines(lines, onProgress, null);
  if (!summary) {
    throw new Error("Simulation stream ended without a completion summary");
  }
  return summary;
}

async function assertOk(resp: Response): Promise<void> {
  if (resp.ok) {
    return;
  }
  let detail = `${resp.status} ${resp.statusText}`;
  try {
    const payload = (await resp.json()) as ErrorPayload;
    if (typeof payload.error === "string" && payload.error.length > 0) {
      detail = payload.error;
    }
  } catch {
    // Response was not JSON; fall back to HTTP status text.
  }
  throw new Error(detail);
}
