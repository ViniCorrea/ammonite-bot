import type { BotRunState } from "@/protocol/BotRunState";
// O que a tela Fleet diz sobre cada personagem e a frota. Funções puras sobre as views do bot.
import { translateBot } from "@/i18n/bot";
import { messages } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { CharacterView } from "@/protocol/CharacterView";
import { duration, humanize, integer, unblockHeadline } from "./format";

export type Tone = "good" | "neutral" | "warning" | "serious" | "critical";

/**
 * Texto e tom do estado do supervisor. `botNow` é o relógio do bot (local + diferença medida):
 * `next_restart_at` vem dele, e o relógio local pode estar minutos fora.
 */
export function characterStatus(
  c: CharacterView,
  botNow: number,
  lang: Language = "en",
  bot: BotRunState = "running",
): { label: string; tone: Tone } {
  const st = messages(lang).fleet.status;
  // Frota parada: o que o supervisor disse por último já não vale.
  if (bot === "stopped") return { label: st.botStopped, tone: "neutral" };
  const s = c.supervisor;
  if (s.reason === "not_found") return { label: st.notFound, tone: "critical" };
  switch (s.state) {
    case "running":
      return c.loaded ? { label: st.running, tone: "good" } : { label: st.starting, tone: "neutral" };
    case "paused":
      return { label: st.paused, tone: "neutral" };
    case "finished":
      return { label: st.finished, tone: "neutral" };
    case "given_up":
      return { label: st.stopped, tone: "critical" };
    case "sleeping": {
      const wake = s.next_restart_at === null ? NaN : Date.parse(s.next_restart_at);
      // Sem prazo legível, só o motivo; prazo vencido (o bot ainda não reiniciou) é "agora".
      const left = Number.isNaN(wake) ? null : Math.ceil((wake - botNow) / 1000);
      if (left !== null && left <= 0) {
        return { label: st.restartingNow, tone: s.reason === "restart_cap" ? "serious" : s.reason === "failure" ? "warning" : "neutral" };
      }
      const inTime = left === null ? "" : duration(left, lang);
      switch (s.reason) {
        case "failure":
          return { label: inTime ? st.restartingIn(inTime) : st.restarting, tone: "warning" };
        case "restart_cap":
          return { label: inTime ? st.tooManyRestartsIn(inTime) : st.tooManyRestarts, tone: "serious" };
        default:
          return { label: inTime ? st.idleIn(inTime) : st.idle, tone: "neutral" };
      }
    }
  }
}

export type GoalSummary = {
  headline: string;
  sub: string | null;
  /** 0 a 1; `null` quando não há medida honesta (pré-requisito, total zero, sem objetivo). */
  progress: number | null;
  progressLabel: string | null;
  eta: string;
};

export function goalSummary(c: CharacterView, lang: Language = "en"): GoalSummary {
  const gt = messages(lang).fleet.goal;
  const g = c.goal;
  if (!g) return { headline: gt.noGoal, sub: null, progress: null, progressLabel: null, eta: gt.noEstimate };
  const eta = g.eta_seconds !== null && Number.isFinite(g.eta_seconds) ? `~${duration(g.eta_seconds, lang)}` : gt.noEstimate;
  const achievement = humanize(g.achievement);
  if (g.prerequisite !== null) {
    // O progresso do objetivo não anda enquanto o pré-requisito não sai: mostrar 0 % enganaria.
    return {
      headline: unblockHeadline(g.prerequisite, c.name, lang),
      sub: gt.unblocks(achievement),
      progress: null,
      progressLabel: null,
      eta,
    };
  }
  const measurable = g.total > 0 && Number.isFinite(g.done);
  return {
    headline: translateBot(g.work, lang),
    sub: achievement,
    progress: measurable ? Math.min(1, Math.max(0, g.done / g.total)) : null,
    progressLabel: measurable ? `${integer(g.done, lang)} / ${integer(g.total, lang)}` : null,
    eta,
  };
}

export type FleetHealth = { running: number; waiting: number; paused: number; restarting: number; stopped: number; restartsLastHour: number };

/** "Finished" e "not found" contam como parados: nenhum dos dois volta sozinho. */
export function fleetHealth(cs: CharacterView[]): FleetHealth {
  const h: FleetHealth = { running: 0, waiting: 0, paused: 0, restarting: 0, stopped: 0, restartsLastHour: 0 };
  for (const { supervisor: s } of cs) {
    h.restartsLastHour += Number.isFinite(s.restarts_last_hour) ? s.restarts_last_hour : 0;
    if (s.reason === "not_found" || s.state === "given_up" || s.state === "finished") h.stopped++;
    else if (s.state === "running") h.running++;
    else if (s.state === "paused") h.paused++;
    else if (s.reason === "failure" || s.reason === "restart_cap") h.restarting++;
    else h.waiting++;
  }
  return h;
}

/** Ouro dos personagens carregados mais o banco; `null` antes de qualquer um carregar. */
export function totalGold(cs: CharacterView[], bankGold: number): number | null {
  const loaded = cs.filter((c) => c.loaded);
  if (loaded.length === 0) return null;
  return loaded.reduce((sum, c) => sum + c.gold, Number.isFinite(bankGold) ? bankGold : 0);
}

/** HP baixo chama atenção: abaixo de 60 % avisa, abaixo de 30 % é crítico. */
export function hpTone(hp: number, max: number): Tone {
  const ratio = max > 0 ? hp / max : 0;
  return ratio < 0.3 ? "critical" : ratio < 0.6 ? "warning" : "good";
}

/** Gasto do dia contra o teto: sem teto é neutro; 80 % já avisa; no teto ou acima, crítico. */
export function spendTone(spent: number, cap: number): Tone {
  if (!(cap > 0)) return "neutral";
  const ratio = spent / cap;
  if (ratio >= 1) return "critical";
  if (ratio >= 0.8) return "warning";
  return "good";
}
