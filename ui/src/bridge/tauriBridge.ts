import { invoke as tauriInvoke, type InvokeArgs, type InvokeOptions } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { confirm as confirmDialog, open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";

import {
  BridgeError,
  decodeDirtyPatchWire,
  decodeLayerWire,
  decodeLayoutPreviewWire,
  decodePlatePreviewWire,
  decodePoliticalMapWire,
  decodeRegionRiversWire,
  ERROR_CODES,
  slugifyFilename,
  toBridgeError,
} from "./types";
import type {
  LayerRaster,
  BrushStroke,
  CellClimateReport,
  DirtyPatch,
  EngineBridge,
  ErosionProgress,
  ErosionProgressCb,
  ErosionRunResult,
  ExportOutcome,
  ExportReport,
  ExportRequest,
  GlobalErosionConfig,
  HeightmapImportConfig,
  LayerId,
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

const SIM_PROGRESS_EVENT = "sim-progress";
const EROSION_PROGRESS_EVENT = "erosion-progress";
const WORLD_BUILD_PROGRESS_EVENT = "world-build-progress";
const REGION_PROGRESS_EVENT = "region-progress";
const REALMS_PROGRESS_EVENT = "realms-progress";
const MENU_ACTION_EVENT = "menu-action";
const OPEN_FILE_EVENT = "open-file-requested";
const IMPORT_CONFIG_HEADER = "x-aether-config";

type BinaryIpcResult = ArrayBuffer | Uint8Array | number[];

/**
 * `invoke` that rejects with a `BridgeError`. The Rust shell rejects with a serialized
 * `{ code, message }` object, which the bare Tauri API surfaces as a non-`Error` value.
 */
async function invoke<T>(cmd: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> {
  try {
    return await tauriInvoke<T>(cmd, args, options);
  } catch (err) {
    throw toBridgeError(err);
  }
}

/** `invoke` that passes the progress events of the command to `onProgress` while it runs. */
async function invokeWithProgress<P, R>(
  event: string,
  onProgress: (progress: P) => void,
  cmd: string,
  args: InvokeArgs,
): Promise<R> {
  const unlisten = await listen<P>(event, ({ payload }) => onProgress(payload));
  try {
    return await invoke<R>(cmd, args);
  } finally {
    unlisten();
  }
}

export class TauriBridge implements EngineBridge {
  getWorldMeta(): Promise<WorldMeta> {
    return invoke<WorldMeta>("get_world_meta");
  }

  async fetchLayerBinary(layer: LayerId, month?: number): Promise<LayerRaster> {
    const result = await invoke<BinaryIpcResult>("fetch_layer_binary", {
      layer,
      month: month ?? null,
    });
    return decodeLayerWire(toArrayBuffer(result));
  }

  fetchRiverNetwork(minDischargeM3ps?: number): Promise<RiverNetwork> {
    return invoke<RiverNetwork>("fetch_river_network", {
      minDischargeM3ps: minDischargeM3ps ?? null,
    });
  }

  async fetchPoliticalMap(): Promise<PoliticalMap> {
    return decodePoliticalMapWire(toArrayBuffer(await invoke<BinaryIpcResult>("fetch_realms")));
  }

  generateRealms(settings: RealmSettings, onProgress: RealmsProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<RealmsProgress, WorldMeta>(
      REALMS_PROGRESS_EVENT,
      onProgress,
      "generate_realms",
      { settings },
    );
  }

  updateRealms(onProgress: RealmsProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<RealmsProgress, WorldMeta>(
      REALMS_PROGRESS_EVENT,
      onProgress,
      "update_realms",
      {},
    );
  }

  editRealms(edit: RealmEdit, onProgress: RealmsProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<RealmsProgress, WorldMeta>(
      REALMS_PROGRESS_EVENT,
      onProgress,
      "edit_realms",
      { edit },
    );
  }

  undoRealms(): Promise<WorldMeta> {
    return invoke<WorldMeta>("undo_realms");
  }

  redoRealms(): Promise<WorldMeta> {
    return invoke<WorldMeta>("redo_realms");
  }

  async cancelRealms(): Promise<void> {
    await invoke("cancel_realms");
  }

  async applyBrush(stroke: BrushStroke): Promise<DirtyPatch> {
    const raw = await invoke<BinaryIpcResult>("apply_brush", { stroke });
    return decodeDirtyPatchWire(toArrayBuffer(raw));
  }

  undoTerrain(): Promise<DirtyPatch | null> {
    return this.invokeOptionalDirtyPatch("undo_terrain");
  }

  redoTerrain(): Promise<DirtyPatch | null> {
    return this.invokeOptionalDirtyPatch("redo_terrain");
  }

  private async invokeOptionalDirtyPatch(command: string): Promise<DirtyPatch | null> {
    const raw = await invoke<BinaryIpcResult>(command);
    const buf = toArrayBuffer(raw);
    return buf.byteLength === 0 ? null : decodeDirtyPatchWire(buf);
  }

  async previewTerrain(req: TerrainPreviewRequest): Promise<LayerRaster> {
    const raw = await invoke<BinaryIpcResult>("preview_terrain", { req });
    return decodeLayerWire(toArrayBuffer(raw));
  }

  async previewLayout(req: LayoutPreviewRequest): Promise<LayoutPreview> {
    const raw = await invoke<BinaryIpcResult>("preview_layout", { req });
    return decodeLayoutPreviewWire(toArrayBuffer(raw));
  }

  createWorld(spec: NewWorldSpec, onProgress: WorldBuildProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<WorldBuildProgress, WorldMeta>(
      WORLD_BUILD_PROGRESS_EVENT,
      onProgress,
      "create_world",
      { spec },
    );
  }

  async previewPlates(req: PlatePreviewRequest): Promise<PlatePreview> {
    const raw = await invoke<BinaryIpcResult>("preview_plates", { req });
    return decodePlatePreviewWire(toArrayBuffer(raw));
  }

  rebuildPlates(req: PlateEditRequest, onProgress: WorldBuildProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<WorldBuildProgress, WorldMeta>(
      WORLD_BUILD_PROGRESS_EVENT,
      onProgress,
      "rebuild_plates",
      { req },
    );
  }

  createRegion(spec: RegionSpec, onProgress: RegionProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<RegionProgress, WorldMeta>(
      REGION_PROGRESS_EVENT,
      onProgress,
      "create_region",
      { spec },
    );
  }

  openRegion(id: string): Promise<WorldMeta> {
    return invoke<WorldMeta>("open_region", { id });
  }

  updateRegion(id: string, onProgress: RegionProgressCb): Promise<WorldMeta> {
    return invokeWithProgress<RegionProgress, WorldMeta>(
      REGION_PROGRESS_EVENT,
      onProgress,
      "update_region",
      { id },
    );
  }

  renameRegion(id: string, name: string): Promise<WorldMeta> {
    return invoke<WorldMeta>("rename_region", { id, name });
  }

  deleteRegion(id: string): Promise<WorldMeta> {
    return invoke<WorldMeta>("delete_region", { id });
  }

  async cancelCreateRegion(): Promise<void> {
    await invoke("cancel_create_region");
  }

  async fetchRegionLayer(layer: LayerId, month?: number): Promise<LayerRaster> {
    const raw = await invoke<BinaryIpcResult>("fetch_region_layer", { layer, month: month ?? null });
    return decodeLayerWire(toArrayBuffer(raw));
  }

  async fetchRegionCover(): Promise<LayerRaster> {
    return decodeLayerWire(toArrayBuffer(await invoke<BinaryIpcResult>("fetch_region_cover")));
  }

  async fetchRegionRivers(): Promise<RegionRivers> {
    const raw = await invoke<BinaryIpcResult>("fetch_region_rivers");
    return decodeRegionRiversWire(toArrayBuffer(raw));
  }

  inspectRegionPoint(lat: number, lon: number): Promise<CellClimateReport> {
    return invoke<CellClimateReport>("inspect_region_point", { lat, lon });
  }

  regionFrameFromFocus(focus: RegionFocus): Promise<RegionFrame> {
    return invoke<RegionFrame>("region_frame_from_focus", { focus });
  }

  fetchRegionRealms(): Promise<RegionRealmsView | null> {
    return invoke<RegionRealmsView | null>("fetch_region_realms");
  }

  generateRegionRealms(settings?: RegionalRealmSettings): Promise<WorldMeta> {
    return invoke<WorldMeta>("generate_region_realms", { settings: settings ?? null });
  }

  updateRegionRealms(): Promise<WorldMeta> {
    return invoke<WorldMeta>("update_region_realms");
  }

  editRegionRealms(edit: RegionalEdit): Promise<WorldMeta> {
    return invoke<WorldMeta>("edit_region_realms", { edit });
  }

  undoRegionRealms(): Promise<WorldMeta> {
    return invoke<WorldMeta>("undo_region_realms");
  }

  redoRegionRealms(): Promise<WorldMeta> {
    return invoke<WorldMeta>("redo_region_realms");
  }

  async cancelCreateWorld(): Promise<void> {
    await invoke("cancel_create_world");
  }

  importHeightmap(pngBytes: ArrayBuffer, cfg: HeightmapImportConfig): Promise<WorldMeta> {
    return invoke<WorldMeta>("import_heightmap", new Uint8Array(pngBytes), {
      headers: {
        [IMPORT_CONFIG_HEADER]: JSON.stringify(cfg),
      },
    });
  }

  renameWorld(name: string): Promise<WorldMeta> {
    return invoke<WorldMeta>("rename_world", { name });
  }

  setBookmarks(bookmarks: ViewportBookmark[]): Promise<WorldMeta> {
    return invoke<WorldMeta>("set_bookmarks", { bookmarks });
  }

  setPlanetParams(
    params: PlanetParams,
    simGrid?: { width: number; height: number },
  ): Promise<WorldMeta> {
    return invoke<WorldMeta>("set_planet_params", {
      params,
      simWidth: simGrid?.width ?? null,
      simHeight: simGrid?.height ?? null,
    });
  }

  async saveProject(existingPath?: string | null): Promise<SaveProjectOutcome | null> {
    let targetPath = existingPath ?? null;
    if (!targetPath) {
      const meta = await this.getWorldMeta();
      const slug = slugifyFilename(meta.name);
      const chosen = await saveDialog({
        title: "Save AetherMaps Project",
        defaultPath: `${slug}.aether`,
        filters: [{ name: "AetherMaps Project", extensions: ["aether"] }],
      });
      if (!chosen) return null;
      targetPath = chosen;
    }
    const bytes = await invoke<number>("save_project_path", { path: targetPath });
    const filename = targetPath.split(/[\\/]/).pop() ?? targetPath;
    return { path: targetPath, filename, bytes };
  }

  async openProjectDialog(): Promise<{ meta: WorldMeta; path: string | null } | null> {
    const selected = await openDialog({
      title: "Open AetherMaps Project",
      multiple: false,
      directory: false,
      filters: [{ name: "AetherMaps Project", extensions: ["aether"] }],
    });
    if (!selected || Array.isArray(selected)) return null;
    const meta = await invoke<WorldMeta>("load_project_path", { path: selected });
    return { meta, path: selected };
  }

  loadProjectFromPath(path: string): Promise<WorldMeta> {
    return invoke<WorldMeta>("load_project_path", { path });
  }

  loadProjectFromBytes(): Promise<WorldMeta> {
    return Promise.reject(
      new BridgeError(ERROR_CODES.unsupported, "Use openProjectDialog() in Tauri desktop mode"),
    );
  }

  runSimulation(
    params: PlanetParams,
    onProgress: ProgressCb,
    simGrid?: { width: number; height: number },
  ): Promise<SimSummary> {
    return invokeWithProgress<SimProgress, SimSummary>(
      SIM_PROGRESS_EVENT,
      onProgress,
      "run_simulation",
      {
        params,
        simWidth: simGrid?.width ?? null,
        simHeight: simGrid?.height ?? null,
      },
    );
  }

  runGlobalErosion(
    config: GlobalErosionConfig,
    onProgress: ErosionProgressCb,
  ): Promise<ErosionRunResult> {
    return invokeWithProgress<ErosionProgress, ErosionRunResult>(
      EROSION_PROGRESS_EVENT,
      onProgress,
      "run_global_erosion",
      { config },
    );
  }

  inspectPoint(lat: number, lon: number): Promise<CellClimateReport> {
    return invoke<CellClimateReport>("inspect_point", { lat, lon });
  }

  private exportFile(req: ExportRequest): Promise<ExportReport> {
    return invoke<ExportReport>("export_file", { req });
  }

  private exportRegionFile(req: ExportRequest): Promise<ExportReport> {
    return invoke<ExportReport>("export_region_file", { req });
  }

  async exportInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    const meta = await this.getWorldMeta();
    return this.runExportDialog(meta.name, req, (next) => this.exportFile(next));
  }

  async exportRegionInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    const meta = await this.getWorldMeta();
    const name = meta.region?.name ?? meta.name;
    return this.runExportDialog(name, req, (next) => this.exportRegionFile(next));
  }

  private async runExportDialog(
    name: string,
    req: ExportRequest,
    run: (next: ExportRequest) => Promise<ExportReport>,
  ): Promise<ExportOutcome | null> {
    const slug = slugifyFilename(name);

    const isSinglePng = req.format === "png_render" && !req.include_monthly_sequence;
    const isSingleHeightmapPng = req.format === "heightmap16_bit" && !req.as_zip;
    const wantsZip = req.as_zip === true;

    let chosen: string | null;
    if (isSinglePng) {
      chosen = await saveDialog({
        title: "Export Map PNG Render",
        defaultPath: `${slug}_${req.layer ?? "biome"}.png`,
        filters: [{ name: "PNG Image", extensions: ["png"] }],
      });
    } else if (isSingleHeightmapPng) {
      chosen = await saveDialog({
        title: "Export 16-bit Heightmap PNG (+ JSON sidecar)",
        defaultPath: `${slug}_heightmap.png`,
        filters: [{ name: "16-bit PNG Heightmap", extensions: ["png"] }],
      });
    } else if (wantsZip) {
      chosen = await saveDialog({
        title: "Export Archive (.zip)",
        defaultPath: `${slug}_${req.format}.zip`,
        filters: [{ name: "ZIP Archive", extensions: ["zip"] }],
      });
    } else {
      const picked = await openDialog({
        title: "Choose Export Output Folder",
        directory: true,
        multiple: false,
      });
      chosen = typeof picked === "string" ? picked : null;
    }

    if (!chosen) return null;
    const report = await run({ ...req, destination_path: chosen });
    return {
      label: report.output_path,
      fileCount: report.files_written.length,
      bytes: report.total_bytes,
    };
  }

  async confirmDiscardChanges(message: string): Promise<boolean> {
    return confirmDialog(message, {
      title: "Unsaved Changes",
      kind: "warning",
      okLabel: "Discard Changes",
      cancelLabel: "Cancel",
    });
  }

  takeLaunchOpenPath(): Promise<string | null> {
    return invoke<string | null>("take_launch_open_path");
  }

  async onOpenFileRequest(cb: (path: string) => void): Promise<() => void> {
    return listen<string>(OPEN_FILE_EVENT, (event) => {
      cb(event.payload);
    });
  }

  async onCloseRequested(cb: () => Promise<boolean>): Promise<() => void> {
    const appWindow = getCurrentWindow();
    return appWindow.onCloseRequested(async (event) => {
      event.preventDefault();
      if (await cb()) {
        await appWindow.destroy();
      }
    });
  }

  async onNativeMenuAction(cb: (actionId: string) => void): Promise<() => void> {
    return listen<string>(MENU_ACTION_EVENT, (event) => {
      cb(event.payload);
    });
  }
}

function toArrayBuffer(result: BinaryIpcResult): ArrayBuffer {
  if (result instanceof ArrayBuffer) {
    return result;
  }
  if (result instanceof Uint8Array) {
    if (
      result.byteOffset === 0 &&
      result.byteLength === result.buffer.byteLength &&
      result.buffer instanceof ArrayBuffer
    ) {
      return result.buffer;
    }
    const copy = new Uint8Array(result.byteLength);
    copy.set(result);
    return copy.buffer;
  }
  return new Uint8Array(result).buffer;
}
