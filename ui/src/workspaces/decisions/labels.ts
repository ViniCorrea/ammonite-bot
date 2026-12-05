import type { Messages } from "@/i18n/messages";
import type { DecisionView } from "@/protocol/DecisionView";

/** O rótulo de uma entrada: espera é uma chave fixa do bot; o resto é a frase do passo. */
export function decisionLabel(d: DecisionView, t: Messages, translate: (label: string) => string): string {
  if (d.source === "wait") return (t.decisions.wait as Record<string, string>)[d.label] ?? d.label;
  const label = translate(d.label);
  return d.source === "proof" ? `${t.decisions.proof}: ${label}` : label;
}
