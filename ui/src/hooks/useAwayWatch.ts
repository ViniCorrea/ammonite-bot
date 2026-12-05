// Anota o estado enquanto alguém olha (janela visível e com foco). Escondido na bandeja não conta,
// e é a falta de anotações que vira o "enquanto você esteve fora". Montar só no `LiveApp`.
import { useEffect } from "react";
import type { Profile } from "@/connection/profiles";
import { useAway } from "@/state/away";
import { useBot } from "@/state/store";

const CHECK_MS = 30_000;

export function useAwayWatch(profile: Profile): void {
  const { id, url } = profile;
  useEffect(() => {
    const key = `${id}|${url}`;
    // O resumo de outro bot não fica na tela sob este.
    if (useAway.getState().key !== key) useAway.setState({ key, from: null });
    const check = () => {
      const { data, conn, clockOffsetMs } = useBot.getState();
      if (!data || conn.phase !== "live") return;
      if (document.visibilityState !== "visible" || !document.hasFocus()) return;
      useAway.getState().check(key, data, Date.now() + clockOffsetMs);
    };
    // Um snapshot novo ou a volta ao vivo valem na hora; os eventos comuns esperam o relógio.
    const unsubscribe = useBot.subscribe((s, prev) => {
      if (s.snapshotGen !== prev.snapshotGen || s.conn.phase !== prev.conn.phase) check();
    });
    const timer = setInterval(check, CHECK_MS);
    window.addEventListener("focus", check);
    check();
    return () => {
      unsubscribe();
      clearInterval(timer);
      window.removeEventListener("focus", check);
    };
  }, [id, url]);
}
