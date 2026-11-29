import { useEffect, useState } from "react";

/**
 * `Date.now()` que se atualiza a cada `everyMs`, para contagens regressivas e tempo no ar.
 * `enabled = false` para o relógio; ao religar, o valor é renovado na hora (senão ficaria o
 * da última batida, possivelmente de muito tempo atrás).
 */
// PERF: cada componente que usa isto tem o seu intervalo e re-renderiza a cada batida. São
// poucos (barra de status, aviso) e de 1 s para cima; um relógio compartilhado só valeria com
// dezenas de assinantes.
export function useNow(everyMs: number, enabled = true): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!enabled) return;
    const tick = () => setNow(Date.now());
    // Já no próximo ciclo, não só depois de um intervalo inteiro.
    const first = setTimeout(tick, 0);
    const t = setInterval(tick, everyMs);
    return () => {
      clearTimeout(first);
      clearInterval(t);
    };
  }, [everyMs, enabled]);
  return now;
}
