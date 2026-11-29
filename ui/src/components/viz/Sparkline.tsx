// Mini gráfico de tendência: linha discreta (contexto, não destaque) e o ponto atual em acento.
// Menos de duas amostras não formam tendência: não desenha nada.
import { motion } from "motion/react";
import { useId } from "react";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";

export function Sparkline({ values, width = 96, height = 30 }: { values: number[]; width?: number; height?: number }) {
  const gradient = useId();
  // Movimento reduzido: nasce desenhado (o `pathLength` não é transformação, o MotionConfig não o corta).
  const reduced = useReducedMotionPref();
  const clean = values.filter(Number.isFinite);
  if (clean.length < 2) return null;

  const pad = 3.5; // espaço para o ponto final e o halo não serem cortados
  const min = Math.min(...clean);
  const max = Math.max(...clean);
  // Série plana fica no meio, não colada no fundo.
  const span = max - min || 1;
  const y = (v: number) => (max === min ? height / 2 : pad + (1 - (v - min) / span) * (height - pad * 2));
  const x = (i: number) => pad + (i / (clean.length - 1)) * (width - pad * 2);
  // PERF: refaz o caminho a cada render; são poucas amostras e o bloco só muda a cada plano.
  const points = clean.map((v, i) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`);
  const line = `M${points.join("L")}`;
  const area = `${line}L${x(clean.length - 1).toFixed(1)},${height}L${x(0).toFixed(1)},${height}Z`;
  const endX = x(clean.length - 1);
  const endY = y(clean[clean.length - 1]);

  return (
    <svg aria-hidden width={width} height={height} viewBox={`0 0 ${width} ${height}`} className="shrink-0 overflow-visible">
      <defs>
        <linearGradient id={gradient} x1="0" x2="0" y1="0" y2="1">
          <stop offset="0%" stopColor="var(--primary)" stopOpacity={0.16} />
          <stop offset="100%" stopColor="var(--primary)" stopOpacity={0} />
        </linearGradient>
      </defs>
      <motion.path
        d={area}
        fill={`url(#${gradient})`}
        initial={reduced ? false : { opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={{ duration: 0.6, delay: 0.35 }}
      />
      <motion.path
        d={line}
        fill="none"
        strokeWidth={1.5}
        strokeLinejoin="round"
        strokeLinecap="round"
        className="stroke-muted-foreground/55"
        initial={reduced ? false : { pathLength: 0 }}
        animate={{ pathLength: 1 }}
        transition={{ duration: 0.7, ease: [0.2, 0, 0, 1] }}
      />
      {/* O Motion centra a escala no próprio grupo (transform-box do SVG), ou seja, no ponto. */}
      <motion.g initial={reduced ? false : { scale: 0, opacity: 0 }} animate={{ scale: 1, opacity: 1 }} transition={{ delay: 0.6, type: "spring", stiffness: 400, damping: 22 }}>
        <circle cx={endX} cy={endY} r={3.5} className="fill-primary/25" />
        <circle cx={endX} cy={endY} r={2} className="fill-primary" />
      </motion.g>
    </svg>
  );
}
