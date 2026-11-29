// Barra de progresso de um objetivo. Sem medida honesta ela não inventa 0 %: vira uma faixa
// listrada ("em andamento, sem número") ou some.
import { motion } from "motion/react";
import { cn } from "@/lib/utils";

const SPRING = { type: "spring", stiffness: 170, damping: 26, mass: 0.9 } as const;

export function ProgressBar({
  value,
  indeterminate = false,
  label,
  className,
}: {
  /** 0 a 1, ou `null` sem medida. */
  value: number | null;
  /** Com `value` nulo: listrado em vez de vazio. */
  indeterminate?: boolean;
  label: string;
  className?: string;
}) {
  if (value === null && !indeterminate) return <div aria-hidden className={cn("h-1.5", className)} />;
  const pct = value === null ? 0 : Math.min(100, Math.max(0, value * 100));
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={value === null ? undefined : 0}
      aria-valuemax={value === null ? undefined : 100}
      aria-valuenow={value === null ? undefined : Math.round(pct)}
      className={cn("relative h-1.5 overflow-hidden rounded-full bg-accent-track", className)}
    >
      {value === null ? (
        <div className="progress-hatch absolute inset-0 opacity-70" />
      ) : (
        <motion.div
          className="absolute inset-y-0 left-0 rounded-full bg-primary shadow-[0_0_10px_color-mix(in_oklch,var(--primary)_45%,transparent)]"
          initial={false}
          animate={{ width: `${pct}%` }}
          transition={SPRING}
        />
      )}
    </div>
  );
}
