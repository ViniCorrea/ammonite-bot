// Número que desliza até o valor novo em vez de trocar de repente. O texto vem de um valor do
// Motion: a interpolação não redesenha o React a cada quadro.
import { animate, motion, useMotionValue, useTransform } from "motion/react";
import { useEffect } from "react";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";

/** `format` precisa ser estável (função de módulo): trocar de função refaz a transformação. */
export function AnimatedNumber({ value, format, className }: { value: number; format(n: number): string; className?: string }) {
  const reduced = useReducedMotionPref();
  // Começa no valor final: a primeira aparição não conta de zero (seria um número falso).
  const mv = useMotionValue(value);
  const text = useTransform(mv, format);

  useEffect(() => {
    if (reduced) {
      mv.jump(value);
      return;
    }
    const controls = animate(mv, value, { duration: 0.7, ease: [0.2, 0, 0, 1] });
    return () => controls.stop();
  }, [mv, value, reduced]);

  return <motion.span className={className}>{text}</motion.span>;
}
