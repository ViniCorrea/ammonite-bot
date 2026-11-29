// Regras da tela Planejador: filtro, busca, quem pode fixar ou pular o quê. Funções puras.
import { messages, stripAccents } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { CharacterView } from "@/protocol/CharacterView";
import type { RankedView } from "@/protocol/RankedView";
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
 * O objetivo de `r` que o personagem pode trabalhar: o da meta atual, se for esta conquista, ou o
 * primeiro que o tem entre os executores. `null` = não pode (o bot recusaria o pin).
 */
// PERF: buscas lineares em poucos objetivos e cinco personagens, só ao desenhar menus e inspetor.
export function targetObjective(r: RankedView, c: CharacterView): number | null {
  if (c.goal?.achievement === r.code) return c.goal.objective;
  return r.objectives.find((o) => o.executors.includes(c.name))?.index ?? null;
}
