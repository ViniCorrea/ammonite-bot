// Regras da tela Planejador: filtro, busca, quem pode fixar ou pular o quê. Funções puras.
import { messages, stripAccents } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { CharacterView } from "@/protocol/CharacterView";
import type { RankedView } from "@/protocol/RankedView";
import type { SkipView } from "@/protocol/SkipView";
import { humanize } from "./format";

export type PlannerFilter = "all" | "active" | "blocked" | "pinned";

const fold = (s: string) => stripAccents(s).toLowerCase();

// PERF: normaliza o nome de cada conquista a cada tecla e a cada plano; são ~100 linhas. Um índice
// já normalizado por plano evitaria, se um dia a digitação engasgar.
export function filterRanked(ranked: RankedView[], filter: PlannerFilter, search: string): RankedView[] {
  const q = fold(search.trim());
  return ranked.filter(
    (r) =>
      (filter === "all" ||
        (filter === "active" && r.assigned_to.length > 0) ||
        (filter === "blocked" && r.blocked !== null) ||
        (filter === "pinned" && r.pinned_by.length > 0)) &&
      fold(`${humanize(r.code)} ${r.code}`).includes(q),
  );
}

/** O bot manda o nome do motivo (`MonsterTooStrong`); texto desconhecido passa como veio. */
export function blockReason(reason: string, lang: Language): string {
  const known: Record<string, string> = messages(lang).planner.blockReasons;
  return Object.hasOwn(known, reason) ? known[reason] : reason;
}

/**
 * Se vale oferecer o pin. Só nega quando ninguém consegue: todo objetivo está feito ou bloqueado
 * sem pré-requisito. `executors` NÃO serve para isso: é da conta inteira (só o mais barato aparece
 * em treino ou pré-requisito), e o bot valida por personagem; o resto ele mesmo recusa.
 */
export function canPin(r: RankedView): boolean {
  return r.objectives.some((o) => o.remaining > 0 && (o.blocked === null || o.prerequisite !== null));
}

/** Objetivo a pular: o da meta atual, um que liste o personagem, ou o primeiro que falta. */
// PERF: buscas lineares em poucos objetivos e cinco personagens, só ao desenhar menus e inspetor.
export function skipObjective(r: RankedView, c: CharacterView): number | null {
  if (c.goal?.achievement === r.code) return c.goal.objective;
  const left = r.objectives.filter((o) => o.remaining > 0);
  return (left.find((o) => o.executors.includes(c.name)) ?? left[0])?.index ?? null;
}

/**
 * Pulos ainda valendo em `botNow` (relógio do bot). O bot só poda os de 1 h vencidos no próximo
 * plano, então a lista pode trazer um que já acabou: mostrá-lo como ativo seria dado velho na tela.
 * "Até reiniciar" sempre fica; expiração ilegível também (não dá para afirmar que venceu).
 */
// PERF: um `Date.parse` por pulo a cada batida do relógio do inspetor; são poucos pulos.
export function activeSkips(skips: SkipView[], botNow: number): SkipView[] {
  return skips.filter((s) => {
    if (s.expires_at === null) return true;
    const until = Date.parse(s.expires_at);
    return Number.isNaN(until) || until > botNow;
  });
}
