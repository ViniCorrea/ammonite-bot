// Fronteira de plataforma: toda interação com Tauri/navegador (janela, notificações, autostart)
// passa por este contrato. Nenhum arquivo fora de `src/platform/` pode importar `@tauri-apps/*`.

export type NotificationPermissionState = "granted" | "denied" | "default" | "unsupported";

export type AvailableUpdate = {
  version: string;
  /** Protocolo do bot que a versão fala; `null` se o manifesto não disser. */
  protocol: number | null;
  /** Baixa e instala; no Windows o app fecha e o instalador o reabre. `null` = tamanho desconhecido. */
  install(onProgress: (fraction: number | null) => void): Promise<void>;
};

export interface PlatformAdapter {
  readonly isDesktop: boolean;
  readonly hasWindowControls: boolean;
  readonly supportsAutostart: boolean;
  minimizeWindow(): Promise<void>;
  toggleMaximizeWindow(): Promise<void>;
  isWindowMaximized(): Promise<boolean>;
  onWindowMaximizedChange(cb: (maximized: boolean) => void): Promise<() => void>;
  closeWindow(): Promise<void>;
  notificationPermission(): Promise<NotificationPermissionState>;
  requestNotificationPermission(): Promise<NotificationPermissionState>;
  notify(title: string, body: string): Promise<void>;
  /** Dica do ícone na bandeja; sem efeito onde não há bandeja. */
  setTrayStatus(text: string): Promise<void>;
  isAutostartEnabled(): Promise<boolean>;
  setAutostartEnabled(enabled: boolean): Promise<void>;
  readonly supportsUpdates: boolean;
  appVersion(): Promise<string | null>;
  /** `null` = já está na mais recente. Rejeita quando não dá para verificar. */
  checkUpdate(): Promise<AvailableUpdate | null>;
}
