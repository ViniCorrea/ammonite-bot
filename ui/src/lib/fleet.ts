// O que a tela Fleet diz sobre cada personagem e a frota. Funções puras sobre as views do bot.
import type { CharacterView } from "@/protocol/CharacterView";
import { duration, humanize, integer, readable, unblockHeadline } from "./format";

export type Tone = "good" | "neutral" | "warning" | "serious" | "critical";

/**
 * Texto e tom do estado do supervisor. `botNow` é o relógio do bot (local + diferença medida):
 * `next_restart_at` vem dele, e o relógio local pode estar minutos fora.
 */
export function characterStatus(c: CharacterView, botNow: number): { label: string; tone: Tone } {
  const s = c.supervisor;
  if (s.reason === "not_found") return { label: "Character not found", tone: "critical" };
  switch (s.state) {
    case "running":
      return c.loaded ? { label: "Running", tone: "good" } : { label: "Starting…", tone: "neutral" };
    case "finished":
      return { label: "Finished", tone: "neutral" };
    case "given_up":
      return { label: "Stopped", tone: "critical" };
    case "sleeping": {
      const wake = s.next_restart_at === null ? NaN : Date.parse(s.next_restart_at);
      // Sem prazo legível, só o motivo; prazo vencido (o bot ainda não reiniciou) é "agora".
      const left = Number.isNaN(wake) ? null : Math.ceil((wake - botNow) / 1000);
      if (left !== null && left <= 0) {
        return { label: "Restarting now", tone: s.reason === "restart_cap" ? "serious" : s.reason === "failure" ? "warning" : "neutral" };
      }
      const inTime = left === null ? "" : duration(left);
      switch (s.reason) {
        case "failure":
          return { label: inTime ? `Restarting in ${inTime}` : "Restarting", tone: "warning" };
        case "restart_cap":
          return { label: inTime ? `Too many restarts · back in ${inTime}` : "Too many restarts", tone: "serious" };
        default:
          return { label: inTime ? `Idle · back in ${inTime}` : "Idle", tone: "neutral" };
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

const NO_ESTIMATE = "no estimate";

export function goalSummary(c: CharacterView): GoalSummary {
  const g = c.goal;
  if (!g) return { headline: "No goal assigned", sub: null, progress: null, progressLabel: null, eta: NO_ESTIMATE };
  const eta = g.eta_seconds !== null && Number.isFinite(g.eta_seconds) ? `~${duration(g.eta_seconds)}` : NO_ESTIMATE;
  const achievement = humanize(g.achievement);
  if (g.prerequisite !== null) {
    // O progresso do objetivo não anda enquanto o pré-requisito não sai: mostrar 0 % enganaria.
    return { headline: unblockHeadline(g.prerequisite, c.name), sub: `unblocks ${achievement}`, progress: null, progressLabel: null, eta };
  }
  const measurable = g.total > 0 && Number.isFinite(g.done);
  return {
    headline: readable(g.work),
    sub: achievement,
    progress: measurable ? Math.min(1, Math.max(0, g.done / g.total)) : null,
    progressLabel: measurable ? `${integer(g.done)} / ${integer(g.total)}` : null,
    eta,
  };
}

export type FleetHealth = { running: number; waiting: number; restarting: number; stopped: number; restartsLastHour: number };

/** "Finished" e "not found" contam como parados: nenhum dos dois volta sozinho. */
export function fleetHealth(cs: CharacterView[]): FleetHealth {
  const h: FleetHealth = { running: 0, waiting: 0, restarting: 0, stopped: 0, restartsLastHour: 0 };
  for (const { supervisor: s } of cs) {
    h.restartsLastHour += Number.isFinite(s.restarts_last_hour) ? s.restarts_last_hour : 0;
    if (s.reason === "not_found" || s.state === "given_up" || s.state === "finished") h.stopped++;
    else if (s.state === "running") h.running++;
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

/** Gasto do dia contra o teto: sem teto é neutro; 80 % já avisa; no teto ou acima, crítico. */
export function spendTone(spent: number, cap: number): Tone {
  if (!(cap > 0)) return "neutral";
  const ratio = spent / cap;
  if (ratio >= 1) return "critical";
  if (ratio >= 0.8) return "warning";
  return "good";
}
