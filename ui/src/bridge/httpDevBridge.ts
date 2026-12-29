import {
  BridgeError,
  decodeDirtyPatchWire,
  decodeLayerWire,
  decodeLayoutPreviewWire,
  decodePlatePreviewWire,
  ERROR_CODES,
} from "./types";
import type {
  BrushStroke,
  CellClimateReport,
  DirtyPatch,
  EngineBridge,
  ErosionProgress,
  ErosionProgressCb,
  ErosionRunResult,
  ExportOutcome,
  ExportRequest,
  GlobalErosionConfig,
  HeightmapImportConfig,
  LayerId,
  LayerRaster,
  LayoutPreview,
  LayoutPreviewRequest,
  NewWorldSpec,
  PlanetParams,
  PlateEditRequest,
  PlatePreview,
  PlatePreviewRequest,
  ProgressCb,
  RiverNetwork,
  SaveProjectOutcome,
  SimProgress,
  SimSummary,
  TerrainPreviewRequest,
  ViewportBookmark,
  WorldBuildProgress,
  WorldBuildProgressCb,
  WorldMeta,
} from "./types";

/** JSON error body from `serve-dev`: `error` is the human message, `code` the stable identifier. */
interface ErrorPayload {
  error?: string;
  code?: string;
  edit_index?: number;
}

/** One NDJSON line of a streamed run; `Done` holds the fields of its final line. */
type StreamEvent<Progress, Done> =
  | { type: "progress"; progress: Progress }
  | ({ type: "complete" } & Done)
  | { type: "error"; error: string; code?: string };

const DEFAULT_DEV_API_URL = "http://127.0.0.1:41731";

export class HttpDevBridge implements EngineBridge {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;

  constructor(baseUrl?: string, fetchImpl: typeof fetch = globalThis.fetch.bind(globalThis)) {
    const envUrl = import.meta.env?.VITE_AETHER_DEV_URL as string | undefined;
    this.baseUrl = (baseUrl ?? envUrl ?? DEFAULT_DEV_API_URL).replace(/\/+$/, "");
    this.fetchImpl = fetchImpl;
  }

  /** POSTs `payload` as JSON and returns the (status-checked) raw response. */
  private async postJsonRaw(path: string, payload: unknown): Promise<Response> {
    const resp = await this.fetchImpl(`${this.baseUrl}${path}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    await assertOk(resp);
    return resp;
  }

  private async postJson<T>(path: string, payload: unknown): Promise<T> {
    const resp = await this.postJsonRaw(path, payload);
    return (await resp.json()) as T;
  }

  /** Starts a streamed run, forwards its progress, and resolves with its final line. */
  private async postStream<Progress, Done>(
    path: string,
    payload: unknown,
    onProgress: (progress: Progress) => void,
  ): Promise<Done> {
    const resp = await this.postJsonRaw(path, payload);
    let done: Done | null = null;
    for await (const line of readLines(resp)) {
      const event = JSON.parse(line) as StreamEvent<Progress, Done>;
      if (event.type === "progress") {
        onProgress(event.progress);
      } else if (event.type === "complete") {
        done = event;
      } else {
        throw new BridgeError(event.code ?? ERROR_CODES.unknown, event.error);
      }
    }
    if (!done) {
      throw new BridgeError(
        ERROR_CODES.streamInterrupted,
        "The engine stopped responding before the run finished",
      );
    }
    return done;
  }

  private async postOptionalDirtyPatch(path: string): Promise<DirtyPatch | null> {
    const resp = await this.fetchImpl(`${this.baseUrl}${path}`, { method: "POST" });
    if (resp.status === 204) return null;
    await assertOk(resp);
    const buf = await resp.arrayBuffer();
    return buf.byteLength === 0 ? null : decodeDirtyPatchWire(buf);
  }

  async getWorldMeta(): Promise<WorldMeta> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/meta`);
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  async fetchLayerBinary(layer: LayerId, month?: number): Promise<LayerRaster> {
    const query = month !== undefined ? `?month=${encodeURIComponent(String(month))}` : "";
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/layer/${layer}${query}`);
    await assertOk(resp);
    return decodeLayerWire(await resp.arrayBuffer());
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
    const resp = await this.postJsonRaw("/api/world/brush", stroke);
    return decodeDirtyPatchWire(await resp.arrayBuffer());
  }

  undoTerrain(): Promise<DirtyPatch | null> {
    return this.postOptionalDirtyPatch("/api/world/undo");
  }

  redoTerrain(): Promise<DirtyPatch | null> {
    return this.postOptionalDirtyPatch("/api/world/redo");
  }

  async previewTerrain(req: TerrainPreviewRequest): Promise<LayerRaster> {
    const resp = await this.postJsonRaw("/api/world/preview", req);
    return decodeLayerWire(await resp.arrayBuffer());
  }

  async previewLayout(req: LayoutPreviewRequest): Promise<LayoutPreview> {
    const resp = await this.postJsonRaw("/api/world/preview-layout", req);
    return decodeLayoutPreviewWire(await resp.arrayBuffer());
  }

  async createWorld(spec: NewWorldSpec, onProgress: WorldBuildProgressCb): Promise<WorldMeta> {
    const { meta } = await this.postStream<WorldBuildProgress, { meta: WorldMeta }>(
      "/api/world/new",
      spec,
      onProgress,
    );
    return meta;
  }

  async previewPlates(req: PlatePreviewRequest): Promise<PlatePreview> {
    const resp = await this.postJsonRaw("/api/world/plates/preview", req);
    return decodePlatePreviewWire(await resp.arrayBuffer());
  }

  async rebuildPlates(
    req: PlateEditRequest,
    onProgress: WorldBuildProgressCb,
  ): Promise<WorldMeta> {
    const { meta } = await this.postStream<WorldBuildProgress, { meta: WorldMeta }>(
      "/api/world/plates/rebuild",
      req,
      onProgress,
    );
    return meta;
  }

  async cancelCreateWorld(): Promise<void> {
    await this.postJsonRaw("/api/world/new/cancel", {});
  }

  async importHeightmap(
    pngBytes: ArrayBuffer,
    cfg: HeightmapImportConfig,
  ): Promise<WorldMeta> {
    // Same JSON config Tauri sends in its `x-aether-config` header; a query parameter keeps
    // non-ASCII world names intact (fetch headers must be ByteStrings).
    const query = `?config=${encodeURIComponent(JSON.stringify(cfg))}`;
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/import-heightmap${query}`, {
      method: "POST",
      headers: { "Content-Type": "image/png" },
      body: pngBytes,
    });
    await assertOk(resp);
    return (await resp.json()) as WorldMeta;
  }

  renameWorld(name: string): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/world/rename", { name });
  }

  setBookmarks(bookmarks: ViewportBookmark[]): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/world/bookmarks", { bookmarks });
  }

  setPlanetParams(
    params: PlanetParams,
    simGrid?: { width: number; height: number },
  ): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/world/params", {
      params,
      sim_width: simGrid?.width ?? null,
      sim_height: simGrid?.height ?? null,
    });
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
    const { summary } = await this.postStream<SimProgress, { summary: SimSummary }>(
      "/api/world/simulate",
      { params, sim_width: simGrid?.width ?? null, sim_height: simGrid?.height ?? null },
      onProgress,
    );
    return summary;
  }

  async runGlobalErosion(
    config: GlobalErosionConfig,
    onProgress: ErosionProgressCb,
  ): Promise<ErosionRunResult> {
    const { result } = await this.postStream<ErosionProgress, { result: ErosionRunResult }>(
      "/api/world/erode",
      config,
      onProgress,
    );
    return result;
  }

  async inspectPoint(lat: number, lon: number): Promise<CellClimateReport> {
    const query = `?lat=${encodeURIComponent(String(lat))}&lon=${encodeURIComponent(String(lon))}`;
    const resp = await this.fetchImpl(`${this.baseUrl}/api/world/inspect${query}`);
    await assertOk(resp);
    return (await resp.json()) as CellClimateReport;
  }

  async exportInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    const resp = await this.postJsonRaw("/api/world/export-download", req);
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

/** Yields the non-empty lines of a response body as they arrive. */
async function* readLines(resp: Response): AsyncGenerator<string> {
  let buffer = "";
  if (resp.body) {
    const reader = resp.body.getReader();
    const decoder = new TextDecoder();
    let finished = false;
    try {
      while (true) {
        const { value, done } = await reader.read();
        buffer += done ? decoder.decode() : decoder.decode(value, { stream: true });
        if (done) {
          finished = true;
          break;
        }
        const lines = buffer.split("\n");
        buffer = lines.pop() ?? "";
        yield* lines.filter((line) => line.trim().length > 0);
      }
    } finally {
      if (!finished) {
        await reader.cancel().catch(() => {});
      }
      reader.releaseLock();
    }
  } else {
    buffer = await resp.text();
  }
  yield* buffer.split("\n").filter((line) => line.trim().length > 0);
}

async function assertOk(resp: Response): Promise<void> {
  if (resp.ok) {
    return;
  }
  let code: string = ERROR_CODES.unknown;
  let message = `${resp.status} ${resp.statusText}`;
  let editIndex: number | undefined;
  try {
    const payload = (await resp.json()) as ErrorPayload;
    if (typeof payload.error === "string" && payload.error.length > 0) {
      message = payload.error;
    }
    if (typeof payload.code === "string" && payload.code.length > 0) {
      code = payload.code;
    }
    editIndex = payload.edit_index;
  } catch {
    // Response was not JSON; fall back to HTTP status text.
  }
  throw new BridgeError(code, message, editIndex);
}
