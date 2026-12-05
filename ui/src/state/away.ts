// A última vez que alguém olhou (por bot) e o resumo ainda não dispensado. Fica no armazenamento do
// navegador para valer depois de fechar o app.
import { create } from "zustand";
import { mergeSeen, takeSeen, type Seen } from "@/lib/away";
import type { BotData } from "./types";

/** Menos que isto longe da tela não é "estar fora". */
export const AWAY_MS = 15 * 60_000;

type Saved = { seen: Seen; from: Seen | null };

export type AwayStore = {
  /** Bot a que o estado se refere (perfil + endereço). */
  key: string | null;
  /** Começo do resumo a mostrar; `null` = nada. */
  from: Seen | null;
  /** Chamado só quando a pessoa está olhando. `now` no relógio do bot. */
  check(key: string, data: BotData, now: number): void;
  dismiss(): void;
};

const storageKey = (key: string) => `artifacts-control.away.${key}`;

const isSeen = (v: unknown): v is Seen => {
  const s = v as Partial<Seen> | null;
  return typeof s?.at === "number" && typeof s.points === "number" && typeof s.characters === "object" && s.characters !== null;
};

function read(key: string): Saved | null {
  try {
    const raw = localStorage.getItem(storageKey(key));
    const parsed = raw === null ? null : (JSON.parse(raw) as Partial<Saved>);
    if (!parsed || !isSeen(parsed.seen)) return null;
    return { seen: parsed.seen, from: isSeen(parsed.from) ? parsed.from : null };
  } catch {
    return null;
  }
}

// PERF: grava poucos KB a cada checagem (30 s); síncrono, mas irrelevante nessa frequência.
function write(key: string, saved: Saved) {
  try {
    localStorage.setItem(storageKey(key), JSON.stringify(saved));
  } catch {
    // Sem onde guardar: não há resumo depois de fechar o app.
  }
}

export const useAway = create<AwayStore>()((set, get) => ({
  key: null,
  from: null,
  check(key, data, now) {
    const next = takeSeen(data, now);
    if (!next) return;
    const saved = read(key);
    const previous = saved && saved.seen.account === next.account ? saved : null;
    // Um resumo não dispensado mantém o começo antigo, mesmo depois de outra ausência.
    const from = previous?.from ?? (previous && now - previous.seen.at >= AWAY_MS ? previous.seen : null);
    write(key, { seen: mergeSeen(previous?.seen ?? null, next), from });
    set({ key, from });
  },
  dismiss() {
    const { key } = get();
    if (key !== null) {
      const saved = read(key);
      if (saved) write(key, { ...saved, from: null });
    }
    set({ from: null });
  },
}));
