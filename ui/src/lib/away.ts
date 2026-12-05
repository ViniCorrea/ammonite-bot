// "Enquanto você esteve fora": o que se lembra da última vez que alguém olhou, e a diferença para agora.
// Só usa o que já vem do bot; nada de protocolo novo.
import type { BotData } from "@/state/types";
import { totalGold } from "./fleet";

export type SeenCharacter = { level: number; gold: number; skills: Record<string, number> };

export type Seen = {
  /** Instante no relógio do bot, para comparar com o `at` dos eventos. */
  at: number;
  account: string;
  points: number;
  bankGold: number;
  characters: Record<string, SeenCharacter>;
};

export type LevelUp = { name: string; skill: string | null; from: number; to: number };

export type AwaySummary = {
  since: number;
  points: number;
  /** `null` quando algum personagem lembrado não está carregado: a soma não seria comparável. */
  gold: number | null;
  levels: LevelUp[];
  achievements: string[];
  sales: { count: number; total: number };
  trips: number;
};

/** O que há para lembrar agora; `null` antes de qualquer personagem carregar (zeros inventados). */
export function takeSeen(data: BotData, at: number): Seen | null {
  const loaded = data.characters.filter((c) => c.loaded);
  if (loaded.length === 0) return null;
  return {
    at,
    account: data.account.account,
    points: data.account.points_earned,
    bankGold: data.account.bank_gold,
    characters: Object.fromEntries(
      loaded.map((c) => [
        c.name,
        { level: c.level, gold: c.gold, skills: Object.fromEntries(c.skills.map((s) => [s.name, s.level])) },
      ]),
    ),
  };
}

/** Quem não está carregado agora continua com o que se sabia. */
export function mergeSeen(prev: Seen | null, next: Seen): Seen {
  if (!prev || prev.account !== next.account) return next;
  return { ...next, characters: { ...prev.characters, ...next.characters } };
}

// PERF: buscas lineares em feed (≤ 20 mil), negócios e disparos a cada render do painel, que só
// existe até ser dispensado; memorizar no painel pagaria se isso pesasse.
export function awaySummary(from: Seen, data: BotData): AwaySummary | null {
  if (from.account !== data.account.account) return null;
  const loaded = data.characters.filter((c) => c.loaded);
  if (loaded.length === 0) return null;

  const levels: LevelUp[] = [];
  for (const c of loaded) {
    const before = from.characters[c.name];
    if (!before) continue;
    if (c.level > before.level) levels.push({ name: c.name, skill: null, from: before.level, to: c.level });
    for (const s of c.skills) {
      const was = before.skills[s.name];
      if (was !== undefined && s.level > was) levels.push({ name: c.name, skill: s.name, from: was, to: s.level });
    }
  }

  const remembered = Object.entries(from.characters);
  const comparable = remembered.every(([name]) => loaded.some((c) => c.name === name));
  const goldBefore = remembered.reduce((sum, [, c]) => sum + c.gold, from.bankGold);
  const goldNow = totalGold(
    loaded.filter((c) => c.name in from.characters),
    data.account.bank_gold,
  );

  const after = (at: string) => Date.parse(at) > from.at;
  const sales = data.economy.trades.filter((t) => (t.kind === "sold" || t.kind === "npc_sold") && after(t.at));

  return {
    since: from.at,
    points: data.account.points_earned - from.points,
    gold: comparable && goldNow !== null ? goldNow - goldBefore : null,
    levels,
    achievements: data.feed.flatMap((e) => (e.payload.kind === "AchievementEarned" && after(e.at) ? [e.payload.code] : [])),
    sales: { count: sales.length, total: sales.reduce((sum, t) => sum + t.total, 0) },
    trips: data.health.circuit_breaker_trips.filter((t) => after(t.at)).length,
  };
}
