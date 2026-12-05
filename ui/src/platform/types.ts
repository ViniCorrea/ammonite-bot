// Fronteira de plataforma: toda interação com Tauri/navegador (janela, notificações, autostart)
// passa por este contrato. Nenhum arquivo fora de `src/platform/` pode importar `@tauri-apps/*`.

export type NotificationPermissionState = "granted" | "denied" | "default" | "unsupported";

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
}
