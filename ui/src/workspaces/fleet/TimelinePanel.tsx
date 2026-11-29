// Painel "Last hour" da Fleet: o que cada personagem fez na última hora, como faixas ou tabela.
// "Agora" é o relógio do bot; fora do ar ele para no instante em que os dados ficaram velhos.
import { Activity as ActivityIcon } from "lucide-react";
import { motion } from "motion/react";
import { useMemo, useState } from "react";
import { ACTIVITY_BG, Timeline, type LaneView } from "@/components/viz/Timeline";
import { useNow } from "@/hooks/useNow";
import { useI18n, type Language } from "@/i18n";
import { ACTIVITIES, buildLanes, latestAt, laneSummary, WINDOW_MS, type Activity } from "@/lib/timeline";
import { cn } from "@/lib/utils";
import { useBot } from "@/state/store";

type View = "chart" | "table";
type PanelLane = LaneView & { minutes: Record<Activity, number> };

/** Mais que o tempo de um pixel numa hora de ~1200 px (3 s): andar mais vezes não se veria. */
const TICK_MS = 2_000;
/** "Agora" anda em degraus deste tamanho: a diferença de relógio, refeita a cada evento, não
 *  muda o "agora" entre duas batidas, e as faixas memorizadas continuam valendo. */
const QUANTUM_MS = 2_000;
/** Um passo que termina até aqui antes de "agora" ainda conta como em andamento. */
const LIVE_EDGE_MS = 1_500;

// PERF: formatadores criados uma vez por idioma na carga do módulo.
const CLOCK: Record<Language, Intl.DateTimeFormat> = {
  en: new Intl.DateTimeFormat("en-US", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }),
  "pt-BR": new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }),
};
const EMPTY: never[] = [];

export function TimelinePanel() {
  const { lang, t } = useI18n();
  const activity = useBot((s) => s.data?.activity ?? EMPTY);
  const characters = useBot((s) => s.data?.characters ?? EMPTY);
  const live = useBot((s) => s.conn.phase === "live");
  const staleSince = useBot((s) => s.staleSince);
  const clockOffsetMs = useBot((s) => s.clockOffsetMs);
  const [view, setView] = useState<View>("chart");

  const tick = useNow(TICK_MS, live);
  const latest = useMemo(() => latestAt(activity), [activity]);
  // Ao vivo: em degraus, mas nunca antes do evento mais novo, senão um passo ou erro que acabou de
  // chegar ficaria fora da janela até a próxima batida. Fora do ar: parado onde os dados pararam.
  const botNow = live
    ? Math.max(Math.floor((tick + clockOffsetMs) / QUANTUM_MS) * QUANTUM_MS, latest)
    : Math.max((staleSince ?? tick) + clockOffsetMs, latest);

  // Só o nome e o estado do supervisor importam às faixas: uma mudança de HP, ouro ou posição
  // (CharacterUpdated) não as refaz.
  const rosterKey = characters.map((c) => `${c.name}\u0000${c.supervisor.state}`).join("\n");
  // eslint-disable-next-line react-hooks/exhaustive-deps -- de propósito: muda só com a chave acima
  const roster = useMemo(() => characters, [rosterKey]);

  // PERF: refaz todas as faixas quando chega atividade, quando o elenco muda e a cada degrau de
  // 2 s do "agora" (ver `buildLanes`). Log e estado de personagem não refazem nada; o `memo` das
  // faixas depende disso.
  const lanes = useMemo<PanelLane[]>(() => {
    const built = buildLanes(activity, roster, botNow);
    return roster.map((c) => {
      const segments = built[c.name] ?? [];
      const { minutes, errors } = laneSummary(segments);
      const last = segments.at(-1);
      return {
        name: c.name,
        segments,
        errors,
        activeMinutes: ACTIVITIES.reduce((sum, a) => sum + minutes[a], 0),
        minutes,
        pulsing: live && c.supervisor.state === "running" && last !== undefined && botNow - last.end < LIVE_EDGE_MS,
      };
    });
  }, [activity, roster, botNow, live]);

  const empty = lanes.every((l) => l.segments.length === 0);
  // Ocupação da frota: minutos com algum passo sobre minutos possíveis na janela.
  const busy = Math.round((lanes.reduce((sum, l) => sum + l.activeMinutes, 0) / Math.max(1, lanes.length * 60)) * 100);
  const errors = lanes.reduce((sum, l) => sum + l.errors, 0);
  const endLabel = live ? t.timeline.now : CLOCK[lang].format(botNow - clockOffsetMs);

  return (
    <section
      aria-labelledby="fleet-timeline"
      className="flex min-h-[300px] flex-1 flex-col rounded-xl border border-border bg-card px-4 pt-3.5 pb-3 shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]"
    >
      <header className="flex flex-wrap items-center gap-x-6 gap-y-2">
        <div className="flex items-baseline gap-2">
          <h2 id="fleet-timeline" className="text-[13px] font-medium text-foreground">
            {t.timeline.lastHour}
          </h2>
          {!empty && (
            <span className="text-[12px] text-muted-foreground tabular-nums">{t.timeline.busyAndErrors(busy, errors)}</span>
          )}
          {!live && <span className="text-[12px] text-muted-foreground tabular-nums">{t.timeline.frozenAt(endLabel)}</span>}
        </div>
        <Legend />
        <ViewToggle view={view} onChange={setView} />
      </header>

      {empty ? (
        <Placeholder />
      ) : view === "chart" ? (
        <div className="flex flex-1 flex-col pt-3">
          <Timeline
            lanes={lanes}
            from={botNow - WINDOW_MS}
            to={botNow}
            clockOffsetMs={clockOffsetMs}
            endLabel={endLabel}
          />
        </div>
      ) : (
        <SummaryTable lanes={lanes} />
      )}
    </section>
  );
}

function Swatch({ className }: { className: string }) {
  return <span className={cn("block h-2 w-3 rounded-[2px]", className)} />;
}

function Legend() {
  const { t } = useI18n();
  const items: { key: string; label: string; swatch: React.ReactNode }[] = [
    ...ACTIVITIES.map((a) => ({ key: a, label: t.timeline.activities[a], swatch: <Swatch className={ACTIVITY_BG[a]} /> })),
    {
      key: "error",
      label: t.timeline.error,
      // Vermelho e marcador juntos, como na faixa: a cor nunca é a única pista.
      swatch: (
        <span className="flex flex-col items-center gap-px">
          <span className="h-0 w-0 border-x-[3px] border-t-[4px] border-x-transparent border-t-status-critical" />
          <Swatch className="bg-status-critical" />
        </span>
      ),
    },
    { key: "idle", label: t.timeline.idle, swatch: <Swatch className="bg-act-idle ring-1 ring-white/10 ring-inset" /> },
  ];
  return (
    <ul aria-label={t.timeline.legendAria} className="flex flex-wrap items-center gap-x-3.5 gap-y-1 text-[11.5px] text-muted-foreground min-[1000px]:ml-auto">
      {items.map((item) => (
        <li key={item.key} className="flex items-center gap-1.5">
          <span aria-hidden className="flex h-3 items-end">
            {item.swatch}
          </span>
          {item.label}
        </li>
      ))}
    </ul>
  );
}

/** Controle segmentado; setas trocam a visão, como num grupo de rádios. */
function ViewToggle({ view, onChange }: { view: View; onChange(v: View): void }) {
  const { t } = useI18n();
  const views: { id: View; label: string }[] = [
    { id: "chart", label: t.timeline.chart },
    { id: "table", label: t.timeline.table },
  ];
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key)) return;
    e.preventDefault();
    const next = view === "chart" ? "table" : "chart";
    onChange(next);
    e.currentTarget.querySelector<HTMLElement>(`[data-view="${next}"]`)?.focus();
  };
  return (
    <div
      role="radiogroup"
      aria-label={t.timeline.viewAria}
      onKeyDown={onKeyDown}
      className="ml-auto flex rounded-md border border-border bg-background/60 p-0.5 min-[1000px]:ml-0"
    >
      {views.map((v) => (
        <button
          key={v.id}
          type="button"
          role="radio"
          data-view={v.id}
          aria-checked={view === v.id}
          tabIndex={view === v.id ? 0 : -1}
          onClick={() => onChange(v.id)}
          className={cn(
            "relative h-6 rounded-[5px] px-2.5 text-[12px] transition-colors duration-150",
            "focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-1 focus-visible:outline-ring",
            view === v.id ? "text-foreground" : "text-muted-foreground hover:text-foreground",
          )}
        >
          {view === v.id && (
            <motion.span
              layoutId="timeline-view"
              transition={{ type: "spring", stiffness: 500, damping: 38 }}
              className="absolute inset-0 rounded-[5px] bg-white/[0.07] shadow-[inset_0_0_0_1px_rgb(255_255_255/0.06)]"
            />
          )}
          <span className="relative">{v.label}</span>
        </button>
      ))}
    </div>
  );
}

function Placeholder() {
  const { t } = useI18n();
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-2 py-8 text-center">
      <span className="grid size-9 place-items-center rounded-full border border-border bg-background/60">
        <ActivityIcon aria-hidden className="size-4 text-muted-foreground" />
      </span>
      <p className="text-[13px] font-medium text-foreground">{t.timeline.emptyTitle}</p>
      <p className="text-[12px] text-muted-foreground">{t.timeline.emptyBody}</p>
    </div>
  );
}

function SummaryTable({ lanes }: { lanes: PanelLane[] }) {
  const { t } = useI18n();
  /** Minutos: "—" sem nada, "<1m" / "<1 min" para pouco mas algo, senão inteiro. */
  const minutesText = (m: number): string => {
    if (!Number.isFinite(m) || m <= 0) return "—";
    if (m < 1) return t.timeline.lessThanMinute;
    return t.timeline.minutesShort(Math.round(m));
  };
  return (
    <div className="mt-3 flex-1 overflow-x-auto">
      <table className="w-full border-separate border-spacing-0 text-[12.5px]">
        <thead>
          <tr className="text-left text-[11.5px] text-muted-foreground">
            <th scope="col" className="border-b border-border py-2 pr-3 font-normal">
              {t.timeline.colCharacter}
            </th>
            {ACTIVITIES.map((a) => (
              <th key={a} scope="col" className="border-b border-border px-3 py-2 text-right font-normal">
                <span className="inline-flex items-center gap-1.5">
                  <Swatch className={ACTIVITY_BG[a]} />
                  {t.timeline.activities[a]}
                </span>
              </th>
            ))}
            <th scope="col" className="border-b border-border py-2 pl-3 text-right font-normal">
              {t.timeline.colErrors}
            </th>
          </tr>
        </thead>
        <tbody>
          {lanes.map((lane) => (
            <tr key={lane.name} className="transition-colors hover:bg-white/[0.025]">
              <th scope="row" className="border-b border-white/[0.04] py-2 pr-3 text-left font-medium text-foreground">
                {lane.name}
              </th>
              {ACTIVITIES.map((a) => {
                const m = lane.minutes[a];
                return (
                  <td
                    key={a}
                    className={cn(
                      "border-b border-white/[0.04] px-3 py-2 text-right tabular-nums",
                      m > 0 ? "text-foreground/90" : "text-muted-foreground",
                    )}
                  >
                    {minutesText(m)}
                  </td>
                );
              })}
              <td
                className={cn(
                  "border-b border-white/[0.04] py-2 pl-3 text-right tabular-nums",
                  lane.errors > 0 ? "font-medium text-foreground" : "text-muted-foreground",
                )}
              >
                <span className="inline-flex items-center justify-end gap-1.5">
                  {lane.errors > 0 && (
                    <span aria-hidden className="h-0 w-0 border-x-[4px] border-t-[6px] border-x-transparent border-t-status-critical" />
                  )}
                  {lane.errors}
                </span>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
