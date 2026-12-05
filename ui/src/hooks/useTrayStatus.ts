// Mantém a dica do ícone na bandeja em dia (só o app de desktop tem bandeja). Montar só no `LiveApp`.
import { useEffect } from "react";
import { trayStatus } from "@/lib/trayStatus";
import { getPlatform } from "@/platform";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

export function useTrayStatus(): void {
  const language = useSettings((s) => s.language);
  // PERF: o seletor monta o texto a cada evento (cinco personagens); como devolve uma string,
  // o React só roda o efeito, e o IPC, quando ela muda.
  const text = useBot((s) => trayStatus(s.data, s.conn.phase === "live", language));
  useEffect(() => void getPlatform().setTrayStatus(text), [text]);
}
