// Faixas da última hora, uma por personagem: blocos em HTML posicionados por porcentagem sobre
// um trilho "parado". Um só balão de detalhes para a tela inteira, não um por bloco.
import { AlertTriangle } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { memo, useCallback, useEffect, useId, useRef, useState } from "react";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { translateBot, useI18n, type Language } from "@/i18n";
import type { Activity, Segment } from "@/lib/timeline";
import { cn } from "@/lib/utils";

export const ACTIVITY_BG: Record<Activity, string> = {
  fight: "bg-act-fight",
  gather: "bg-act-gather",
  craft: "bg-act-craft",
  logistics: "bg-act-bank",
  rest: "bg-act-rest",
};

export type LaneView = {
  name: string;
  segments: Segment[];
  errors: number;
  activeMinutes: number;
  /** O último bloco ainda cresce: o personagem está agindo agora e a conexão está ao vivo. */
  pulsing: boolean;
};

type Props = {
  lanes: LaneView[];
  /** Começo e fim da janela, no relógio do bot. */
  from: number;
  to: number;
  /** Para mostrar horas no relógio local. */
  clockOffsetMs: number;
  /** Rótulo da borda direita: "now" ao vivo, a hora congelada fora do ar. */
  endLabel: string;
};

/** Um bloco pela identidade estável: o nome da faixa e o `id` do segmento, nunca o índice. */
type BlockRef = { lane: string; id: number };
type SetRef = React.Dispatch<React.SetStateAction<BlockRef | null>>;

const sameRef = (a: BlockRef | null, lane: string, id: number) => a !== null && a.lane === lane && a.id === id;

// PERF: formatadores criados uma vez por idioma na carga do módulo.
const TIME: Record<Language, Intl.DateTimeFormat> = {
  en: new Intl.DateTimeFormat("en-US", { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" }),
  "pt-BR": new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" }),
};

/** "45s" / "45 s", "2m 10s" / "2 min 10 s", "1h 2m" / "1 h 2 min": duração de um bloco. */
export function span(ms: number, lang: Language = "en"): string {
  const pt = lang === "pt-BR";
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return pt ? `${s} s` : `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return pt ? `${m} min ${s % 60} s` : `${m}m ${s % 60}s`;
  return pt ? `${Math.floor(m / 60)} h ${m % 60} min` : `${Math.floor(m / 60)}h ${m % 60}m`;
}

const TICKS = [
  { at: 0, minutes: 60 },
  { at: 25, minutes: 45 },
  { at: 50, minutes: 30 },
  { at: 75, minutes: 15 },
];

export function Timeline({ lanes, from, to, clockOffsetMs, endLabel }: Props) {
  const { t } = useI18n();
  // Mouse e teclado têm cada um o seu bloco: sair de um bloco com o mouse volta o balão para o
  // bloco com foco em vez de fechá-lo.
  const [hover, setHover] = useState<BlockRef | null>(null);
  const [focused, setFocused] = useState<BlockRef | null>(null);
  // Esc fecha o balão do foco sem tirar o foco do bloco; voltar a focar reabre.
  const [focusTipHidden, setFocusTipHidden] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const tipId = useId();
  const reduced = useReducedMotionPref();
  const width = Math.max(1, to - from);

  // Um bloco que saiu da janela não tem balão.
  const present = (r: BlockRef | null) =>
    r !== null && lanes.some((l) => l.name === r.lane && l.segments.some((s) => s.id === r.id)) ? r : null;
  const hoverShown = present(hover);
  const shown = hoverShown ?? (focusTipHidden ? null : present(focused));
  const shownKey = shown ? `${shown.lane}:${shown.id}` : null;
  const hoverOpen = hoverShown !== null;

  // Esc vale com o foco em qualquer lugar: o balão do mouse não depende do foco do teclado.
  useEffect(() => {
    if (shownKey === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (hoverOpen) setHover(null);
      else setFocusTipHidden(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [shownKey, hoverOpen]);

  const onFocusBlock = useCallback((r: BlockRef | null) => {
    setFocused(r);
    if (r) setFocusTipHidden(false);
  }, []);

  const focusBlock = (lane: number, index: number) =>
    root.current?.querySelector<HTMLElement>(`[data-lane="${lane}"] [data-segment="${index}"]`)?.focus();

  // Setas andam entre blocos; para cima e para baixo vão ao bloco mais próximo no tempo.
  const onKeyDown = (e: React.KeyboardEvent) => {
    const el = e.target as HTMLElement;
    if (el.dataset.segment === undefined || e.altKey || e.ctrlKey || e.metaKey) return;
    const lane = Number(el.closest<HTMLElement>("[data-lane]")?.dataset.lane);
    const index = Number(el.dataset.segment);
    const segs = lanes[lane]?.segments ?? [];
    let target: [number, number] | null = null;
    if (e.key === "ArrowLeft") target = [lane, Math.max(0, index - 1)];
    else if (e.key === "ArrowRight") target = [lane, Math.min(segs.length - 1, index + 1)];
    else if (e.key === "Home") target = [lane, 0];
    else if (e.key === "End") target = [lane, segs.length - 1];
    else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      const mid = (segs[index].start + segs[index].end) / 2;
      const step = e.key === "ArrowUp" ? -1 : 1;
      for (let l = lane + step; l >= 0 && l < lanes.length; l += step) {
        const other = lanes[l].segments;
        if (other.length === 0) continue;
        let best = 0;
        other.forEach((s, i) => {
          const b = other[best];
          if (Math.abs((s.start + s.end) / 2 - mid) < Math.abs((b.start + b.end) / 2 - mid)) best = i;
        });
        target = [l, best];
        break;
      }
    } else return;
    e.preventDefault();
    if (target) focusBlock(...target);
  };

  return (
    <div
      ref={root}
      onKeyDown={onKeyDown}
      className="relative flex flex-1 flex-col"
      style={{ "--lane-name": "156px" } as React.CSSProperties}
    >
      <div className="relative flex flex-1 flex-col justify-center">
        {/* Linhas de quarto de hora atrás das faixas: aparecem entre elas, sem riscar os blocos. */}
        <div aria-hidden className="pointer-events-none absolute inset-y-0 right-0 left-[var(--lane-name)]">
          {TICKS.slice(1).map((t) => (
            <span key={t.at} className="absolute inset-y-0 w-px bg-white/[0.045]" style={{ left: `${t.at}%` }} />
          ))}
        </div>
        {lanes.map((lane, l) => (
          <Lane
            key={lane.name}
            lane={lane}
            l={l}
            from={from}
            width={width}
            clockOffsetMs={clockOffsetMs}
            reduced={reduced}
            shownId={shown?.lane === lane.name ? shown.id : null}
            focusedId={focused?.lane === lane.name ? focused.id : null}
            tipId={tipId}
            setHover={setHover}
            onFocusBlock={onFocusBlock}
          />
        ))}
      </div>
      {/* Eixo: só a coluna das faixas; o primeiro rótulo encosta à esquerda, o último à direita. */}
      <div aria-hidden className="mt-1.5 grid grid-cols-[var(--lane-name)_1fr]">
        <span />
        <div className="relative h-4 text-[11px] text-muted-foreground tabular-nums">
          {TICKS.map((tick) => (
            <span key={tick.at} className="absolute top-0" style={{ left: `${tick.at}%`, transform: `translateX(-${tick.at}%)` }}>
              {t.timeline.tickMinus(tick.minutes)}
            </span>
          ))}
          <span className="absolute top-0 right-0">{endLabel}</span>
        </div>
      </div>
    </div>
  );
}

type LaneProps = {
  lane: LaneView;
  l: number;
  from: number;
  width: number;
  clockOffsetMs: number;
  reduced: boolean;
  /** `id` do bloco com o balão nesta faixa. */
  shownId: number | null;
  /** `id` do bloco com o foco do teclado nesta faixa. */
  focusedId: number | null;
  tipId: string;
  setHover: SetRef;
  onFocusBlock(r: BlockRef | null): void;
};

// O relógio local só entra no balão: sem balão na faixa, uma diferença nova não a redesenha.
function sameLaneProps(a: LaneProps, b: LaneProps): boolean {
  for (const k of Object.keys(a) as (keyof LaneProps)[]) {
    if (k === "clockOffsetMs" && a.shownId === null && b.shownId === null) continue;
    if (!Object.is(a[k], b[k])) return false;
  }
  return true;
}

// PERF: `memo` para que um evento sem atividade (log, estado de um personagem) ou o mouse numa
// faixa não redesenhe as outras: o painel só refaz as faixas quando a atividade, os personagens
// em execução ou o "agora" quantizado mudam. A cada 2 s (ou passo novo) a janela anda e todas
// redesenham mesmo assim: algumas centenas de divs. Um `transform` único por faixa evitaria isso,
// ao custo de recalcular as posições quando a janela pulasse.
const Lane = memo(function Lane({ lane, l, from, width, clockOffsetMs, reduced, shownId, focusedId, tipId, setHover, onFocusBlock }: LaneProps) {
  const { t } = useI18n();
  const { segments, name } = lane;
  const pct = (tMs: number) => ((tMs - from) / width) * 100;
  const shownIndex = shownId === null ? -1 : segments.findIndex((s) => s.id === shownId);
  const shownSeg = shownIndex === -1 ? null : segments[shownIndex];
  // Roving tabindex: um só bloco por faixa no Tab, o com foco ou, sem ele, o mais recente.
  const focusedIndex = focusedId === null ? -1 : segments.findIndex((s) => s.id === focusedId);
  const tabbable = focusedIndex === -1 ? segments.length - 1 : focusedIndex;

  return (
    <div data-lane={l} className="grid max-h-[64px] min-h-[40px] flex-1 grid-cols-[var(--lane-name)_1fr] items-center">
      <div className="min-w-0 pr-3">
        <p className="truncate text-[12.5px] leading-4 font-medium text-foreground">{lane.name}</p>
        <p className="mt-0.5 flex items-center gap-1.5 truncate text-[11px] leading-[14px] text-muted-foreground tabular-nums">
          <span>{segments.length === 0 ? t.timeline.laneIdle : t.timeline.laneActive(Math.round(lane.activeMinutes))}</span>
          {lane.errors > 0 && (
            <span className="inline-flex items-center gap-1 text-foreground/85">
              <Marker inline />
              {t.timeline.laneErrors(lane.errors)}
            </span>
          )}
        </p>
      </div>

      <div className="relative">
        {/* Marcadores de falha acima do trilho: a falha não depende só da cor. */}
        <div aria-hidden className="relative h-[7px]">
          {segments.map((s, i) =>
            s.ok ? null : <Marker key={i} data-error-marker="" style={{ left: `${pct((s.start + s.end) / 2)}%` }} />,
          )}
        </div>
        <div
          role="list"
          aria-label={t.timeline.laneActivityAria(lane.name)}
          className="relative mt-[3px] h-4 rounded-[4px] bg-act-idle"
        >
          {segments.map((s, i) => {
            const left = pct(s.start);
            const size = pct(s.end) - left;
            return (
              <div
                key={s.id}
                role="listitem"
                data-segment={i}
                tabIndex={i === tabbable ? 0 : -1}
                aria-label={t.timeline.segmentAria(t.timeline.activities[s.activity], s.ok)}
                aria-describedby={shownId === s.id ? tipId : undefined}
                onPointerEnter={() => setHover({ lane: name, id: s.id })}
                onPointerLeave={() => setHover((h) => (sameRef(h, name, s.id) ? null : h))}
                onFocus={() => onFocusBlock({ lane: name, id: s.id })}
                // Indo para outro bloco, o `onFocus` dele vem logo depois e fica valendo.
                onBlur={() => onFocusBlock(null)}
                className={cn(
                  // A borda da cor do cartão abre 2 px entre dois blocos vizinhos; com o mínimo de
                  // 4 px de largura sobram 2 px de cor num passo curtíssimo.
                  "absolute inset-y-0 rounded-[3px] border-x border-card bg-clip-padding transition-[filter] duration-150",
                  "hover:brightness-125 focus-visible:z-10 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-1 focus-visible:outline-foreground",
                  s.ok ? ACTIVITY_BG[s.activity] : "bg-status-critical",
                  shownId === s.id && "brightness-125",
                )}
                // Encosta no fim do trilho em vez de passar dele quando o mínimo de 4 px empurra.
                style={{ left: `min(${left}%, calc(100% - 4px))`, width: `max(${size}%, 4px)` }}
              />
            );
          })}
          {lane.pulsing && segments.length > 0 && (
            <span aria-hidden className="pointer-events-none absolute top-1/2 -right-[3px] flex size-1.5 -translate-y-1/2">
              <span
                className={cn(
                  "absolute inset-0 animate-ping rounded-full opacity-70 [animation-duration:1.8s]",
                  ACTIVITY_BG[segments[segments.length - 1].activity],
                )}
              />
              <span className="relative size-1.5 rounded-full bg-foreground" />
            </span>
          )}
        </div>
        {/* Abertura: uma cortina da cor do cartão recua da esquerda para a direita, cobrindo
            também os marcadores e o ponto de "agora". */}
        {!reduced && (
          <motion.span
            aria-hidden
            initial={{ scaleX: 1 }}
            animate={{ scaleX: 0 }}
            transition={{ duration: 0.7, delay: 0.12 + l * 0.05, ease: [0.4, 0, 0.2, 1] }}
            className="pointer-events-none absolute -inset-y-px -right-1 left-0 z-20 origin-right bg-card"
          />
        )}
        <AnimatePresence>
          {shownSeg && (
            <Tip
              key="tip"
              id={tipId}
              seg={shownSeg}
              center={pct((shownSeg.start + shownSeg.end) / 2)}
              clockOffsetMs={clockOffsetMs}
            />
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}, sameLaneProps);

/** Triângulo vermelho apontando para o bloco que falhou; `inline` ao lado do texto de erros. */
function Marker({ inline = false, ...props }: React.ComponentProps<"span"> & { inline?: boolean }) {
  return (
    <span
      {...props}
      className={cn(
        "h-0 w-0 shrink-0 border-x-[4px] border-t-[6px] border-x-transparent border-t-status-critical",
        inline ? "inline-block" : "absolute top-0 -translate-x-1/2",
      )}
    />
  );
}

function Tip({ id, seg, center, clockOffsetMs }: { id: string; seg: Segment; center: number; clockOffsetMs: number }) {
  const { lang, t } = useI18n();
  // O balão desliza pela própria largura conforme a posição: centrado no meio, encostado nas
  // pontas, nunca fora do trilho. A seta fica exatamente sobre o bloco pelo mesmo motivo.
  const anchor = Math.min(Math.max(center, 0), 100);
  const activityName = t.timeline.activities[seg.activity];
  const label = translateBot(seg.label, lang).trim();
  return (
    <motion.div
      id={id}
      role="tooltip"
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: 2, transition: { duration: 0.08 } }}
      transition={{ duration: 0.14, ease: [0.2, 0, 0, 1] }}
      className="pointer-events-none absolute bottom-[calc(100%+6px)] z-30 w-[250px]"
      style={{ left: `${anchor}%`, translateX: `-${anchor}%` }}
    >
      <div className="relative rounded-lg border border-white/[0.09] bg-popover px-3 py-2.5 shadow-[0_8px_24px_rgb(0_0_0/0.45)]">
        <div className="flex items-center gap-2">
          <span aria-hidden className={cn("size-2 shrink-0 rounded-[2px]", seg.ok ? ACTIVITY_BG[seg.activity] : "bg-status-critical")} />
          <span className="text-[12.5px] font-medium text-foreground">{activityName}</span>
          {!seg.ok && (
            <span className="ml-auto rounded-[4px] bg-status-critical/15 px-1.5 text-[10.5px] leading-4 font-medium text-[#ef5b5c]">
              {t.timeline.failed}
            </span>
          )}
        </div>
        {/* "Fight" sob "Fight" não diz nada: a frase só aparece quando acrescenta algo. */}
        {label.toLowerCase() !== activityName.toLowerCase() && (
          <p className="mt-1 line-clamp-2 text-[12px] leading-4 text-foreground/85">{label}</p>
        )}
        <p className="mt-1.5 text-[11.5px] text-muted-foreground tabular-nums">
          {TIME[lang].format(seg.fullStart - clockOffsetMs)} · {span(seg.fullEnd - seg.fullStart, lang)} ·{" "}
          {t.timeline.actions(seg.count)}
        </p>
        {seg.message !== null && (
          <p className="mt-1.5 flex gap-1.5 border-t border-white/[0.06] pt-1.5 text-[11.5px] leading-4 text-foreground/85">
            <AlertTriangle aria-hidden className="mt-px size-3 shrink-0 text-status-critical" strokeWidth={2.2} />
            <span className="line-clamp-3 break-words">{seg.message}</span>
          </p>
        )}
        <span
          aria-hidden
          className="absolute top-full size-2 -translate-x-1/2 -translate-y-1 rotate-45 border-r border-b border-white/[0.09] bg-popover"
          style={{ left: `clamp(10px, ${anchor}%, calc(100% - 10px))` }}
        />
      </div>
    </motion.div>
  );
}
