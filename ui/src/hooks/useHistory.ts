// Busca o histórico ao abrir a aba e a cada minuto. Só a resposta mais nova vale.
import { useEffect, useState } from "react";
import { historyFetcher, type HistoryRange } from "@/connection/history";
import type { Profile } from "@/connection/profiles";
import type { HistoryView } from "@/protocol/HistoryView";
import { activeProfile, useSettings } from "@/state/settings";

export const HISTORY_REFRESH_MS = 60_000;

type Held = {
  profile: Profile;
  range: HistoryRange;
  character: string | null;
  data: HistoryView | null;
  error: boolean;
};

export function useHistory(range: HistoryRange, character: string | null) {
  const profile = useSettings(activeProfile);
  const [held, setHeld] = useState<Held | null>(null);

  useEffect(() => {
    let alive = true;
    let sent = 0;
    let applied = 0;
    const load = () => {
      const id = ++sent;
      const apply = (data: HistoryView | null) => {
        if (!alive || id < applied) return;
        applied = id;
        setHeld((old) => {
          const same = old?.profile === profile && old.range === range && old.character === character;
          // Falha de atualização não apaga o que já está na tela.
          return { profile, range, character, data: data ?? (same ? old.data : null), error: data === null };
        });
      };
      const tz = -new Date().getTimezoneOffset();
      historyFetcher()(profile, { range, character, tz }).then(apply, () => apply(null));
    };
    load();
    const timer = setInterval(load, HISTORY_REFRESH_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [profile, range, character]);

  // Resposta de outro filtro não é mostrada como se fosse deste.
  const mine = held?.profile === profile && held.range === range && held.character === character ? held : null;
  return { data: mine?.data ?? null, error: mine?.error ?? false, loading: mine === null };
}
