// Regras da tela Atividade: filtros do feed, detecção de erro, busca sem acento e limite de entrada em rajadas.
import { stripAccents, translateBot, type Language } from "@/i18n";
import { humanize } from "@/lib/format";
import type { FeedEvent } from "@/state/types";

export type FeedKind = "all" | "step" | "log" | "achievement";

export const SYSTEM_CHARACTER = "__system__";

export type ActivityFilters = {
  character: string; // "" = todos, SYSTEM_CHARACTER = character === null, senão nome exato
  kind: FeedKind;
  errorsOnly: boolean;
  search: string;
};

const LOG_ERROR_RE = /\b(circuit-breaker|erro|falhou|pânico|429)\b|✗/i;

const fold = (s: string) => stripAccents(s).toLowerCase();

/** Personagem associado ao evento do feed, ou `null` quando é do sistema / conta. */
export function feedCharacter(e: FeedEvent): string | null {
  switch (e.payload.kind) {
    case "StepFinished":
    case "Log":
      return e.payload.character;
    case "AchievementEarned":
      return null;
  }
}

/** Indica se o evento representa falha (passo não-ok ou linha de log de erro/alerta). */
export function isFeedError(e: FeedEvent): boolean {
  switch (e.payload.kind) {
    case "StepFinished":
      return !e.payload.ok;
    case "Log":
      return LOG_ERROR_RE.test(e.payload.line);
    case "AchievementEarned":
      return false;
  }
}

function matchesKind(e: FeedEvent, kind: FeedKind): boolean {
  switch (kind) {
    case "all":
      return true;
    case "step":
      return e.payload.kind === "StepFinished";
    case "log":
      return e.payload.kind === "Log";
    case "achievement":
      return e.payload.kind === "AchievementEarned";
  }
}

function searchText(e: FeedEvent, lang: Language): string {
  const p = e.payload;
  switch (p.kind) {
    case "StepFinished": {
      const parts = [
        p.character,
        p.step.kind,
        p.step.label,
        translateBot(p.step.label, lang),
        p.step.decision,
        translateBot(p.step.decision, lang),
      ];
      if (p.error_code !== null) parts.push(String(p.error_code));
      if (p.message !== null) parts.push(p.message);
      return parts.join(" ");
    }
    case "Log":
      return p.character ? `${p.character} ${p.line}` : p.line;
    case "AchievementEarned":
      return `${humanize(p.code)} ${p.code}`;
  }
}

/** Filtra o feed por personagem, tipo, somente erros e busca sem acento no idioma ativo. */
// PERF: normaliza texto (`stripAccents` + `translateBot`) sob demanda quando há termo de busca;
// aplica primeiro os filtros baratos (tipo, personagem, erro) e pula normalização com busca vazia.
// Um WeakMap por evento + idioma evitaria retrabalho se a busca em 20 mil linhas engasgar.
export function filterFeed(feed: FeedEvent[], filters: ActivityFilters, lang: Language = "en"): FeedEvent[] {
  const q = fold(filters.search.trim());
  return feed.filter((e) => {
    if (!matchesKind(e, filters.kind)) return false;
    if (filters.character !== "") {
      const owner = feedCharacter(e);
      if (filters.character === SYSTEM_CHARACTER) {
        if (owner !== null) return false;
      } else if (owner !== filters.character) {
        return false;
      }
    }
    if (filters.errorsOnly && !isFeedError(e)) return false;
    if (q !== "" && !fold(searchText(e, lang)).includes(q)) return false;
    return true;
  });
}

/**
 * Devolve os `seq` recém-chegados após `prevLastSeq` que devem animar entrada.
 * Na carga inicial (`prevLastSeq === null`) devolve vazio; em rajadas limita aos últimos `cap`.
 */
// PERF: percorre de trás para frente e para ao atingir `cap` ou cruzar `prevLastSeq`,
// mantendo atualizações ao vivo em O(novos) em vez de varrer até 20 mil itens.
export function enteringSeqs(prevLastSeq: number | null, items: FeedEvent[], cap = 6): Set<number> {
  const out = new Set<number>();
  if (prevLastSeq === null || cap <= 0) return out;
  for (let i = items.length - 1; i >= 0 && out.size < cap; i--) {
    const seq = items[i].seq;
    if (seq > prevLastSeq) out.add(seq);
    else break;
  }
  return out;
}
