import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";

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

const SIM_PROGRESS_EVENT = "sim-progress";
const MENU_ACTION_EVENT = "menu-action";

export class TauriBridge implements EngineBridge {
  getWorldMeta(): Promise<WorldMeta> {
    return invoke<WorldMeta>("get_world_meta");
  }

  async fetchLayerBinary(layer: LayerId, month?: number): Promise<ArrayBuffer> {
    const result = await invoke<ArrayBuffer | Uint8Array | number[]>("fetch_layer_binary", {
      layer,
      month: month ?? null,
    });
    if (result instanceof ArrayBuffer) {
      return result;
    }
    if (result instanceof Uint8Array) {
      const copy = new Uint8Array(result.byteLength);
      copy.set(result);
      return copy.buffer;
    }
    return new Uint8Array(result).buffer;
  }

  fetchRiverNetwork(minDischargeM3ps?: number): Promise<RiverNetwork> {
    return invoke<RiverNetwork>("fetch_river_network", {
      minDischargeM3ps: minDischargeM3ps ?? null,
    });
  }

  async applyBrush(stroke: BrushStroke): Promise<DirtyPatch> {
    const raw = await invoke<ArrayBuffer | Uint8Array | number[]>("apply_brush", { stroke });
    return decodeDirtyPatchWire(toArrayBuffer(raw));
  }

  async undoTerrain(): Promise<DirtyPatch | null> {
    const raw = await invoke<ArrayBuffer | Uint8Array | number[]>("undo_terrain");
    const buf = toArrayBuffer(raw);
    return buf.byteLength === 0 ? null : decodeDirtyPatchWire(buf);
  }

  async redoTerrain(): Promise<DirtyPatch | null> {
    const raw = await invoke<ArrayBuffer | Uint8Array | number[]>("redo_terrain");
    const buf = toArrayBuffer(raw);
    return buf.byteLength === 0 ? null : decodeDirtyPatchWire(buf);
  }

  createWorld(spec: NewWorldSpec): Promise<WorldMeta> {
    return invoke<WorldMeta>("create_world", { spec });
  }

  importHeightmap(pngBytes: ArrayBuffer, cfg: HeightmapImportConfig): Promise<WorldMeta> {
    return invoke<WorldMeta>("import_heightmap", {
      pngBytes: Array.from(new Uint8Array(pngBytes)),
      cfg,
    });
  }

  renameWorld(name: string): Promise<WorldMeta> {
    return invoke<WorldMeta>("rename_world", { name });
  }

  setBookmarks(bookmarks: ViewportBookmark[]): Promise<WorldMeta> {
    return invoke<WorldMeta>("set_bookmarks", { bookmarks });
  }

  async saveProject(existingPath?: string | null): Promise<SaveProjectOutcome | null> {
    let targetPath = existingPath ?? null;
    if (!targetPath) {
      const meta = await this.getWorldMeta();
      const slug = meta.name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, "") || "world";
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
    return Promise.reject(new Error("Use openProjectDialog() in Tauri desktop mode"));
  }

  async runSimulation(
    params: PlanetParams,
    onProgress: ProgressCb,
    simGrid?: { width: number; height: number },
  ): Promise<SimSummary> {
    const unlisten = await listen<SimProgress>(SIM_PROGRESS_EVENT, (event) => {
      onProgress(event.payload);
    });
    try {
      return await invoke<SimSummary>("run_simulation", {
        params,
        simWidth: simGrid?.width ?? null,
        simHeight: simGrid?.height ?? null,
      });
    } finally {
      unlisten();
    }
  }

  inspectPoint(lat: number, lon: number): Promise<CellClimateReport> {
    return invoke<CellClimateReport>("inspect_point", { lat, lon });
  }

  exportFile(req: ExportRequest): Promise<ExportReport> {
    return invoke<ExportReport>("export_file", { req });
  }

  async exportInteractive(req: ExportRequest): Promise<ExportOutcome | null> {
    const meta = await this.getWorldMeta();
    const slug = meta.name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, "") || "world";

    const isSinglePng = req.format === "png_render" && !req.include_monthly_sequence;
    const isSingleHeightmapPng = req.format === "heightmap16_bit" && !req.as_zip;
    const wantsZip = req.as_zip === true;

    let chosen: string | null = null;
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
    const report = await this.exportFile({ ...req, destination_path: chosen });
    return {
      label: report.output_path,
      fileCount: report.files_written.length,
      bytes: report.total_bytes,
    };
  }

  async onNativeMenuAction(cb: (actionId: string) => void): Promise<() => void> {
    return listen<string>(MENU_ACTION_EVENT, (event) => {
      cb(event.payload);
    });
  }
}

function toArrayBuffer(result: ArrayBuffer | Uint8Array | number[]): ArrayBuffer {
  if (result instanceof ArrayBuffer) {
    return result;
  }
  if (result instanceof Uint8Array) {
    const copy = new Uint8Array(result.byteLength);
    copy.set(result);
    return copy.buffer;
  }
  return new Uint8Array(result).buffer;
}
