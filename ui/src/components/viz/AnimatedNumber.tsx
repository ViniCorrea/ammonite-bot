// Número que desliza até o valor novo em vez de trocar de repente. O texto vem de um valor do
// Motion: a interpolação não redesenha o React a cada quadro.
import { animate, motion, useMotionValue } from "motion/react";
import { useEffect } from "react";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";

/** `format` deve ser estável por idioma: quando muda (troca de idioma), o texto atualiza na hora. */
export function AnimatedNumber({ value, format, className }: { value: number; format(n: number): string; className?: string }) {
  const reduced = useReducedMotionPref();
  // Começa no valor final: a primeira aparição não conta de zero (seria um número falso).
  const mv = useMotionValue(value);
  const text = useMotionValue(format(value));

  // Atualiza o texto ao mudar o idioma e a cada passo da animação sem redesenhar o React.
  useEffect(() => {
    text.set(format(mv.get()));
    return mv.on("change", (v) => text.set(format(v)));
  }, [mv, text, format]);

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
