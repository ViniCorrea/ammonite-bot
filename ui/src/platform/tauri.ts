// Adaptador desktop Tauri v2: imports dinâmicos e preguiçosos para que carregar `platform/`
// num navegador nunca execute IPC nem puxe módulos Tauri antes da hora.
import type { Update } from "@tauri-apps/plugin-updater";
import { readProtocol } from "@/lib/update";
import type { AvailableUpdate, NotificationPermissionState, PlatformAdapter } from "./types";

const CHECK_TIMEOUT_MS = 30_000;
/** Prazo do download inteiro: o plugin não tem nenhum por padrão. */
const DOWNLOAD_TIMEOUT_MS = 10 * 60_000;
/** O `Update` é um recurso do lado Rust; o anterior é fechado antes de guardar outro. */
let held: Update | null = null;

function normalizePermission(raw: unknown): NotificationPermissionState {
  if (raw === "granted" || raw === "denied" || raw === "default") return raw;
  return "default";
}

export const tauriAdapter: PlatformAdapter = {
  isDesktop: true,
  hasWindowControls: true,
  supportsAutostart: true,
  async minimizeWindow(): Promise<void> {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().minimize();
    } catch {
      // Falha de IPC da janela não deve gerar rejeição não tratada.
    }
  },
  async toggleMaximizeWindow(): Promise<void> {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().toggleMaximize();
    } catch {
      // Falha de IPC da janela não deve gerar rejeição não tratada.
    }
  },
  async isWindowMaximized(): Promise<boolean> {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      return await getCurrentWindow().isMaximized();
    } catch {
      return false;
    }
  },
  async onWindowMaximizedChange(cb: (maximized: boolean) => void): Promise<() => void> {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      const win = getCurrentWindow();
      let last = await win.isMaximized();
      // Tauri v2 não emite um evento dedicado de maximização; observamos `onResized` e filtramos mudanças.
      // PERF: durante arrasto de borda `onResized` dispara por quadro; se houver pressão de IPC, debouncar.
      const unlisten = await win.onResized(async () => {
        try {
          const next = await win.isMaximized();
          if (next !== last) {
            last = next;
            cb(next);
          }
        } catch {
          // Janela pode estar fechando durante o redimensionamento.
        }
      });
      return unlisten;
    } catch {
      return () => {};
    }
  },
  async closeWindow(): Promise<void> {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().close();
    } catch {
      // Falha de IPC da janela não deve gerar rejeição não tratada.
    }
  },
  async notificationPermission(): Promise<NotificationPermissionState> {
    try {
      const { isPermissionGranted } = await import("@tauri-apps/plugin-notification");
      return (await isPermissionGranted()) ? "granted" : "default";
    } catch {
      return "unsupported";
    }
  },
  async requestNotificationPermission(): Promise<NotificationPermissionState> {
    try {
      const { isPermissionGranted, requestPermission } = await import("@tauri-apps/plugin-notification");
      if (await isPermissionGranted()) return "granted";
      return normalizePermission(await requestPermission());
    } catch {
      return "unsupported";
    }
  },
  async notify(title: string, body: string): Promise<void> {
    try {
      const { isPermissionGranted, sendNotification } = await import("@tauri-apps/plugin-notification");
      if (!(await isPermissionGranted())) return;
      sendNotification({ title, body });
    } catch {
      // Falha silenciosa: notificação nunca deve interromper o fluxo principal.
    }
  },
  async setTrayStatus(text: string): Promise<void> {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("set_tray_status", { text });
    } catch {
      // A dica é cosmética: um app antigo sem o comando segue funcionando.
    }
  },
  async isAutostartEnabled(): Promise<boolean> {
    try {
      const { isEnabled } = await import("@tauri-apps/plugin-autostart");
      return await isEnabled();
    } catch {
      return false;
    }
  },
  async setAutostartEnabled(enabled: boolean): Promise<void> {
    // Propaga falhas de registro no SO para o chamador manter o estado visual da chave intacto.
    const { enable, disable } = await import("@tauri-apps/plugin-autostart");
    if (enabled) await enable();
    else await disable();
  },
  supportsUpdates: true,
  async appVersion(): Promise<string | null> {
    try {
      const { getVersion } = await import("@tauri-apps/api/app");
      return await getVersion();
    } catch {
      return null;
    }
  },
  async checkUpdate(): Promise<AvailableUpdate | null> {
    // Sem `try`: quem chama mostra o erro nos Ajustes.
    const { check } = await import("@tauri-apps/plugin-updater");
    const update = await check({ timeout: CHECK_TIMEOUT_MS });
    await held?.close().catch(() => {});
    held = update;
    if (update === null) return null;
    return {
      version: update.version,
      protocol: readProtocol(update.rawJson),
      async install(onProgress) {
        let total: number | undefined;
        let received = 0;
        await update.downloadAndInstall((e) => {
          if (e.event === "Started") total = e.data.contentLength;
          else if (e.event === "Progress") received += e.data.chunkLength;
          // PERF: um aviso por pedaço baixado; se a barra pesar, avisar só quando o inteiro mudar.
          onProgress(total ? Math.min(1, received / total) : null);
        }, { timeout: DOWNLOAD_TIMEOUT_MS });
      },
    };
  },
};
