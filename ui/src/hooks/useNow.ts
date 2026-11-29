import { useEffect, useLayoutEffect, useState } from "react";

/**
 * `Date.now()` que se atualiza a cada `everyMs`, para contagens regressivas e tempo no ar.
 * `enabled = false` para o relógio; ao religar, o valor é renovado antes da pintura (senão o
 * primeiro quadro mostraria a hora da última batida, possivelmente de muito tempo atrás).
 */
// PERF: cada componente que usa isto tem o seu intervalo e re-renderiza a cada batida. São
// poucos (barra de status, aviso, cartões com contagem) e de 1 s para cima; um relógio
// compartilhado só valeria com dezenas de assinantes.
export function useNow(everyMs: number, enabled = true): number {
  const [now, setNow] = useState(() => Date.now());
  // Layout effect: o render com a hora velha nunca chega à tela, o React refaz antes de pintar.
  // PERF: custa um render síncrono extra ao religar, só nessa transição.
  useLayoutEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- ler o relógio externo ao religar é o objetivo; antes da pintura de propósito
    if (enabled) setNow(Date.now());
  }, [enabled]);
  useEffect(() => {
    if (!enabled) return;
    const t = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(t);
  }, [everyMs, enabled]);
  return now;
}
