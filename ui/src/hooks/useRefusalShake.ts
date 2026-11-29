import { useAnimate } from "motion/react";
import { useState } from "react";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { commandKey, runSteeringCommand, useSteering, type SteeringCommand } from "@/state/steering";

/** Roda um comando e chacoalha o botão (`scope`) se o bot recusar. */
export function useRefusalShake() {
  const reduced = useReducedMotionPref();
  const [scope, animate] = useAnimate<HTMLSpanElement>();
  const [refused, setRefused] = useState(false);
  const run = async (command: SteeringCommand) => {
    // Clique repetido com o mesmo comando em andamento também resolve `false`: não é recusa.
    if (useSteering.getState().pending[commandKey(command)]) return;
    const ok = await runSteeringCommand(command);
    setRefused(!ok);
    // Com movimento reduzido fica parado; o aviso de erro já diz o que houve.
    if (!ok && !reduced && scope.current) void animate(scope.current, { x: [0, -4, 4, -3, 3, 0] }, { duration: 0.3 });
  };
  return { scope, refused, run, tap: reduced ? undefined : { scale: 0.96 } };
}
