// Seleção automática do adaptador de plataforma (Tauri vs navegador) com gancho de teste.
import { browserAdapter } from "./browser";
import { tauriAdapter } from "./tauri";
import type { PlatformAdapter } from "./types";

export type { AvailableUpdate, NotificationPermissionState, PlatformAdapter } from "./types";

let testOverride: PlatformAdapter | null = null;

function detectDefault(): PlatformAdapter {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window ? tauriAdapter : browserAdapter;
}

export function getPlatform(): PlatformAdapter {
  return testOverride ?? detectDefault();
}

export function setPlatformForTest(adapter: PlatformAdapter | null): void {
  testOverride = adapter;
}
