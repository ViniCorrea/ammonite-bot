// Adaptador padrão para navegador: sem controles de janela nem autostart; usa Notification API quando disponível.
import type { NotificationPermissionState, PlatformAdapter } from "./types";

const noop = async () => {};

function normalizePermission(raw: unknown): NotificationPermissionState {
  if (raw === "granted" || raw === "denied" || raw === "default") return raw;
  return "unsupported";
}

function webNotification(): typeof Notification | null {
  try {
    return typeof globalThis.Notification === "function" ? globalThis.Notification : null;
  } catch {
    return null;
  }
}

export const browserAdapter: PlatformAdapter = {
  isDesktop: false,
  hasWindowControls: false,
  supportsAutostart: false,
  minimizeWindow: noop,
  toggleMaximizeWindow: noop,
  isWindowMaximized: async () => false,
  onWindowMaximizedChange: async () => () => {},
  closeWindow: noop,
  async notificationPermission(): Promise<NotificationPermissionState> {
    const N = webNotification();
    if (!N) return "unsupported";
    try {
      return normalizePermission(N.permission);
    } catch {
      return "unsupported";
    }
  },
  async requestNotificationPermission(): Promise<NotificationPermissionState> {
    const N = webNotification();
    if (!N || typeof N.requestPermission !== "function") return "unsupported";
    try {
      return normalizePermission(await N.requestPermission());
    } catch {
      return "denied";
    }
  },
  async notify(title: string, body: string): Promise<void> {
    const N = webNotification();
    if (!N) return;
    try {
      if (N.permission !== "granted") return;
      new N(title, { body });
    } catch {
      // Ambientes restritos (ou abas sem contexto seguro) podem lançar ao criar Notification.
    }
  },
  setTrayStatus: noop,
  isAutostartEnabled: async () => false,
  setAutostartEnabled: noop,
  supportsUpdates: false,
  appVersion: async () => null,
  checkUpdate: async () => null,
};
