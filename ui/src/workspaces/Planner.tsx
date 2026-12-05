// Planejador: o ranking de conquistas à esquerda, o inspetor da escolhida à direita.
import { PinOff, RefreshCw, RotateCcw } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { useId, useRef, useState } from "react";
import { SplitPane } from "@/components/shell/SplitPane";
import { SteeringButton } from "@/components/shell/SteeringButton";
import { Button } from "@/components/ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { useNow } from "@/hooks/useNow";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { translateBot, useI18n } from "@/i18n";
import { duration, humanize, integer, pointsPerHour, unblockHeadline } from "@/lib/format";
import { activeSkips, blockReason, canPin, filterRanked, skipObjective, type PlannerFilter } from "@/lib/planner";
import { clockTime } from "@/lib/status";
import { cn } from "@/lib/utils";
import type { ObjectiveView } from "@/protocol/ObjectiveView";
import type { RankedView } from "@/protocol/RankedView";
import type { SkipDuration } from "@/protocol/SkipDuration";
import { runSteeringCommand } from "@/state/steering";
import { useBot } from "@/state/store";
import { useCanSteer } from "@/lib/botState";
import { useSteeringHint } from "@/hooks/useSteeringHint";

const FILTERS = ["all", "active", "blocked", "pinned"] as const;
const FILTER_KEY = { all: "filterAll", active: "filterActive", blocked: "filterBlocked", pinned: "filterPinned" } as const;
const DURATIONS: SkipDuration[] = ["one_hour", "session"];
const RING = "focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring";

/** Sem estimativa o bot manda 0 (ou nada): vira "—", nunca uma taxa zero com cara de medida. */
const rate = (v: number, lang: Parameters<typeof pointsPerHour>[1]) => (v > 0 ? pointsPerHour(v, lang) : "—");

export function Planner() {
  const planner = useBot((s) => s.data?.planner);
  const tick = useBot((s) => s.data?.account.tick);
  const { lang, t } = useI18n();
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<PlannerFilter>("all");
  const [selected, setSelected] = useState<string | null>(null);

  if (!planner || tick === undefined) return null;

  // PERF: refiltra o ranking a cada mudança de plano ou tecla; ~100 itens, não paga memorizar.
  const visible = filterRanked(planner.ranked, filter, search);
  // Sem escolha (ou com a escolhida sumida do plano), o inspetor abre na primeira da lista visível.
  // PERF: busca linear no ranking (~100 itens) a cada render.
  const current = planner.ranked.find((r) => r.code === selected) ?? visible[0];
  const planned = planner.generation > 0;
  const left = planner.next_refresh_tick - tick;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-border px-4 py-2.5">
        <div className="flex flex-wrap gap-x-3 text-[12px] text-muted-foreground tabular-nums">
          {planned && (
            <>
              <span className="font-medium text-foreground">{t.planner.generation(integer(planner.generation, lang))}</span>
              <span>{t.planner.planTime(integer(planner.plan_ms, lang))}</span>
              <span>{t.planner.nextRefresh(integer(Math.max(0, left), lang))}</span>
            </>
          )}
        </div>
        <Input
          type="search"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder={t.planner.search}
          aria-label={t.planner.search}
          className="h-7 w-56 text-[12px]"
        />
        <FilterPills value={filter} onChange={setFilter} />
        <div className="ml-auto">
          <SteeringButton label={t.steering.replanNow} icon={<RefreshCw />} command={{ type: "replan" }} />
        </div>
      </header>
      <div className="min-h-0 flex-1">
        <SplitPane
          id="planner"
          label={t.detail.resizeAria}
          defaultPct={55}
          left={
            visible.length === 0 ? (
              <p className="p-4 text-muted-foreground">{planner.ranked.length === 0 ? t.planner.noPlan : t.planner.empty}</p>
            ) : (
              <RankedList items={visible} selected={current?.code ?? null} onSelect={setSelected} />
            )
          }
          right={
            <div data-testid="inspector" className="p-4">
              {current ? (
                <Inspector key={current.code} r={current} />
              ) : (
                <p className="text-muted-foreground">{t.planner.inspectorEmpty}</p>
              )}
            </div>
          }
        />
      </div>
    </div>
  );
}

function FilterPills({ value, onChange }: { value: PlannerFilter; onChange(v: PlannerFilter): void }) {
  const { t } = useI18n();
  const name = useId();
  return (
    <div role="radiogroup" aria-label={t.planner.filtersAria} className="flex gap-1">
      {/* Rádios nativos: as setas e o foco já vêm prontos do navegador. */}
      {FILTERS.map((f) => (
        <label
          key={f}
          className="rounded-full border border-border px-2.5 py-0.5 text-[12px] text-muted-foreground transition-colors has-checked:border-primary/60 has-checked:bg-primary/10 has-checked:text-foreground has-focus-visible:outline-2 has-focus-visible:outline-solid has-focus-visible:outline-ring"
        >
          <input type="radio" name={name} className="sr-only" checked={value === f} onChange={() => onChange(f)} />
          {t.planner[FILTER_KEY[f]]}
        </label>
      ))}
    </div>
  );
}

function RankedList({
  items,
  selected,
  onSelect,
}: {
  items: RankedView[];
  selected: string | null;
  onSelect(code: string): void;
}) {
  const { t } = useI18n();
  const reduced = useReducedMotionPref();
  const rows = useRef(new Map<string, HTMLElement>());
  // Um só ponto de parada do Tab: o escolhido, ou o primeiro.
  const tabbable = items.some((r) => r.code === selected) ? selected : items[0]?.code;

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    // Teclas vindas do menu de contexto (portal) borbulham até aqui sem `data-code`.
    const code = (e.target as HTMLElement).dataset.code;
    const at = items.findIndex((r) => r.code === code);
    if (at === -1) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onSelect(items[at].code);
      return;
    }
    const to = { ArrowUp: at - 1, ArrowDown: at + 1, Home: 0, End: items.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const next = items[to];
    if (!next) return;
    onSelect(next.code);
    rows.current.get(next.code)?.focus();
  };

  return (
    <ul role="listbox" aria-label={t.planner.listAria} onKeyDown={onKeyDown} className="flex flex-col gap-1 p-2">
      {/* PERF: sem virtualização e com `layout` em cada linha (~100): o Motion mede todas a cada
          replanejamento, que é raro. Virtualizar se o catálogo crescer muito. */}
      <AnimatePresence initial={false}>
        {items.map((r) => (
          <Row
            key={r.code}
            r={r}
            selected={r.code === selected}
            tabbable={r.code === tabbable}
            reduced={reduced}
            onSelect={onSelect}
            register={(el) => (el ? rows.current.set(r.code, el) : rows.current.delete(r.code))}
          />
        ))}
      </AnimatePresence>
    </ul>
  );
}

function Row({
  r,
  selected,
  tabbable,
  reduced,
  onSelect,
  register,
}: {
  r: RankedView;
  selected: boolean;
  tabbable: boolean;
  reduced: boolean;
  onSelect(code: string): void;
  register(el: HTMLElement | null): void;
}) {
  const { lang, t } = useI18n();
  const eta = r.eta_seconds !== null && Number.isFinite(r.eta_seconds) ? `~${duration(r.eta_seconds, lang)}` : t.fleet.goal.noEstimate;
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <motion.li
          ref={register}
          role="option"
          aria-selected={selected}
          tabIndex={tabbable ? 0 : -1}
          data-code={r.code}
          data-blocked={r.blocked !== null ? "" : undefined}
          layout={reduced ? false : "position"}
          initial={reduced ? false : { opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={reduced ? undefined : { opacity: 0 }}
          transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 420, damping: 36 }}
          onClick={() => onSelect(r.code)}
          onContextMenu={() => onSelect(r.code)}
          className={cn(
            "rounded-lg border border-border bg-card px-3 py-2 focus-visible:-outline-offset-2",
            RING,
            selected && "border-primary/60 bg-[color-mix(in_oklch,var(--primary)_6%,var(--card))]",
          )}
        >
          {/* O esmaecido vai no miolo: no `li` o Motion controla a opacidade. */}
          <div className={cn(r.blocked !== null && "opacity-60")}>
            <div className="flex items-baseline justify-between gap-3">
              <span className="truncate font-medium">{humanize(r.code)}</span>
              <span className="shrink-0 text-[12px] tabular-nums">
                {rate(r.points_per_hour, lang)} {t.planner.ratePerHourUnit}
              </span>
            </div>
            <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[11.5px] text-muted-foreground tabular-nums">
              <span>{t.planner.points(r.points)}</span>
              <span>{eta}</span>
              {r.assigned_to.map((name) => (
                <span key={name} className="rounded-[5px] border border-white/[0.08] px-1.5">
                  {name}
                </span>
              ))}
              {r.pinned_by.length > 0 && (
                <span title={r.pinned_by.join(", ")} className="rounded-[5px] bg-primary/15 px-1.5 text-primary">
                  {t.steering.pinnedBadge}
                </span>
              )}
            </div>
            {r.blocked !== null && (
              <p className="mt-1 truncate text-[11.5px] text-muted-foreground">
                {t.planner.blocked(blockReason(r.blocked, lang))}
              </p>
            )}
          </div>
        </motion.li>
      </ContextMenuTrigger>
      <ContextMenuContent>
        <RowMenu r={r} />
      </ContextMenuContent>
    </ContextMenu>
  );
}

type Choice = { key: string; label: string; disabled: boolean; run(): void };

/** Itens de "Fixar para…" e "Pular para…", iguais no menu de contexto e nos botões do inspetor. */
function useChoices(r: RankedView): { pin: Choice[]; skip: Choice[] } {
  const { lang, t } = useI18n();
  const characters = useBot((s) => s.data?.characters) ?? [];
  const canSteer = useCanSteer();
  const pinnable = canPin(r);
  // O motivo só aparece quando se sabe que ninguém consegue.
  const why = pinnable || r.blocked === null ? "" : ` · ${blockReason(r.blocked, lang)}`;
  // PERF: refeito a cada evento com o menu ou o inspetor abertos; cinco personagens.
  const targets = characters.map((c) => ({ name: c.name, objective: skipObjective(r, c) }));
  return {
    pin: characters.map(({ name }) => ({
      key: name,
      label: `${name}${why}`,
      disabled: !canSteer || !pinnable,
      run: () => void runSteeringCommand({ type: "pin", character: name, achievement: r.code, objective: null }),
    })),
    skip: DURATIONS.flatMap((d) =>
      targets.flatMap(({ name, objective }) =>
        objective === null
          ? []
          : [
              {
                key: `${d}:${name}`,
                label: `${name} · ${d === "one_hour" ? t.steering.skipOneHour : t.steering.skipSession}`,
                disabled: !canSteer,
                run: () =>
                  void runSteeringCommand({ type: "skip", character: name, achievement: r.code, objective, duration: d }),
              },
            ],
      ),
    ),
  };
}

function RowMenu({ r }: { r: RankedView }) {
  const { t } = useI18n();
  const choices = useChoices(r);
  const canSteer = useCanSteer();
  const sub = (label: string, items: Choice[]) => (
    <ContextMenuSub>
      <ContextMenuSubTrigger disabled={!canSteer || items.length === 0}>{label}</ContextMenuSubTrigger>
      <ContextMenuSubContent>
        {items.map((i) => (
          <ContextMenuItem key={i.key} disabled={i.disabled} onSelect={i.run}>
            {i.label}
          </ContextMenuItem>
        ))}
      </ContextMenuSubContent>
    </ContextMenuSub>
  );
  return (
    <>
      {sub(t.steering.pinFor, choices.pin)}
      {sub(t.steering.skipFor, choices.skip)}
    </>
  );
}

function ChoiceButton({ label, items }: { label: string; items: Choice[] }) {
  const canSteer = useCanSteer();
  const hint = useSteeringHint();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          size="sm"
          variant="outline"
          disabled={!canSteer || items.length === 0}
          title={hint ?? undefined}
        >
          {label}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-auto min-w-52">
        {items.map((i) => (
          <DropdownMenuItem key={i.key} disabled={i.disabled} onSelect={i.run}>
            {i.label}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// Batida do relógio que esconde pulos de 1 h vencidos no inspetor.
// PERF: um render do inspetor por batida; 5 s basta para um prazo em minutos.
const SKIP_CLOCK_MS = 5_000;

function Inspector({ r }: { r: RankedView }) {
  const { lang, t } = useI18n();
  const choices = useChoices(r);
  const control = useBot((s) => s.data?.control);
  const pins = control?.pins.filter((p) => p.achievement === r.code) ?? [];
  const clockOffsetMs = useBot((s) => s.clockOffsetMs);
  // Relógio do bot (local + diferença medida), na mesma noção dos cartões da frota.
  const botNow = useNow(SKIP_CLOCK_MS) + clockOffsetMs;
  const skips = activeSkips(control?.skips.filter((s) => s.achievement === r.code) ?? [], botNow);
  const stat = (label: string, value: string) => (
    <div>
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="tabular-nums">{value}</dd>
    </div>
  );
  const eta = r.eta_seconds !== null && Number.isFinite(r.eta_seconds) ? `~${duration(r.eta_seconds, lang)}` : "—";

  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-[16px] font-semibold">{humanize(r.code)}</h2>
        <p className="text-[12px] text-muted-foreground">{t.planner.points(r.points)}</p>
        {r.blocked !== null && (
          <p className="mt-1 text-[12px] text-status-warning">{t.planner.blocked(blockReason(r.blocked, lang))}</p>
        )}
      </div>
      <dl className="flex flex-wrap gap-x-6 gap-y-2">
        {stat(t.planner.pointsPerHour, rate(r.points_per_hour, lang))}
        {stat(t.planner.eta, eta)}
        {stat(t.planner.assignees, r.assigned_to.join(", ") || t.planner.nobody)}
      </dl>
      <div className="flex flex-wrap gap-1.5">
        <ChoiceButton label={t.steering.pinTo} items={choices.pin} />
        <ChoiceButton label={t.steering.skipFor} items={choices.skip} />
      </div>
      {pins.length > 0 && (
        <Entries title={t.planner.activePins}>
          {pins.map((p) => (
            <li key={p.character} className="flex items-center justify-between gap-2">
              <span>
                {p.character} · {t.planner.objective(p.objective + 1)}
              </span>
              <SteeringButton
                label={`${t.steering.unpin} (${p.character})`}
                icon={<PinOff />}
                command={{ type: "unpin", character: p.character }}
              />
            </li>
          ))}
        </Entries>
      )}
      {skips.length > 0 && (
        <Entries title={t.planner.activeSkips}>
          {skips.map((s) => {
            const until = s.expires_at === null ? NaN : Date.parse(s.expires_at);
            return (
              <li key={`${s.character}:${s.objective}`} className="flex items-center justify-between gap-2">
                <span>
                  {s.character} · {t.planner.objective(s.objective + 1)} ·{" "}
                  {s.duration === "session"
                    ? t.planner.untilRestart
                    : t.planner.expiresAt(Number.isNaN(until) ? "—" : clockTime(until))}
                </span>
                <SteeringButton
                  label={`${t.steering.unskip} (${s.character})`}
                  icon={<RotateCcw />}
                  command={{ type: "unskip", character: s.character, achievement: r.code, objective: s.objective }}
                />
              </li>
            );
          })}
        </Entries>
      )}
      <Entries title={t.planner.objectives}>
        {r.objectives.map((o) => (
          <Objective key={o.index} o={o} />
        ))}
      </Entries>
    </div>
  );
}

function Entries({ title, children }: { title: string; children: React.ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id}>
      <h3 id={id} className="mb-1.5 text-[12px] font-medium text-muted-foreground">
        {title}
      </h3>
      <ul className="flex flex-col gap-1.5 text-[12px]">{children}</ul>
    </section>
  );
}

function Objective({ o }: { o: ObjectiveView }) {
  const { lang, t } = useI18n();
  // O pré-requisito é de quem o bot listou como executor (o único, nesse caso).
  const prerequisite = o.prerequisite === null ? null : unblockHeadline(o.prerequisite, o.executors[0] ?? "", lang);
  const done = o.total - o.remaining;
  return (
    <li className="rounded-lg border border-border bg-card px-3 py-2">
      <div className="flex items-baseline justify-between gap-3">
        <span className="font-medium">
          {o.work ? translateBot(o.work, lang) : t.planner.objective(o.index + 1)}
        </span>
        <span className="shrink-0 tabular-nums">
          {o.total > 0 ? t.planner.progress(integer(Math.max(0, done), lang), integer(o.total, lang)) : "—"}
        </span>
      </div>
      {prerequisite !== null && <p>{t.planner.prerequisite(prerequisite)}</p>}
      <p className="text-muted-foreground">
        {t.planner.executors}: {o.executors.join(", ") || t.planner.nobody}
      </p>
      {o.blocked !== null && <p className="text-status-warning">{t.planner.blocked(blockReason(o.blocked, lang))}</p>}
    </li>
  );
}
