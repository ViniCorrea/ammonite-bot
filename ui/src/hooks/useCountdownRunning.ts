import { useCallback, useSyncExternalStore } from "react";
import type { CooldownAnchor } from "@/state/types";

/**
 * `true` enquanto a contagem do passo ATUAL está correndo. `awaiting`: o passo começou e a contagem
 * dele ainda não chegou (a anterior não conta).
 */
// PERF: um único `setTimeout` até o fim da contagem; nada de relógio batendo por quadro.
export function useCountdownRunning(anchor: CooldownAnchor | undefined, awaiting: boolean): boolean {
  const endsAt = anchor && !awaiting ? anchor.endsAt : undefined;
  const subscribe = useCallback(
    (onChange: () => void) => {
      if (endsAt === undefined) return () => {};
      const left = endsAt - Date.now();
      if (left <= 0) return () => {};
      const timer = setTimeout(onChange, left);
      return () => clearTimeout(timer);
    },
    [endsAt],
  );
  return useSyncExternalStore(subscribe, () => endsAt !== undefined && endsAt > Date.now());
}
