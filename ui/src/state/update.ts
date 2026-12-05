// Estado da atualização do app. Vale por sessão; a preferência "automático" fica em `settings`.
import { create } from "zustand";
import { getPlatform, type AvailableUpdate } from "@/platform";

export type UpdateStatus = "idle" | "checking" | "current" | "available" | "installing" | "error";

export type UpdateStore = {
  status: UpdateStatus;
  available: AvailableUpdate | null;
  lastCheck: number | null;
  /** 0..1 durante o download; `null` sem tamanho conhecido ou fora dele. */
  progress: number | null;
  error: { stage: "check" | "install"; message: string } | null;
  check(): Promise<AvailableUpdate | null>;
  install(): Promise<void>;
};

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const busy = (s: UpdateStatus) => s === "checking" || s === "installing";

export const useUpdate = create<UpdateStore>()((set, get) => ({
  status: "idle",
  available: null,
  lastCheck: null,
  progress: null,
  error: null,
  async check() {
    // Verificar durante o download fecharia o `Update` que está sendo instalado.
    if (busy(get().status)) return get().available;
    set({ status: "checking", error: null });
    try {
      const available = await getPlatform().checkUpdate();
      set({ status: available ? "available" : "current", available, lastCheck: Date.now() });
      return available;
    } catch (e) {
      // `available` sai junto: o adaptador pode já ter fechado o recurso anterior.
      set({ status: "error", available: null, error: { stage: "check", message: message(e) }, lastCheck: Date.now() });
      return null;
    }
  },
  async install() {
    const { available, status } = get();
    if (available === null || busy(status)) return;
    set({ status: "installing", progress: null, error: null });
    try {
      // PERF: cada aviso de progresso vira um `set`; só quem lê `progress` re-renderiza.
      await available.install((progress) => set({ progress }));
      // No Windows o app já terá fechado; se voltou, nada mais a mostrar.
      set({ status: "current", available: null, progress: null });
    } catch (e) {
      set({ status: "error", progress: null, error: { stage: "install", message: message(e) } });
    }
  },
}));
