import { anchorCooldown } from "@/lib/time";
import type { CharacterView } from "@/protocol/CharacterView";
import type { Event } from "@/protocol/Event";
import type { Snapshot } from "@/protocol/Snapshot";
import { appendDecision, finishDecision } from "./decisions";
import type { ActivityEvent, BotData, Clock, CooldownAnchor, FeedEvent } from "./types";

export const ACTIVITY_RETENTION_MS = 75 * 60_000;
export const ACTIVITY_CAP = 5_000;
export const FEED_CAP = 20_000;

function isActivity(e: Event): e is ActivityEvent {
  const { kind } = e.payload;
  return kind === "StepStarted" || kind === "StepFinished" || kind === "AchievementEarned";
}

function isFeedEvent(e: Event): e is FeedEvent {
  const { kind } = e.payload;
  return kind === "StepFinished" || kind === "Log" || kind === "AchievementEarned";
}

// Um `at` ilegível vira NaN, a comparação dá falso e o evento sai.
const isRecent = (e: Event, clock: Clock) => Date.parse(e.at) >= clock.bot - ACTIVITY_RETENTION_MS;

// PERF: cada evento de atividade refiltra e copia a lista (até 5000 itens, com um `Date.parse`
// cada). Como ela é quase ordenada, dava para cortar só o começo ou guardar o instante já
// convertido; a poucos eventos por cooldown, não compensa.
function retain(activity: ActivityEvent[], clock: Clock): ActivityEvent[] {
  return activity.filter((e) => isRecent(e, clock)).slice(-ACTIVITY_CAP);
}

/** Estado inteiro a partir de um snapshot; nada do estado anterior entra. */
export function fromSnapshot(s: Snapshot, clock: Clock): BotData {
  const cooldowns: Record<string, CooldownAnchor> = {};
  for (const c of s.characters) {
    const anchor = anchorCooldown(undefined, c.cooldown, clock.local, false);
    if (anchor) cooldowns[c.name] = anchor;
  }
  return {
    account: s.account,
    characters: s.characters,
    planner: s.planner,
    health: s.health,
    control: s.control,
    bot: s.bot,
    economy: s.economy,
    history: s.history,
    // O histórico tem `seq` com buracos; só o conteúdo importa.
    // PERF: o anel do bot pode trazer até 20 mil eventos; filtrar de trás para frente e parar no
    // teto evitaria percorrer o excesso, mas isto só roda ao conectar ou num resync.
    activity: retain(s.recent_events.filter(isActivity), clock),
    feed: s.recent_events.filter(isFeedEvent).slice(-FEED_CAP),
    cooldowns,
    awaitingCooldown: {},
    stepTile: {},
    decisions: {},
    seq: s.seq,
  };
}

// Só estende históricos que a tela pediu: os outros personagens não acumulam nada.
function updateDecisions(d: BotData, name: string, next: (list: BotData["decisions"][string]) => BotData["decisions"][string]): BotData {
  const list = d.decisions[name];
  return list ? { ...d, decisions: { ...d.decisions, [name]: next(list) } } : d;
}

// PERF: busca linear e cópia do array; com 5 personagens um mapa não ganha nada.
function replaceCharacter(d: BotData, next: CharacterView): BotData["characters"] {
  return d.characters.map((c) => (c.name === next.name ? next : c));
}

// Mesma referência quando a chave não está lá, para não redesenhar à toa.
function without<T>(map: Record<string, T>, key: string): Record<string, T> {
  if (!(key in map)) return map;
  const copy = { ...map };
  delete copy[key];
  return copy;
}

function updateCharacter(d: BotData, next: CharacterView, clock: Clock): BotData {
  if (!d.characters.some((c) => c.name === next.name)) return d;
  const prev = d.cooldowns[next.name];
  const anchor = anchorCooldown(prev, next.cooldown, clock.local, true);
  let { cooldowns } = d;
  // Só troca o mapa quando a âncora muda, para não redesenhar os anéis à toa.
  if (anchor !== prev) {
    cooldowns = { ...cooldowns };
    if (anchor) cooldowns[next.name] = anchor;
    else delete cooldowns[next.name];
  }
  let { awaitingCooldown } = d;
  // Contagem nova = a do passo em curso.
  if (anchor && anchor !== prev && awaitingCooldown[next.name]) {
    awaitingCooldown = without(awaitingCooldown, next.name);
  }
  return { ...d, characters: replaceCharacter(d, next), cooldowns, awaitingCooldown };
}

function change(d: BotData, e: Event, clock: Clock): BotData {
  const p = e.payload;
  switch (p.kind) {
    case "CharacterUpdated":
      return updateCharacter(d, p.character, clock);
    case "AccountUpdated":
      return { ...d, account: p.account };
    case "PlanUpdated":
      return { ...d, planner: p.planner };
    case "HealthUpdated":
      return { ...d, health: p.health };
    case "ControlChanged":
      return { ...d, control: p.control };
    case "BotChanged":
      return { ...d, bot: p.bot };
    case "EconomyUpdated":
      return { ...d, economy: p.economy };
    case "HistoryChanged":
      return { ...d, history: p.status };
    case "StepStarted": {
      // O bot não manda `CharacterUpdated` ao começar um passo: o passo atual vem daqui.
      const c = d.characters.find((c) => c.name === p.character);
      if (!c) return d;
      return {
        ...d,
        characters: replaceCharacter(d, { ...c, step: p.step }),
        awaitingCooldown: { ...d.awaitingCooldown, [c.name]: true },
        stepTile: c.tile ? { ...d.stepTile, [c.name]: c.tile } : without(d.stepTile, c.name),
      };
    }
    case "StepFinished":
    case "AchievementEarned":
    case "Log":
      return d;
    case "DecisionMade":
      return updateDecisions(d, p.character, (list) => appendDecision(list, p.decision));
    case "DecisionFinished":
      return updateDecisions(d, p.character, (list) => finishDecision(list, p.id, p.outcome));
  }
}

export function applyEvent(d: BotData, e: Event, clock: Clock): BotData {
  // PERF: um objeto novo por evento, até para `Log` (o `seq` avança). Os campos que não mudam
  // mantêm a referência, então seletores por campo não redesenham.
  const next = { ...change(d, e, clock), seq: e.seq };
  if (isActivity(e)) next.activity = retain([...d.activity, e], clock);
  if (isFeedEvent(e)) {
    // PERF: mantém imutabilidade nos seletores do Zustand sem cópia dupla ao atingir `FEED_CAP`.
    if (d.feed.length >= FEED_CAP) {
      const trimmed = d.feed.slice(-(FEED_CAP - 1));
      trimmed.push(e);
      next.feed = trimmed;
    } else {
      next.feed = [...d.feed, e];
    }
  }
  return next;
}
