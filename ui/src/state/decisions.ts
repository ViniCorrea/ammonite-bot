import type { DecisionOutcome } from "@/protocol/DecisionOutcome";
import type { DecisionView } from "@/protocol/DecisionView";

/** O mesmo tamanho do anel do bot (`DECISION_HISTORY_LEN`). */
export const DECISION_CAP = 100;

export const appendDecision = (list: DecisionView[], next: DecisionView): DecisionView[] =>
  [...list, next].slice(-DECISION_CAP);

export const finishDecision = (list: DecisionView[], id: number, outcome: DecisionOutcome): DecisionView[] =>
  list.map((d) => (d.id === id ? { ...d, outcome } : d));

/**
 * Junta o histórico pedido por HTTP com o que chegou por evento enquanto a resposta vinha: união
 * por id; de duas cópias vale a que já tem resultado.
 */
// PERF: ≤ 200 itens e só ao abrir a tela.
export function mergeDecisions(live: DecisionView[], fetched: DecisionView[]): DecisionView[] {
  const byId = new Map(fetched.map((d) => [d.id, d]));
  for (const d of live) if (d.outcome !== null || !byId.has(d.id)) byId.set(d.id, d);
  return [...byId.values()].sort((a, b) => a.id - b.id).slice(-DECISION_CAP);
}

/**
 * `null` segue a mais nova. Uma inspecionada que saiu do histórico continua na tela (a cópia
 * guardada): inspecionar nunca pula sozinho.
 */
export function selectDecision(list: DecisionView[], held: DecisionView | null): DecisionView | null {
  if (held === null) return list[list.length - 1] ?? null;
  return list.find((d) => d.id === held.id) ?? held;
}
