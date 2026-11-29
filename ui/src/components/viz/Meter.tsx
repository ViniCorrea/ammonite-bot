// Medidor fino de consumo contra um teto (gasto do dia). A cor vem do tom; o texto ao lado
// diz o número, então a cor nunca é a única informação.
import { motion } from "motion/react";
import type { Tone } from "@/lib/fleet";
import { cn } from "@/lib/utils";

export const TONE_BG: Record<Tone, string> = {
  good: "bg-status-good",
  neutral: "bg-muted-foreground",
  warning: "bg-status-warning",
  serious: "bg-status-serious",
  critical: "bg-status-critical",
};

export function Meter({ value, max, tone, label, className }: { value: number; max: number; tone: Tone; label: string; className?: string }) {
  // Teto zero ou inválido: não há fração a mostrar (e a divisão daria Infinity).
  const fraction = max > 0 && Number.isFinite(value) ? Math.min(1, Math.max(0, value / max)) : 0;
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={max > 0 ? max : undefined}
      aria-valuenow={Number.isFinite(value) ? value : undefined}
      className={cn("relative h-1 overflow-hidden rounded-full bg-white/[0.07]", className)}
    >
      <motion.div
        className={cn("absolute inset-y-0 left-0 rounded-full", TONE_BG[tone])}
        initial={false}
        animate={{ width: `${fraction * 100}%` }}
        transition={{ type: "spring", stiffness: 170, damping: 26 }}
      />
    </div>
  );
}
