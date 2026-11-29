// Anel de cooldown. O traço e o texto vivem em valores do Motion atualizados a cada quadro:
// nenhum estado do React muda por quadro, então o cartão em volta não redesenha.
import { motion, useAnimationFrame, useMotionValue, useTransform } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { useI18n, type Language } from "@/i18n";
import { remaining } from "@/lib/time";
import type { CooldownAnchor } from "@/state/types";

const DASH = "—";

/** "12s" / "12 s" até um minuto; depois "2:05". Arredonda para cima: "0s" seria "ready"/"pronto". */
function cooldownLabel(ms: number, ready: string, lang: Language): string {
  if (ms <= 0) return ready;
  const s = Math.ceil(ms / 1000);
  if (s < 60) return lang === "pt-BR" ? `${s} s` : `${s}s`;
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function frame(anchor: CooldownAnchor | undefined, frozen: boolean, now: number, ready: string, lang: Language) {
  if (frozen) return { fraction: 0, label: DASH };
  const r = remaining(anchor, now);
  return { fraction: r.fraction, label: cooldownLabel(r.ms, ready, lang) };
}

export function CooldownRing({ anchor, frozen, size }: { anchor?: CooldownAnchor; frozen: boolean; size: number }) {
  const reduced = useReducedMotionPref();
  const { lang, t } = useI18n();
  const ready = t.fleet.cooldownReady;
  // O primeiro quadro já sai certo do render; os seguintes vêm do laço abaixo. Só a montagem
  // usa este valor (o `useMotionValue` ignora o inicial depois), daí o inicializador preguiçoso.
  const [first] = useState(() => frame(anchor, frozen, Date.now(), ready, lang));
  const fraction = useMotionValue(first.fraction);
  const label = useMotionValue(first.label);
  const lastTick = useRef(0);
  // Com o traço em zero a ponta arredondada ainda desenharia um ponto; some de vez.
  const arcOpacity = useTransform(fraction, (f) => (f > 0 ? 1 : 0));
  // Dígito na frente significa contagem ativa; "ready"/"pronto"/"—" ficam discretos.
  const color = useTransform(label, (l) => (/^\d/.test(l) ? "var(--foreground)" : "var(--muted-foreground)"));

  // Troca de idioma, congelamento ou nova âncora atualizam na hora (mesmo com movimento reduzido).
  useEffect(() => {
    const f = frame(anchor, frozen, Date.now(), ready, lang);
    fraction.set(f.fraction);
    label.set(f.label);
  }, [anchor, frozen, ready, lang, fraction, label]);

  // PERF: um callback por anel por quadro (60 Hz × 5 anéis), só aritmética e dois `set` que o
  // Motion ignora quando o valor não muda. Parar o laço com o anel vazio pouparia isso, mas
  // exigiria religar quando chega uma âncora nova; o custo é desprezível.
  useAnimationFrame((time) => {
    // Movimento reduzido: o anel anda de segundo em segundo, sem deslizar.
    if (reduced && time - lastTick.current < 1000) return;
    lastTick.current = time;
    const f = frame(anchor, frozen, Date.now(), ready, lang);
    fraction.set(f.fraction);
    label.set(f.label);
  });

  const stroke = Math.max(2.5, size / 13);
  const r = (size - stroke) / 2;

  return (
    <div className="relative grid shrink-0 place-items-center" style={{ width: size, height: size }}>
      <svg aria-hidden width={size} height={size} viewBox={`0 0 ${size} ${size}`} className="absolute inset-0 -rotate-90">
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" strokeWidth={stroke} className="stroke-white/[0.07]" />
        {!frozen && (
          <motion.circle
            cx={size / 2}
            cy={size / 2}
            r={r}
            fill="none"
            strokeWidth={stroke}
            strokeLinecap="round"
            className="stroke-primary"
            // `pathLength` do Motion normaliza o traço: 1 é a volta inteira, sem calcular a circunferência.
            style={{ pathLength: fraction, opacity: arcOpacity }}
          />
        )}
      </svg>
      <motion.span style={{ color }} className="relative text-[10px] leading-none font-medium tracking-[-0.01em] tabular-nums">
        {label}
      </motion.span>
    </div>
  );
}
