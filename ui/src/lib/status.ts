// Textos e números da barra de status e dos avisos de conexão. Funções puras.
import { messages } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { RateView } from "@/protocol/RateView";
import type { ConnState, FailReason } from "@/state/types";

/** Menor sobra horária entre os baldes de rate limit, de 0 a 100; `null` sem balde utilizável. */
// PERF: chamada a cada render da barra de status; são dois baldes, nem vale memoizar.
export function rateLeftPct(rate: RateView[]): number | null {
  let least: number | null = null;
  for (const { used, limit } of rate) {
    // Limite zero ou ilegível não diz nada sobre a sobra (e dividiria por zero).
    if (!(limit > 0) || !Number.isFinite(used)) continue;
    const left = Math.min(100, Math.max(0, (1 - used / limit) * 100));
    least = least === null ? left : Math.min(least, left);
  }
  return least;
}

/** "<1m" / "<1 min" · "12m" / "12 min" · "3h 12m" / "3 h 12 min" · "2d 2h" / "2 d 2 h". */
export function uptime(ms: number, lang: Language = "en"): string {
  const pt = lang === "pt-BR";
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes < 1) return pt ? "<1 min" : "<1m";
  const hours = Math.floor(minutes / 60);
  if (hours < 1) return pt ? `${minutes} min` : `${minutes}m`;
  const days = Math.floor(hours / 24);
  if (days < 1) return pt ? `${hours} h ${minutes % 60} min` : `${hours}h ${minutes % 60}m`;
  return pt ? `${days} d ${hours % 24} h` : `${days}d ${hours % 24}h`;
}

const pad = (n: number) => String(n).padStart(2, "0");

/** Hora local `HH:MM:SS`, sempre 24 h (o `toLocaleTimeString` varia com o sistema). */
export function clockTime(ms: number): string {
  const d = new Date(ms);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function failMessage(reason: FailReason, url: string, lang: Language = "en"): string {
  const f = messages(lang).conn.fail;
  switch (reason) {
    case "unreachable":
      return f.unreachable(url);
    case "origin_refused":
      return f.origin_refused;
    case "unauthorized":
      return f.unauthorized;
    case "ws_refused":
      return f.ws_refused;
    case "lost":
      return f.lost;
    case "timeout":
      return f.timeout;
  }
}

/** "Reconnecting" quando já houve dados ou uma falha antes; "Connecting" só na primeira tentativa. */
export function connLabel(conn: ConnState, hasData: boolean, lang: Language = "en"): string {
  const l = messages(lang).conn.labels;
  switch (conn.phase) {
    case "live":
      return l.connected;
    case "connecting":
      return hasData || conn.reason !== undefined ? l.reconnecting : l.connecting;
    case "down":
      return l.offline;
    case "incompatible":
      return l.incompatible;
  }
}

/** Segundos inteiros até `at`, nunca negativos; `null` sem prazo. */
export function secondsUntil(at: number | undefined, now: number): number | null {
  if (at === undefined || !Number.isFinite(at)) return null;
  return Math.max(0, Math.ceil((at - now) / 1000));
}
