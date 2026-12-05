// Histórico do bot (`GET /api/history`). Fica fora do snapshot: só quem abre a aba paga por ele.
import type { HistoryView } from "@/protocol/HistoryView";
import type { Profile } from "./profiles";

export const HISTORY_TIMEOUT_MS = 10_000;

export type HistoryRange = "24h" | "7d" | "season";
export type HistoryQuery = {
  range: HistoryRange;
  character: string | null;
  /** Minutos a leste de UTC: alinha os dias e as horas do lado do bot. */
  tz: number;
};

export async function fetchHistory(profile: Profile, q: HistoryQuery, fetchImpl?: typeof fetch): Promise<HistoryView> {
  const headers: Record<string, string> = {};
  if (profile.token !== "") headers.Authorization = `Bearer ${profile.token}`;
  const character = q.character === null ? "" : `&character=${encodeURIComponent(q.character)}`;
  // Embrulhado: `fetch` solto, chamado sem `this` = window, lança "Illegal invocation".
  const call = fetchImpl ?? globalThis.fetch.bind(globalThis);
  const res = await call(`${profile.url}/api/history?range=${q.range}&tz=${q.tz}${character}`, {
    headers,
    cache: "no-store",
    signal: AbortSignal.timeout(HISTORY_TIMEOUT_MS),
  });
  if (res.status !== 200) throw new Error(`HTTP ${res.status}`);
  const body: unknown = await res.json();
  if (typeof body !== "object" || body === null || !("xp" in body)) throw new Error("resposta estranha");
  return body as HistoryView;
}

type Fetcher = (profile: Profile, q: HistoryQuery) => Promise<HistoryView>;
let override: Fetcher | null = null;

/** O modo demo e os testes trocam a origem do histórico; `null` volta ao HTTP. */
export const setHistoryFetcher = (fetcher: Fetcher | null) => {
  override = fetcher;
};
export const historyFetcher = (): Fetcher => override ?? fetchHistory;
