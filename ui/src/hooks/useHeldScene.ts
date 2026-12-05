import { useEffect, useState } from "react";
import type { Scene } from "@/lib/scene";

/** Quanto a ação fica na tela depois de a contagem acabar, antes de virar "esperando". */
export const HOLD_MS = 800;

const acting = (s: Scene) => s.pose !== "waiting" && s.pose !== "frozen";

/**
 * O bot manda a ação seguinte meia ida e volta antes do fim da contagem, e a nova só chega uma ida
 * depois. Sem esta folga o personagem pularia para "esperando" no meio de cada troca.
 */
// PERF: compara as vistas por JSON a cada render do cartão (meia dúzia de strings curtas); comparar
// campo a campo evitaria a alocação, ao custo de repetir a lista de campos.
export function useHeldScene<T extends { scene: Scene }>(next: T): T {
  const [held, setHeld] = useState(next);
  const [released, setReleased] = useState(false);
  const gap = next.scene.pose === "waiting" && acting(held.scene);
  const holding = gap && !released;
  // Ajuste durante o render (não num efeito): a cena velha nunca chega à tela depois da folga.
  if (!holding && JSON.stringify(held) !== JSON.stringify(next)) setHeld(next);
  if (!gap && released) setReleased(false);
  useEffect(() => {
    if (!holding) return;
    const timer = setTimeout(() => setReleased(true), HOLD_MS);
    return () => clearTimeout(timer);
  }, [holding]);
  return holding ? held : next;
}
