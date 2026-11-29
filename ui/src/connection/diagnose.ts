import { tokenQuery, type Profile } from "./profiles";

export type Diagnosis = "unreachable" | "origin_refused" | "unauthorized" | "ws_refused";

const TIMEOUT_MS = 5000;

/**
 * Por que o WebSocket fechou antes do `Hello`. O navegador não expõe o status do handshake,
 * então refazemos o caminho com `fetch`:
 * 1. `/api/health` legível → bot no ar e esta origem aceita. A sonda em `/api/ws` sem
 *    upgrade responde 401 se o token estiver errado (o servidor checa o token antes de
 *    recusar o upgrade); qualquer outra resposta → o bot recusou a sessão (ex.: 8 abertas).
 * 2. `/api/health` ilegível → `no-cors`: a resposta é opaca, mas só resolver já prova que
 *    algo respondeu; a origem é que foi recusada (o guarda dá 403 sem cabeçalho CORS).
 * 3. Nem isso → inalcançável.
 */
export async function diagnose(p: Profile, fetchImpl: typeof fetch): Promise<Diagnosis> {
  const health = `${p.url}/api/health`;
  // Sinal novo por requisição: `AbortSignal.timeout` conta do momento em que é criado.
  const signal = () => AbortSignal.timeout(TIMEOUT_MS);
  // Qualquer status legível conta: o 403 do guarda vem sem CORS e o `fetch` rejeita.
  const healthy = await fetchImpl(health, { signal: signal(), cache: "no-store" }).then(
    () => true,
    () => false,
  );
  if (healthy) {
    try {
      const probe = await fetchImpl(`${p.url}/api/ws${tokenQuery(p.token)}`, { signal: signal(), cache: "no-store" });
      return probe.status === 401 ? "unauthorized" : "ws_refused";
    } catch {
      return "ws_refused";
    }
  }
  try {
    await fetchImpl(health, { mode: "no-cors", signal: signal(), cache: "no-store" });
    return "origin_refused";
  } catch {
    return "unreachable";
  }
}
