// Regras da tela sobre o estado da frota: o que o botão principal faz e quando se pode dirigir.
import type { BotView } from "@/protocol/BotView";
import { useBot } from "@/state/store";

export type BotAction = { action: "start" | "stop" | null; disabled: boolean };

export function botAction(bot: BotView | undefined, live: boolean): BotAction {
  const action =
    bot === undefined || bot.state === "stopping" ? null : bot.state === "stopped" ? "start" : "stop";
  return { action, disabled: !live || action === null };
}

/** Dirigir (fixar, pular, pausar, replanejar) só faz sentido com a frota rodando e ao vivo. */
export function canSteer(bot: BotView | undefined, live: boolean): boolean {
  return live && bot?.state === "running";
}

export function useCanSteer(): boolean {
  return useBot((s) => canSteer(s.data?.bot, s.conn.phase === "live"));
}
