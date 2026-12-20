import { HttpDevBridge } from "./httpDevBridge";
import { TauriBridge } from "./tauriBridge";
import type { EngineBridge } from "./types";

export * from "./types";
export { HttpDevBridge } from "./httpDevBridge";
export { TauriBridge } from "./tauriBridge";

export type RuntimeMode = "tauri" | "http-dev";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function getRuntimeMode(): RuntimeMode {
  return isTauriRuntime() ? "tauri" : "http-dev";
}

export function createEngineBridge(): EngineBridge {
  return isTauriRuntime() ? new TauriBridge() : new HttpDevBridge();
}
