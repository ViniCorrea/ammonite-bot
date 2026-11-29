import { useSyncExternalStore } from "react";
import { useSettings, type ReducedMotion } from "@/state/settings";

const QUERY = "(prefers-reduced-motion: reduce)";

function subscribe(onChange: () => void) {
  const mq = window.matchMedia(QUERY);
  mq.addEventListener("change", onChange);
  return () => mq.removeEventListener("change", onChange);
}
const systemPrefers = () => window.matchMedia(QUERY).matches;

/** `true` quando a interface deve trocar animações por mudanças instantâneas. */
export function useReducedMotionPref(): boolean {
  const pref = useSettings((s) => s.reducedMotion);
  const system = useSyncExternalStore(subscribe, systemPrefers);
  return pref === "on" || (pref === "system" && system);
}

/** O mesmo ajuste no vocabulário do `MotionConfig`. */
export const motionConfigValue = (pref: ReducedMotion): "user" | "always" | "never" =>
  pref === "on" ? "always" : pref === "off" ? "never" : "user";
