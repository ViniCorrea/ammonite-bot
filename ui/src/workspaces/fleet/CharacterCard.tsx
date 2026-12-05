// Cartão de um personagem: quem é, o cooldown, o estado do supervisor, o passo atual e o objetivo.
import { CircleDot, TriangleAlert } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { memo, useLayoutEffect, useState } from "react";
import { SceneStrip } from "@/components/scene/SceneStrip";
import { ContextMenu, ContextMenuTrigger } from "@/components/ui/context-menu";
import { CooldownRing } from "@/components/viz/CooldownRing";
import { Meter } from "@/components/viz/Meter";
import { ProgressBar } from "@/components/viz/ProgressBar";
import { useCountdownRunning } from "@/hooks/useCountdownRunning";
import { useHeldScene } from "@/hooks/useHeldScene";
import { useNow } from "@/hooks/useNow";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { translateBot, translateRole, useI18n } from "@/i18n";
import { characterStatus, goalSummary, hpTone, spendTone, type Tone } from "@/lib/fleet";
import { integer } from "@/lib/format";
import { sceneFor } from "@/lib/scene";
import { STEP_COLOR, STEP_ICON } from "@/lib/stepIcons";
import { remaining } from "@/lib/time";
import { cn } from "@/lib/utils";
import type { CharacterView } from "@/protocol/CharacterView";
import { useBot } from "@/state/store";
import type { CooldownAnchor } from "@/state/types";
import { CardMenu } from "./CardMenu";

export const CARD_VARIANTS = {
  hidden: { opacity: 0, y: 10, scale: 0.985 },
  shown: { opacity: 1, y: 0, scale: 1, transition: { type: "spring", stiffness: 320, damping: 30 } },
} as const;

const BORDER: Record<Tone, string> = {
  good: "",
  neutral: "",
  warning: "border-status-warning/25",
  serious: "border-status-serious/30",
  critical: "border-status-critical/35",
};

type Props = {
  c: CharacterView;
  anchor: CooldownAnchor | undefined;
  live: boolean;
  /** Diferença relógio do bot − local, para as contagens de reinício. */
  clockOffsetMs: number;
  focused: boolean;
  tabbable: boolean;
  register(name: string, el: HTMLElement | null): void;
  onFocus(name: string): void;
  onOpen?(name: string): void;
};

// PERF: `memo` porque cada evento do bot troca só o personagem que mudou (o redutor preserva os
// outros objetos); sem ele, todo evento redesenharia os cinco cartões.
export const CharacterCard = memo(function CharacterCard({ c, anchor, live, clockOffsetMs, focused, tabbable, register, onFocus, onOpen }: Props) {
  const { lang, t } = useI18n();
  const bot = useBot((s) => s.data?.bot.state ?? "running");
  const running = bot !== "stopped" && c.supervisor.state === "running";
  // O relógio só bate em quem tem contagem regressiva, e só ao vivo (fora do ar ela congela).
  const counting = c.supervisor.state === "sleeping" && c.supervisor.next_restart_at !== null;
  const now = useNow(1_000, counting && live);
  const status = characterStatus(c, now + clockOffsetMs, lang, bot);
  const goal = goalSummary(c, lang);
  // Sem conexão, parado ou ainda não carregado: o anel e a cena não sabem nada.
  const frozen = !live || !running || !c.loaded;

  const pinned = c.goal?.source === "pinned";

  return (
    // O conteúdo do menu fica fora do `article`: o clique num item não borbulha até o `onClick`
    // que abre o detalhe.
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <motion.article
          ref={(el: HTMLElement | null) => register(c.name, el)}
          layout
          variants={CARD_VARIANTS}
          whileTap={{ scale: 0.985 }}
          data-character-card={c.name}
          data-focused={focused ? "" : undefined}
          aria-label={c.name}
          tabIndex={tabbable ? 0 : -1}
          onFocus={() => onFocus(c.name)}
          onClick={() => onOpen?.(c.name)}
          className={cn(
            // O brilho de 1px no topo dá volume sem sombra pesada (o fundo já é quase preto).
            "group relative flex min-w-0 flex-col rounded-xl border border-border bg-card px-4 pt-3.5 pb-3 shadow-[inset_0_1px_0_rgb(255_255_255/0.035)] transition-[border-color,background-color,box-shadow] duration-200",
            "hover:border-white/[0.1] focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring",
            BORDER[status.tone],
            focused &&
              "border-primary/60 bg-[color-mix(in_oklch,var(--primary)_6%,var(--card))] hover:border-primary/70",
          )}
        >
          <header className="flex items-start justify-between gap-3">
            <div className="min-w-0 pt-0.5">
              <h3 className="truncate text-[14px] leading-5 font-semibold tracking-[-0.01em] text-foreground">{c.name}</h3>
              <p className="mt-0.5 truncate text-[12px] text-muted-foreground">
                {translateRole(c.role, lang)} <span className="text-muted-foreground/60">·</span>{" "}
                {t.fleet.level(c.loaded && c.level > 0 ? c.level : null)}
              </p>
            </div>
            {/* Congelado, o anel mostra "—", nunca "ready". */}
            <CooldownRing anchor={anchor} frozen={frozen} size={38} />
          </header>

          <div className="mt-3 flex min-h-[22px] items-start gap-2">
            <StatusBadge label={status.label} tone={status.tone} />
            {/* O modo de direção e o aviso de travado ficam junto do estado, onde sobra espaço: no
                rodapé ou ao lado da conquista cortariam texto no cartão estreito. */}
            <div className="mt-[3px] ml-auto flex shrink-0 flex-col items-end gap-1 text-[10.5px] leading-[15px]">
              {c.goal && (
                <span
                  className={cn(
                    "rounded-[5px] border px-1.5",
                    pinned ? "border-primary/40 bg-primary/15 text-primary" : "border-white/[0.08] text-muted-foreground",
                  )}
                >
                  {pinned ? t.fleet.pinned : t.fleet.auto}
                </span>
              )}
              {c.stuck !== null && (
                <span title={c.stuck} className="flex items-center gap-1 rounded-[5px] bg-status-warning/10 px-1.5 text-status-warning">
                  <TriangleAlert aria-hidden className="size-3" />
                  {t.steering.stuck}
                </span>
              )}
            </div>
          </div>

          <Scenery c={c} anchor={anchor} frozen={frozen} />

          <Step c={c} running={running} />

          <Vitals c={c} />

          <div className="mt-3 flex flex-1 flex-col border-t border-white/[0.05] pt-3">
            <div className="mt-auto">
              <p className={cn("line-clamp-2 text-[13px] leading-[18px] font-medium", c.goal ? "text-foreground" : "text-muted-foreground")}>
                {goal.headline}
              </p>
              <p className="mt-0.5 h-[17px] truncate text-[12px] text-muted-foreground">{goal.sub}</p>
              <ProgressBar
                value={goal.progress}
                indeterminate={c.goal !== null}
                label={t.fleet.goalProgressAria(c.name)}
                className="mt-2.5"
              />
              {/* Se um dia não couber, quebra em vez de cortar. */}
              <div className="mt-2 flex min-h-[18px] flex-wrap items-center gap-x-2 gap-y-1 text-[11.5px] text-muted-foreground">
                {c.goal && (
                  <span className="tabular-nums">{[goal.progressLabel, goal.eta].filter((p) => p !== null).join(" · ")}</span>
                )}
              </div>
            </div>
          </div>
        </motion.article>
      </ContextMenuTrigger>
      <CardMenu c={c} onOpen={onOpen} />
    </ContextMenu>
  );
});

/** HP, mochila e ouro à vista, sem abrir o personagem. Antes de carregar, só traços. */
function Vitals({ c }: { c: CharacterView }) {
  const { lang, t } = useI18n();
  const v = t.fleet.vitals;
  const row = (label: string, value: number, max: number, tone: Tone) => {
    const known = c.loaded && max > 0 && Number.isFinite(value);
    return (
      <>
        <dt className="text-muted-foreground">{label}</dt>
        <dd className="col-span-2 grid grid-cols-subgrid items-center">
          {known ? (
            <>
              <Meter value={value} max={max} tone={tone} label={label} />
              <span className="text-right">{`${integer(value, lang)}/${integer(max, lang)}`}</span>
            </>
          ) : (
            <span className="col-span-2 text-right text-muted-foreground">—</span>
          )}
        </dd>
      </>
    );
  };
  return (
    <dl className="mt-2.5 grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 gap-y-0.5 text-[11.5px] leading-4 tabular-nums">
      {row(v.hp, c.hp, c.max_hp, hpTone(c.hp, c.max_hp))}
      {/* Mochila cheia trava a coleta: o tom sobe como o do teto de gasto. */}
      {row(v.bag, c.inventory_used, c.inventory_max, spendTone(c.inventory_used, c.inventory_max))}
      <dt className="text-muted-foreground">{v.gold}</dt>
      <dd className="col-span-2 text-right">{c.loaded ? integer(c.gold, lang) : "—"}</dd>
    </dl>
  );
}

const BADGE: Record<Tone, string> = {
  good: "bg-status-good/10 text-[#3cc954]",
  neutral: "bg-white/[0.05] text-muted-foreground",
  warning: "bg-status-warning/10 text-status-warning",
  serious: "bg-status-serious/12 text-status-serious",
  critical: "bg-status-critical/12 text-[#ef5b5c]",
};

const DOT: Record<Tone, string> = {
  good: "bg-status-good",
  neutral: "bg-muted-foreground/70",
  warning: "bg-status-warning",
  serious: "bg-status-serious",
  critical: "bg-status-critical",
};

/** Só anima quando o estado muda de verdade, não a cada batida da contagem ("9m"/"9 min" → "8m"/"8 min"). */
export const badgeKey = (label: string, tone: Tone) =>
  `${tone}:${label.replace(/\d+\s*(?:min|[smhd])(?:\s+\d+\s*(?:min|[smh]))?/g, "")}`;

function StatusBadge({ label, tone }: { label: string; tone: Tone }) {
  // Movimento reduzido: só a opacidade troca; sem deslizar nem desfocar.
  const reduced = useReducedMotionPref();
  const blur = reduced ? "blur(0px)" : "blur(2px)";
  const shift = reduced ? 0 : 4;
  return (
    <AnimatePresence mode="popLayout" initial={false}>
      <motion.span
        key={badgeKey(label, tone)}
        initial={{ opacity: 0, y: shift, filter: blur }}
        animate={{ opacity: 1, y: 0, filter: "blur(0px)" }}
        exit={{ opacity: 0, y: -shift, filter: blur }}
        transition={{ duration: 0.22, ease: [0.2, 0, 0, 1] }}
        className={cn("inline-flex min-h-[22px] max-w-full items-center gap-1.5 rounded-md px-2 py-[3px] text-[11.5px] leading-4 font-medium", BADGE[tone])}
      >
        <span aria-hidden className="relative flex size-1.5 shrink-0">
          {tone === "good" && (
            <span className={cn("absolute inset-0 animate-ping rounded-full opacity-50 [animation-duration:2.2s]", DOT[tone])} />
          )}
          <span className={cn("relative size-1.5 rounded-full", DOT[tone])} />
        </span>
        {/* Quebra em vez de cortar: "Too many restarts · back in 28m" não cabe no cartão estreito. */}
        <span className="tabular-nums">{label}</span>
      </motion.span>
    </AnimatePresence>
  );
}

/** O que falta da contagem quando ela chega (ou quando o cartão monta no meio dela). */
function useRemainingAtArrival(anchor: CooldownAnchor | undefined): number {
  const [ms, setMs] = useState(() => remaining(anchor, Date.now()).ms);
  // Antes da pintura, como em `useNow`: a caminhada nunca começa com a duração da anterior.
  useLayoutEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- ler o relógio quando a contagem muda é o objetivo
    setMs(remaining(anchor, Date.now()).ms);
  }, [anchor]);
  return ms;
}

/** A cena do que o personagem está fazendo agora. */
function Scenery({ c, anchor, frozen }: { c: CharacterView; anchor: CooldownAnchor | undefined; frozen: boolean }) {
  const awaiting = useBot((s) => s.data?.awaitingCooldown[c.name] ?? false);
  const stepTile = useBot((s) => s.data?.stepTile[c.name]);
  const active = useCountdownRunning(anchor, awaiting);
  const still = useReducedMotionPref();
  const moveMs = useRemainingAtArrival(anchor);
  const now = sceneFor({ c, frozen, active, stepTile });
  const idle = now.pose === "frozen" || now.pose === "waiting";
  // Cena e tipo seguram juntos, para o ícone de reserva não trocar antes da figura.
  const { scene, kind } = useHeldScene({ scene: now, kind: idle ? null : (c.step?.kind ?? null) });
  return (
    <div className="mt-2.5">
      <SceneStrip scene={scene} kind={kind} still={still} moveMs={moveMs} />
    </div>
  );
}

/** O passo atual troca com um fade cruzado curto; fora de execução não há passo atual. */
function Step({ c, running }: { c: CharacterView; running: boolean }) {
  const { lang, t } = useI18n();
  const step = running && c.loaded ? c.step : null;
  const placeholder = !running ? t.fleet.noCurrentStep : c.loaded ? t.fleet.choosingNextStep : t.fleet.loadingCharacter;
  const Icon = step ? STEP_ICON[step.kind] : CircleDot;
  return (
    <div className="relative mt-2.5 h-5 overflow-hidden">
      <AnimatePresence mode="popLayout" initial={false}>
        <motion.div
          key={step ? `${step.tick}:${step.label}` : placeholder}
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -6 }}
          transition={{ duration: 0.2, ease: [0.2, 0, 0, 1] }}
          className="absolute inset-0 flex items-center gap-2"
        >
          <Icon aria-hidden className={cn("size-3.5 shrink-0", step ? STEP_COLOR[step.kind] : "text-muted-foreground")} strokeWidth={2} />
          <span className={cn("truncate text-[12.5px]", step ? "text-foreground/85" : "text-muted-foreground")}>
            {step ? translateBot(step.label, lang) : placeholder}
          </span>
        </motion.div>
      </AnimatePresence>
    </div>
  );
}
