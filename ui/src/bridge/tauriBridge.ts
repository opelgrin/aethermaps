import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { decodeDirtyPatchWire } from "./types";
import type {
  BrushStroke,
  CellClimateReport,
  DirtyPatch,
  EngineBridge,
  ExportRequest,
  HeightmapImportConfig,
  LayerId,
  NewWorldSpec,
  PlanetParams,
  ProgressCb,
  RiverNetwork,
  SimProgress,
  SimSummary,
  WorldMeta,
} from "./types";

const SIM_PROGRESS_EVENT = "sim-progress";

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

  async runSimulation(params: PlanetParams, onProgress: ProgressCb): Promise<SimSummary> {
    const unlisten = await listen<SimProgress>(SIM_PROGRESS_EVENT, (event) => {
      onProgress(event.payload);
    });
    try {
      return await invoke<SimSummary>("run_simulation", {
        params,
        simWidth: null,
        simHeight: null,
      });
    } finally {
      unlisten();
    }
  }

  inspectPoint(lat: number, lon: number): Promise<CellClimateReport> {
    return invoke<CellClimateReport>("inspect_point", { lat, lon });
  }

  async exportFile(req: ExportRequest): Promise<void> {
    await invoke("export_file", { req });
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
