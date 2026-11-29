// Avisos curtos sobre o resultado de um comando, com "Desfazer" quando existe o inverso.
import { create } from "zustand";

export type Toast = { id: string; kind: "success" | "error"; message: string; undo?: () => Promise<void> };

export const SUCCESS_TOAST_MS = 4_000;
export const UNDO_TOAST_MS = 8_000;
export const ERROR_TOAST_MS = 10_000;
export const TOAST_CAP = 4;

export type ToastStore = {
  toasts: Toast[];
  push(t: Omit<Toast, "id">): string;
  dismiss(id: string): void;
  /** Mouse ou foco em cima: o aviso não some enquanto a pessoa lê ou mira o "Desfazer". */
  hold(id: string): void;
  release(id: string): void;
  /** Tira o aviso antes de desfazer, para um segundo clique não repetir o inverso. */
  runUndo(id: string): Promise<void>;
  clear(): void;
};

const timers = new Map<string, ReturnType<typeof setTimeout>>();
let nextId = 0;

const duration = (t: Toast) => (t.kind === "error" ? ERROR_TOAST_MS : t.undo ? UNDO_TOAST_MS : SUCCESS_TOAST_MS);

function disarm(id: string) {
  clearTimeout(timers.get(id));
  timers.delete(id);
}

export const useToasts = create<ToastStore>()((set, get) => {
  const arm = (t: Toast) => {
    disarm(t.id);
    timers.set(t.id, setTimeout(() => get().dismiss(t.id), duration(t)));
  };
  return {
    toasts: [],
    push(input) {
      const toast: Toast = { ...input, id: `toast-${++nextId}` };
      const all = [...get().toasts, toast];
      // PERF: copia a lista a cada aviso; são no máximo TOAST_CAP e vêm de cliques.
      for (const old of all.slice(0, -TOAST_CAP)) disarm(old.id);
      set({ toasts: all.slice(-TOAST_CAP) });
      arm(toast);
      return toast.id;
    },
    dismiss(id) {
      disarm(id);
      set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
    },
    hold: disarm,
    release(id) {
      const t = get().toasts.find((t) => t.id === id);
      if (t) arm(t);
    },
    async runUndo(id) {
      const undo = get().toasts.find((t) => t.id === id)?.undo;
      if (!undo) return;
      get().dismiss(id);
      await undo();
    },
    clear() {
      for (const id of [...timers.keys()]) disarm(id);
      set({ toasts: [] });
    },
  };
});
