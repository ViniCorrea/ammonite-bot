// Textos e números da barra de status e dos avisos de conexão. Funções puras.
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

/** "<1m" · "12m" · "3h 12m" · "2d 2h". Negativo (relógios diferentes) conta como agora. */
export function uptime(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes < 1) return "<1m";
  const hours = Math.floor(minutes / 60);
  if (hours < 1) return `${minutes}m`;
  const days = Math.floor(hours / 24);
  if (days < 1) return `${hours}h ${minutes % 60}m`;
  return `${days}d ${hours % 24}h`;
}

const pad = (n: number) => String(n).padStart(2, "0");

/** Hora local `HH:MM:SS`, sempre 24 h (o `toLocaleTimeString` varia com o sistema). */
export function clockTime(ms: number): string {
  const d = new Date(ms);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function failMessage(reason: FailReason, url: string): string {
  switch (reason) {
    case "unreachable":
      return `Bot not reachable at ${url}. Is it running with --ui?`;
    case "origin_refused":
      return "The bot refused this page's address. Open the app at http://localhost:5173, or add this address to ARTIFACTSMMO_UI_ORIGINS.";
    case "unauthorized":
      return "Wrong or missing token. Check the connection settings.";
    case "ws_refused":
      return "The bot refused the live connection (too many open sessions?).";
    case "lost":
      return "Connection lost.";
    case "timeout":
      return "The bot stopped answering.";
  }
}

export type ConnLabel = "Connected" | "Reconnecting" | "Connecting" | "Offline" | "Incompatible";

/** "Reconnecting" quando já houve dados ou uma falha antes; "Connecting" só na primeira tentativa. */
export function connLabel(conn: ConnState, hasData: boolean): ConnLabel {
  switch (conn.phase) {
    case "live":
      return "Connected";
    case "connecting":
      return hasData || conn.reason !== undefined ? "Reconnecting" : "Connecting";
    case "down":
      return "Offline";
    case "incompatible":
      return "Incompatible";
  }
}

/** Segundos inteiros até `at`, nunca negativos; `null` sem prazo. */
export function secondsUntil(at: number | undefined, now: number): number | null {
  if (at === undefined || !Number.isFinite(at)) return null;
  return Math.max(0, Math.ceil((at - now) / 1000));
}
