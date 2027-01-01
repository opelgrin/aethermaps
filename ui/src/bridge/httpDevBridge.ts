import {
  BridgeError,
  decodeDirtyPatchWire,
  decodeLayerWire,
  decodeLayoutPreviewWire,
  decodePlatePreviewWire,
  decodePoliticalMapWire,
  decodeRegionRiversWire,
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
  PoliticalMap,
  ProgressCb,
  RealmEdit,
  RealmSettings,
  RealmsProgress,
  RealmsProgressCb,
  RegionFocus,
  RegionFrame,
  RegionProgress,
  RegionProgressCb,
  RegionRealmsView,
  RegionRivers,
  RegionSpec,
  RegionalEdit,
  RegionalRealmSettings,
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
  | ({ type: "error" } & ErrorPayload);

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
        throw reportedError(event, "The engine failed without saying why");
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

  private async getBytes(path: string): Promise<ArrayBuffer> {
    const resp = await this.fetchImpl(`${this.baseUrl}${path}`);
    await assertOk(resp);
    return resp.arrayBuffer();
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
    return decodeLayerWire(await this.getBytes(`/api/world/layer/${layer}${query}`));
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

  async fetchPoliticalMap(): Promise<PoliticalMap> {
    return decodePoliticalMapWire(await this.getBytes("/api/world/realms"));
  }

  async generateRealms(settings: RealmSettings, onProgress: RealmsProgressCb): Promise<WorldMeta> {
    const { meta } = await this.postStream<RealmsProgress, { meta: WorldMeta }>(
      "/api/world/realms/generate",
      { settings },
      onProgress,
    );
    return meta;
  }

  async updateRealms(onProgress: RealmsProgressCb): Promise<WorldMeta> {
    const { meta } = await this.postStream<RealmsProgress, { meta: WorldMeta }>(
      "/api/world/realms/update",
      {},
      onProgress,
    );
    return meta;
  }

  async editRealms(edit: RealmEdit, onProgress: RealmsProgressCb): Promise<WorldMeta> {
    const { meta } = await this.postStream<RealmsProgress, { meta: WorldMeta }>(
      "/api/world/realms/edit",
      edit,
      onProgress,
    );
    return meta;
  }

  undoRealms(): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/world/realms/undo", {});
  }

  redoRealms(): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/world/realms/redo", {});
  }

  async cancelRealms(): Promise<void> {
    await this.postJsonRaw("/api/world/realms/cancel", {});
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

  async createRegion(spec: RegionSpec, onProgress: RegionProgressCb): Promise<WorldMeta> {
    const { meta } = await this.postStream<RegionProgress, { meta: WorldMeta }>(
      "/api/region/new",
      spec,
      onProgress,
    );
    return meta;
  }

  openRegion(id: string): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/open", { id });
  }

  async updateRegion(id: string, onProgress: RegionProgressCb): Promise<WorldMeta> {
    const { meta } = await this.postStream<RegionProgress, { meta: WorldMeta }>(
      "/api/region/update",
      { id },
      onProgress,
    );
    return meta;
  }

  renameRegion(id: string, name: string): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/rename", { id, name });
  }

  deleteRegion(id: string): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/delete", { id });
  }

  async cancelCreateRegion(): Promise<void> {
    await this.postJsonRaw("/api/region/new/cancel", {});
  }

  async fetchRegionLayer(layer: LayerId, month?: number): Promise<LayerRaster> {
    const query = month !== undefined ? `?month=${encodeURIComponent(String(month))}` : "";
    return decodeLayerWire(await this.getBytes(`/api/region/layer/${layer}${query}`));
  }

  async fetchRegionCover(): Promise<LayerRaster> {
    return decodeLayerWire(await this.getBytes("/api/region/cover"));
  }

  async fetchRegionRivers(): Promise<RegionRivers> {
    return decodeRegionRiversWire(await this.getBytes("/api/region/rivers"));
  }

  async inspectRegionPoint(lat: number, lon: number): Promise<CellClimateReport> {
    const query = `?lat=${encodeURIComponent(String(lat))}&lon=${encodeURIComponent(String(lon))}`;
    const resp = await this.fetchImpl(`${this.baseUrl}/api/region/inspect${query}`);
    await assertOk(resp);
    return (await resp.json()) as CellClimateReport;
  }

  regionFrameFromFocus(focus: RegionFocus): Promise<RegionFrame> {
    return this.postJson<RegionFrame>("/api/region/frame-from-focus", { focus });
  }

  async fetchRegionRealms(): Promise<RegionRealmsView | null> {
    const resp = await this.fetchImpl(`${this.baseUrl}/api/region/realms`);
    await assertOk(resp);
    return (await resp.json()) as RegionRealmsView | null;
  }

  generateRegionRealms(settings?: RegionalRealmSettings): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/realms/generate", {
      settings: settings ?? null,
    });
  }

  updateRegionRealms(): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/realms/update", {});
  }

  editRegionRealms(edit: RegionalEdit): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/realms/edit", edit);
  }

  undoRegionRealms(): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/realms/undo", {});
  }

  redoRegionRealms(): Promise<WorldMeta> {
    return this.postJson<WorldMeta>("/api/region/realms/redo", {});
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

  exportInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    return this.downloadExport("/api/world/export-download", req);
  }

  exportRegionInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    return this.downloadExport("/api/region/export-download", req);
  }

  private async downloadExport(endpoint: string, req: ExportRequest): Promise<ExportOutcome> {
    const resp = await this.postJsonRaw(endpoint, req);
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
  let payload: ErrorPayload | null = null;
  try {
    payload = (await resp.json()) as ErrorPayload | null;
  } catch {
    // Response was not JSON; fall back to HTTP status text.
  }
  throw reportedError(payload ?? {}, `${resp.status} ${resp.statusText}`);
}

function reportedError({ error, code, edit_index }: ErrorPayload, fallback: string): BridgeError {
  return new BridgeError(code || ERROR_CODES.unknown, error || fallback, edit_index);
}
