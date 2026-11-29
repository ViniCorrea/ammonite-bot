// Os quatro indicadores do topo da Fleet: pontos, ritmo planejado, ouro e saúde da frota.
// Dado que ainda não chegou vira "—" com "waiting…", nunca um zero inventado.
import { ArrowUpRight } from "lucide-react";
import { useId } from "react";
import { AnimatedNumber } from "@/components/viz/AnimatedNumber";
import { Meter } from "@/components/viz/Meter";
import { Sparkline } from "@/components/viz/Sparkline";
import { fleetHealth, spendTone, totalGold, type Tone } from "@/lib/fleet";
import { integer, pointsPerHour } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { BotData } from "@/state/types";

const VALUE = "text-[24px] leading-[30px] font-semibold tracking-[-0.025em] text-foreground [font-variant-numeric:proportional-nums]";

export function KpiTiles({ data }: { data: BotData }) {
  const { account, characters, planner } = data;
  const gold = totalGold(characters, account.bank_gold);
  const health = fleetHealth(characters);
  // Antes de qualquer carga, supervisores no padrão ("running") são só o estado inicial: contar
  // "N running" seria palpite. Um estado fora do padrão é fato, mesmo sem carga (ex.: not found).
  const healthKnown = characters.some(
    (c) => c.loaded || c.supervisor.state !== "running" || c.supervisor.reason !== null || c.supervisor.restarts_last_hour > 0,
  );

  return (
    // `gap-px` sobre fundo de borda desenha as divisórias em qualquer número de colunas.
    <div className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-border bg-border min-[860px]:grid-cols-[1fr_1fr_1fr_1.3fr]">
      <Tile label="Achievement points" caption={account.points_total > 0 ? <Today n={account.points_today} /> : undefined}>
        {account.points_total > 0 && (
          <span className={VALUE}>
            <AnimatedNumber value={account.points_earned} format={integer} />{" "}
            <span className=" text-[15px] font-medium tracking-normal text-muted-foreground">/ {integer(account.points_total)}</span>
          </span>
        )}
      </Tile>

      <Tile label="Planned points / hour" caption={planner.ranked.length > 0 ? "estimate from the current plan" : undefined}>
        {planner.ranked.length > 0 && (
          <>
            <AnimatedNumber value={planner.planned_points_per_hour} format={pointsPerHour} className={VALUE} />
            <Sparkline values={planner.trend} width={92} height={28} />
          </>
        )}
      </Tile>

      <Tile
        label="Gold"
        hint="characters + bank"
        caption={gold === null ? undefined : <Spend spent={account.spent_today} cap={account.daily_cap} />}
      >
        {gold !== null && <AnimatedNumber value={gold} format={integer} className={VALUE} />}
      </Tile>

      <Tile
        label="Fleet health"
        caption={health.restartsLastHour === 0 ? "no restarts in the last hour" : `${integer(health.restartsLastHour)} ${health.restartsLastHour === 1 ? "restart" : "restarts"} in the last hour`}
      >
        {healthKnown && (
          <span className="flex flex-wrap items-baseline gap-x-3.5 gap-y-1">
            <Count n={health.running} word="running" tone="good" />
            <Count n={health.waiting} word="waiting" tone="neutral" />
            <Count n={health.restarting} word="restarting" tone="warning" />
            <Count n={health.stopped} word="stopped" tone="critical" />
          </span>
        )}
      </Tile>
    </div>
  );
}

/** `children` vazio (dado ausente) desenha "—" e a legenda vira "waiting…". */
function Tile({
  label,
  hint,
  caption,
  children,
}: {
  label: string;
  hint?: string;
  caption?: React.ReactNode;
  children: React.ReactNode;
}) {
  const id = useId();
  const missing = children === false || children === null || children === undefined;
  return (
    <div role="group" aria-labelledby={id} className="flex min-w-0 flex-col bg-card px-4 pt-3.5 pb-3 shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]">
      <div className="flex items-baseline justify-between gap-2">
        <span id={id} className="truncate text-[12px] font-medium text-muted-foreground">
          {label}
        </span>
        {hint && <span className="shrink-0 truncate text-[11px] text-muted-foreground">{hint}</span>}
      </div>
      <div className="mt-2 flex min-h-[30px] items-end justify-between gap-3">
        {missing ? <span className={cn(VALUE, "text-muted-foreground")}>—</span> : children}
      </div>
      <div className="mt-1.5 flex min-h-[18px] items-center text-[12px] text-muted-foreground">
        {missing || caption === undefined ? <span>waiting…</span> : caption}
      </div>
    </div>
  );
}

function Today({ n }: { n: number }) {
  if (!(n > 0)) return <span>none today</span>;
  return (
    <span className="flex items-center gap-1 font-medium text-status-good">
      <ArrowUpRight className="size-3.5" strokeWidth={2.25} />+{integer(n)} today
    </span>
  );
}

function Spend({ spent, cap }: { spent: number; cap: number }) {
  const tone = spendTone(spent, cap);
  const text = cap > 0 ? `spent today ${integer(spent)} / ${integer(cap)}` : `spent today ${integer(spent)}`;
  return (
    <span className="flex w-full min-w-0 items-center gap-3">
      <span className={cn("truncate tabular-nums", tone === "warning" && "text-status-warning", tone === "critical" && "text-status-critical")}>
        {text}
      </span>
      {cap > 0 && <Meter value={spent} max={cap} tone={tone} label="Spent today" className="ml-auto w-14 shrink-0" />}
    </span>
  );
}

const DOT: Record<Tone, string> = {
  good: "bg-status-good",
  neutral: "bg-muted-foreground/70",
  warning: "bg-status-warning",
  serious: "bg-status-serious",
  critical: "bg-status-critical",
};

/** Zero some: a linha só lista o que existe. Ponto, número e palavra; a cor nunca vem sozinha. */
function Count({ n, word, tone }: { n: number; word: string; tone: Tone }) {
  if (n <= 0) return null;
  return (
    <span className="flex items-baseline gap-1.5">
      <span aria-hidden className={cn("size-[7px] shrink-0 -translate-y-[3px] rounded-full", DOT[tone])} />
      <span className="text-[20px] leading-[30px] font-semibold tracking-[-0.02em] text-foreground">{n}</span>{" "}
      <span className="text-[12.5px] text-muted-foreground">{word}</span>
    </span>
  );
}
