// Histórico de decisões de um personagem (`GET /api/decisions`). Fica fora do snapshot: só quem
// abre a tela de Decisões paga por ele.
import type { DecisionView } from "@/protocol/DecisionView";
import type { Profile } from "./profiles";

export const DECISIONS_TIMEOUT_MS = 10_000;

export async function fetchDecisions(profile: Profile, character: string, fetchImpl?: typeof fetch): Promise<DecisionView[]> {
  const headers: Record<string, string> = {};
  if (profile.token !== "") headers.Authorization = `Bearer ${profile.token}`;
  // Embrulhado: `fetch` solto, chamado sem `this` = window, lança "Illegal invocation".
  const call = fetchImpl ?? globalThis.fetch.bind(globalThis);
  const res = await call(`${profile.url}/api/decisions?character=${encodeURIComponent(character)}`, {
    headers,
    cache: "no-store",
    signal: AbortSignal.timeout(DECISIONS_TIMEOUT_MS),
  });
  if (res.status !== 200) throw new Error(`HTTP ${res.status}`);
  const body: unknown = await res.json();
  if (!Array.isArray(body)) throw new Error("resposta estranha");
  return body as DecisionView[];
}

type Fetcher = (profile: Profile, character: string) => Promise<DecisionView[]>;
let override: Fetcher | null = null;

/** O modo demo e os testes trocam a origem do histórico; `null` volta ao HTTP. */
export const setDecisionsFetcher = (fetcher: Fetcher | null) => {
  override = fetcher;
};
export const decisionsFetcher = (): Fetcher => override ?? fetchDecisions;
