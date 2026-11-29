import { useEffect, useState } from "react";

/**
 * `Date.now()` que se atualiza a cada `everyMs`, para contagens regressivas e tempo no ar.
 * `enabled = false` para o relógio (nada na tela depende dele); o valor fica o da última batida.
 */
// PERF: cada componente que usa isto tem o seu intervalo e re-renderiza a cada batida. São
// poucos (barra de status, aviso) e de 1 s para cima; um relógio compartilhado só valeria com
// dezenas de assinantes.
export function useNow(everyMs: number, enabled = true): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!enabled) return;
    const t = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(t);
  }, [everyMs, enabled]);
  return now;
}
