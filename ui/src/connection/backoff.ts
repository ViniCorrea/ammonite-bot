const BASE_MS = 1000;
const CAP_MS = 30_000;
const JITTER = 0.2;

/**
 * Espera antes da tentativa `attempt` (0 = primeira): 1 s · 2^attempt, teto de 30 s, ±20 %.
 * O sorteio evita que várias abas (ou a UI e o ui_watch) batam no bot no mesmo instante.
 */
export function backoffMs(attempt: number, random: () => number): number {
  // `Math.min` antes da potência: com o teto, expoentes grandes não importam (2^1024 = Infinity).
  const base = Math.min(CAP_MS, BASE_MS * 2 ** Math.min(Math.max(attempt, 0), 15));
  return Math.round(base * (1 - JITTER + 2 * JITTER * random()));
}
