// A lista única do que pede um olhar: tirada das mesmas views que os cartões e a tela de Saúde.
import type { BotRunState } from "@/protocol/BotRunState";
import type { CharacterView } from "@/protocol/CharacterView";
import type { HistoryStatus } from "@/protocol/HistoryStatus";
import { RESTART_BURST_THRESHOLD } from "./notifications";

/** Em ordem de gravidade. */
const PROBLEMS = ["given_up", "not_found", "restart_cap", "restarting", "finished", "stuck", "restart_burst"] as const;
export type Problem = (typeof PROBLEMS)[number];

export type AttentionItem = {
  name: string;
  problem: Problem;
  /** Motivo do travamento, como o bot mandou. */
  detail: string | null;
  restarts: number;
};

function supervisorProblem(c: CharacterView): Problem | null {
  const s = c.supervisor;
  if (s.reason === "not_found") return "not_found";
  if (s.state === "given_up") return "given_up";
  if (s.state === "finished") return "finished";
  if (s.state === "sleeping" && s.reason === "restart_cap") return "restart_cap";
  if (s.state === "sleeping" && s.reason === "failure") return "restarting";
  return null;
}

/** O que se perde do histórico não volta, então o aviso vale mesmo com o bot parado. */
export function historyProblem(status: HistoryStatus | null): "history_unavailable" | "history_incomplete" | null {
  if (status === "unavailable") return "history_unavailable";
  return status === "degraded" ? "history_incomplete" : null;
}

// PERF: refeito a cada evento do bot; cinco personagens e no máximo dois itens por um.
export function attentionItems(characters: CharacterView[], bot: BotRunState): AttentionItem[] {
  // Parado, ligando ou desligando, o que o supervisor disse por último não é um problema atual.
  if (bot !== "running") return [];
  const items: AttentionItem[] = [];
  for (const c of characters) {
    const restarts = c.supervisor.restarts_last_hour;
    const add = (problem: Problem, detail: string | null = null) => items.push({ name: c.name, problem, detail, restarts });
    const down = supervisorProblem(c);
    if (down) add(down);
    if (c.stuck !== null) add("stuck", c.stuck);
    if (!down && restarts >= RESTART_BURST_THRESHOLD) add("restart_burst");
  }
  return items.sort((a, b) => PROBLEMS.indexOf(a.problem) - PROBLEMS.indexOf(b.problem));
}
