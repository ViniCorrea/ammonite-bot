import { useCallback, useSyncExternalStore } from "react";
import type { CooldownAnchor } from "@/state/types";

/**
 * `true` enquanto a contagem do passo ATUAL está correndo. `awaiting`: o passo começou e a contagem
 * dele ainda não chegou (a anterior não conta).
 */
// PERF: um `setTimeout` até o fim da contagem (rearmado só se disparar cedo); nada de relógio batendo por quadro.
export function useCountdownRunning(anchor: CooldownAnchor | undefined, awaiting: boolean): boolean {
  const endsAt = anchor && !awaiting ? anchor.endsAt : undefined;
  const subscribe = useCallback(
    (onChange: () => void) => {
      if (endsAt === undefined) return () => {};
      if (endsAt <= Date.now()) return () => {};
      let timer: ReturnType<typeof setTimeout>;
      // O timer segue o relógio monotônico e pode disparar antes de `Date.now()` chegar ao fim
      // (ou o relógio ser acertado): sem rearmar, a cena ficaria animando para sempre.
      const arm = () => {
        const left = endsAt - Date.now();
        if (left > 0) timer = setTimeout(arm, left);
        else onChange();
      };
      timer = setTimeout(arm, endsAt - Date.now());
      return () => clearTimeout(timer);
    },
    [endsAt],
  );
  return useSyncExternalStore(subscribe, () => endsAt !== undefined && endsAt > Date.now());
}
