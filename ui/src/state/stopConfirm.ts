// A pergunta "parar o bot?": o botão do título e a paleta abrem a mesma caixa.
import { create } from "zustand";

export const useStopConfirm = create<{ open: boolean; ask(): void; close(): void }>()((set) => ({
  open: false,
  ask: () => set({ open: true }),
  close: () => set({ open: false }),
}));
