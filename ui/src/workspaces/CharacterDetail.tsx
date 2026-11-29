// Detalhe de um personagem: cabeçalho com os controles, objetivo e explicações à esquerda,
// atividade, equipamento e habilidades à direita. ↑/↓ troca de personagem; Esc volta à Frota.
import { ArrowLeft, Check, LoaderCircle, Pause, Pin, PinOff, Play, RotateCcw, SkipForward, TriangleAlert, X } from "lucide-react";
import { motion, useAnimate } from "motion/react";
import { useEffect, useId, useRef, useState } from "react";
import { SplitPane } from "@/components/shell/SplitPane";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { CooldownRing } from "@/components/viz/CooldownRing";
import { Meter } from "@/components/viz/Meter";
import { ProgressBar } from "@/components/viz/ProgressBar";
import { useNow } from "@/hooks/useNow";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { translateBot, translateRole, useI18n } from "@/i18n";
import { characterStatus, goalSummary } from "@/lib/fleet";
import { humanize, integer, readable } from "@/lib/format";
import { clockTime } from "@/lib/status";
import { nextSteps, whySentences } from "@/lib/why";
import type { CharacterView } from "@/protocol/CharacterView";
import { useSettings } from "@/state/settings";
import { commandKey, runSteeringCommand, useSteering, type SteeringCommand } from "@/state/steering";
import { useBot } from "@/state/store";

const ACTIVITY_SHOWN = 50;
/** Onde as setas e o Esc já têm dono. */
const OWNS_KEYS = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="menu"], [role="dialog"], [role="radiogroup"]';

function backToFleet(name: string) {
  const s = useSettings.getState();
  // A Frota põe o foco do teclado no cartão de onde se veio.
  s.focusCharacter(name);
  s.openCharacter(null);
}

function useDetailKeys(name: string) {
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (useSettings.getState().paletteOpen) return;
      if (e.target instanceof Element && e.target.closest(OWNS_KEYS)) return;
      if (e.key === "Escape") {
        e.preventDefault();
        backToFleet(name);
        return;
      }
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      // PERF: lê a lista só na hora da tecla; são cinco nomes.
      const names = useBot.getState().data?.characters.map((c) => c.name) ?? [];
      const at = names.indexOf(name);
      if (at === -1) return;
      e.preventDefault();
      const next = names[at + (e.key === "ArrowDown" ? 1 : -1)];
      if (next !== undefined) useSettings.getState().openCharacter(next);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [name]);
}

export function CharacterDetail({ name }: { name: string }) {
  // PERF: busca linear a cada evento; o redutor preserva o objeto dos personagens que não mudaram.
  const c = useBot((s) => s.data?.characters.find((c) => c.name === name));
  const { t } = useI18n();
  const root = useRef<HTMLElement>(null);
  useDetailKeys(name);
  // O cartão que tinha o foco saiu da tela: o foco vem para cá em vez de se perder no body.
  useEffect(() => {
    if (document.activeElement === document.body) root.current?.focus();
  }, [name]);

  if (!c) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3">
        <p className="text-muted-foreground">{t.detail.notFound}</p>
        <Button variant="outline" size="sm" onClick={() => backToFleet(name)}>
          <ArrowLeft />
          {t.detail.back}
        </Button>
      </div>
    );
  }

  return (
    <section
      ref={root}
      tabIndex={-1}
      aria-label={c.name}
      className="flex h-full min-h-0 flex-col focus-visible:outline-2 focus-visible:outline-solid focus-visible:-outline-offset-2 focus-visible:outline-ring"
    >
      {/* `key`: o estado dos botões (recusa) não passa de um personagem para outro. */}
      <Header key={c.name} c={c} />
      <div className="min-h-0 flex-1">
        {/* `key` reinicia a rolagem dos painéis ao trocar de personagem. */}
        <SplitPane
          key={c.name}
          id="detail"
          label={t.detail.resizeAria}
          defaultPct={58}
          left={
            <div className="flex flex-col gap-3 p-4">
              <GoalCard c={c} />
              <WhyCard c={c} />
              <NextCard c={c} />
            </div>
          }
          right={
            <div className="flex flex-col gap-3 p-4">
              <ActivityCard name={c.name} />
              <GearCards c={c} />
            </div>
          }
        />
      </div>
    </section>
  );
}

function Header({ c }: { c: CharacterView }) {
  const { lang, t } = useI18n();
  const anchor = useBot((s) => s.data?.cooldowns[c.name]);
  const live = useBot((s) => s.conn.phase === "live");
  const clockOffsetMs = useBot((s) => s.clockOffsetMs);
  const running = c.supervisor.state === "running";
  const counting = c.supervisor.state === "sleeping" && c.supervisor.next_restart_at !== null;
  const now = useNow(1_000, counting && live);
  const known = c.loaded;
  const hpKnown = known && c.max_hp > 0 && Number.isFinite(c.hp);
  const ratio = hpKnown ? c.hp / c.max_hp : 0;
  const stat = (label: string, value: string) => (
    <div className="min-w-0">
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="tabular-nums">{value}</dd>
    </div>
  );

  return (
    <header className="flex flex-wrap items-center gap-x-6 gap-y-3 border-b border-border px-4 py-3">
      <div className="flex items-center gap-3">
        <CooldownRing anchor={anchor} frozen={!live || !running || !known} size={52} />
        <div>
          <h2 className="text-[16px] leading-5 font-semibold">{c.name}</h2>
          <p className="text-[12px] text-muted-foreground">
            {translateRole(c.role, lang)} · {t.fleet.level(known && c.level > 0 ? c.level : null)} ·{" "}
            {characterStatus(c, now + clockOffsetMs, lang).label}
          </p>
        </div>
      </div>
      <dl className="flex flex-wrap items-start gap-x-5 gap-y-2">
        <div className="w-28">
          <dt className="text-[11px] text-muted-foreground">{t.detail.hp}</dt>
          <dd className="tabular-nums">{hpKnown ? `${integer(c.hp, lang)} / ${integer(c.max_hp, lang)}` : "—"}</dd>
          {hpKnown && (
            <Meter
              value={c.hp}
              max={c.max_hp}
              label={t.detail.hp}
              tone={ratio < 0.3 ? "critical" : ratio < 0.6 ? "warning" : "good"}
            />
          )}
        </div>
        {stat("(x, y)", known ? t.detail.position(c.x, c.y) : "—")}
        {stat(t.detail.gold, known ? integer(c.gold, lang) : "—")}
        {stat(
          t.detail.inventory,
          known && c.inventory_max > 0 ? `${integer(c.inventory_used, lang)} / ${integer(c.inventory_max, lang)}` : "—",
        )}
      </dl>
      <Controls c={c} />
    </header>
  );
}

function Controls({ c }: { c: CharacterView }) {
  const { t } = useI18n();
  const character = c.name;
  const paused = useBot((s) => s.data?.control.paused.includes(character) ?? false);
  const pinned = useBot((s) => s.data?.control.pins.some((p) => p.character === character) ?? false);
  const ranked = useBot((s) => s.data?.planner.ranked);
  const live = useBot((s) => s.conn.phase === "live");
  const st = t.steering;
  const goal = c.goal;

  return (
    <div role="group" aria-label={t.detail.controlsAria} className="ml-auto flex flex-wrap gap-1.5">
      <Control
        label={paused ? st.resume : st.pause}
        icon={paused ? <Play /> : <Pause />}
        command={{ type: paused ? "resume" : "pause", character }}
      />
      <Control
        label={st.skip}
        icon={<SkipForward />}
        title={`${st.skipCurrent} · ${st.skipOneHour}`}
        disabled={!goal}
        command={
          goal
            ? { type: "skip", character, achievement: goal.achievement, objective: goal.objective, duration: "one_hour" }
            : null
        }
      />
      {pinned ? (
        <Control label={st.unpin} icon={<PinOff />} command={{ type: "unpin", character }} />
      ) : (
        <PinMenu character={character} ranked={ranked ?? []} live={live} />
      )}
      <Control label={st.auto} icon={<RotateCcw />} title={st.autoMode} command={{ type: "auto", character }} />
    </div>
  );
}

/** Roda um comando e chacoalha o botão (`scope`) se o bot recusar. */
function useRefusalShake() {
  const reduced = useReducedMotionPref();
  const [scope, animate] = useAnimate<HTMLSpanElement>();
  const [refused, setRefused] = useState(false);
  const run = async (command: SteeringCommand) => {
    // Clique repetido com o mesmo comando em andamento também resolve `false`: não é recusa.
    if (useSteering.getState().pending[commandKey(command)]) return;
    const ok = await runSteeringCommand(command);
    setRefused(!ok);
    // Com movimento reduzido fica parado; o aviso de erro já diz o que houve.
    if (!ok && !reduced && scope.current) void animate(scope.current, { x: [0, -4, 4, -3, 3, 0] }, { duration: 0.3 });
  };
  return { scope, refused, run, tap: reduced ? undefined : { scale: 0.96 } };
}

function Control({
  label,
  icon,
  title,
  command,
  disabled = false,
}: {
  label: string;
  icon: React.ReactNode;
  title?: string;
  command: SteeringCommand | null;
  disabled?: boolean;
}) {
  const { t } = useI18n();
  const live = useBot((s) => s.conn.phase === "live");
  const pending = useSteering((s) => (command ? s.pending[commandKey(command)] === true : false));
  const { scope, refused, run, tap } = useRefusalShake();

  return (
    <motion.span ref={scope} whileTap={tap} className="inline-flex">
      <Button
        size="sm"
        variant="outline"
        disabled={!live || disabled}
        aria-busy={pending || undefined}
        data-refused={refused ? "" : undefined}
        title={live ? title : t.steering.disconnectedHint}
        onClick={() => command && void run(command)}
      >
        {pending ? <LoaderCircle aria-hidden className="animate-spin" /> : icon}
        {label}
      </Button>
    </motion.span>
  );
}

function PinMenu({
  character,
  ranked,
  live,
}: {
  character: string;
  ranked: { code: string; blocked: string | null }[];
  live: boolean;
}) {
  const { t } = useI18n();
  const pending = useSteering((s) => s.pending[`pin:${character}`] === true);
  const { scope, refused, run, tap } = useRefusalShake();
  return (
    <motion.span ref={scope} whileTap={tap} className="inline-flex">
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            size="sm"
            variant="outline"
            disabled={!live || ranked.length === 0}
            aria-busy={pending || undefined}
            data-refused={refused ? "" : undefined}
            title={live ? t.steering.pinFor : t.steering.disconnectedHint}
          >
            {pending ? <LoaderCircle aria-hidden className="animate-spin" /> : <Pin />}
            {t.steering.pinEllipsis}
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="max-h-72 w-64">
          {/* PERF: o ranking inteiro vira itens só com o menu aberto; algumas centenas no pior caso. */}
          {ranked.map((r) => (
            <DropdownMenuItem
              key={r.code}
              // O menu pode ter ficado aberto enquanto a conexão caiu.
              disabled={!live}
              onSelect={() => void run({ type: "pin", character, achievement: r.code, objective: null })}
            >
              <span className="truncate">{humanize(r.code)}</span>
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
    </motion.span>
  );
}

function Card({ title, aside, children }: { title: string; aside?: React.ReactNode; children: React.ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="rounded-xl border border-border bg-card px-4 py-3">
      <header className="mb-2 flex items-center justify-between gap-2">
        <h3 id={id} className="text-[12px] font-medium text-muted-foreground">
          {title}
        </h3>
        {aside}
      </header>
      {children}
    </section>
  );
}

const Badge = ({ children }: { children: React.ReactNode }) => (
  <span className="rounded-[5px] border border-white/[0.08] px-1.5 text-[10.5px] leading-[15px] text-muted-foreground">
    {children}
  </span>
);

function GoalCard({ c }: { c: CharacterView }) {
  const { lang, t } = useI18n();
  const goal = goalSummary(c, lang);
  const badge = c.goal && (c.goal.source === "pinned" ? t.steering.pinnedBadge : t.steering.autoBadge);
  return (
    <>
      {c.stuck !== null && (
        <div role="status" className="flex gap-2 rounded-lg border border-status-warning/40 bg-status-warning/10 px-3 py-2">
          <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-status-warning" />
          <div className="min-w-0">
            <p className="font-medium text-status-warning">{t.detail.stuckTitle}</p>
            <p data-selectable className="break-words">
              {c.stuck}
            </p>
          </div>
        </div>
      )}
      <Card title={t.detail.currentGoal} aside={badge && <Badge>{badge}</Badge>}>
        <p className="text-[14px] font-medium">{goal.headline}</p>
        {goal.sub && <p className="text-[12px] text-muted-foreground">{goal.sub}</p>}
        <ProgressBar
          value={goal.progress}
          indeterminate={c.goal !== null}
          label={t.fleet.goalProgressAria(c.name)}
          className="mt-2"
        />
        {c.goal && (
          <p className="mt-2 text-[12px] text-muted-foreground tabular-nums">
            {[goal.progressLabel, goal.eta].filter((p) => p !== null).join(" · ")}
          </p>
        )}
      </Card>
    </>
  );
}

function WhyCard({ c }: { c: CharacterView }) {
  const { lang, t } = useI18n();
  const lines = whySentences(c.goal?.why ?? null, lang);
  return (
    <Card title={t.detail.whyTitle}>
      {lines.length === 0 ? (
        <p className="text-muted-foreground">{t.detail.whyUnavailable}</p>
      ) : (
        lines.map((line) => <p key={line}>{line}</p>)
      )}
    </Card>
  );
}

function NextCard({ c }: { c: CharacterView }) {
  const { lang, t } = useI18n();
  return (
    <Card title={t.detail.nextTitle} aside={<Badge>{t.detail.estimate}</Badge>}>
      {nextSteps(c, lang).map((line) => (
        <p key={line}>{line}</p>
      ))}
    </Card>
  );
}

function ActivityCard({ name }: { name: string }) {
  const { lang, t } = useI18n();
  const activity = useBot((s) => s.data?.activity);
  // PERF: filtra e copia a atividade inteira (até 5000 itens) a cada evento do bot. Memorizar não
  // ajuda, a lista muda junto; um índice por personagem na loja ajudaria se isso pesasse.
  const items = (activity ?? [])
    .flatMap((e) => (e.payload.kind === "StepFinished" && e.payload.character === name ? [{ ...e, payload: e.payload }] : []))
    .slice(-ACTIVITY_SHOWN)
    .reverse();
  return (
    <Card title={t.detail.activity}>
      {items.length === 0 ? (
        <p className="text-muted-foreground">{t.detail.noActivity}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {items.map(({ seq, at, payload }) => {
            const time = Date.parse(at);
            const Icon = payload.ok ? Check : X;
            return (
              <li key={seq} className="flex items-start gap-2 text-[12px]">
                <Icon
                  aria-hidden
                  className={`mt-0.5 size-3.5 shrink-0 ${payload.ok ? "text-status-good" : "text-status-critical"}`}
                />
                <div className="min-w-0 flex-1">
                  <p className="break-words">
                    {translateBot(payload.step.label, lang)}
                    <span className="sr-only">, {payload.ok ? t.detail.ok : t.detail.failed}</span>
                  </p>
                  {!payload.ok && (
                    <p data-selectable className="break-words text-muted-foreground">
                      {[payload.error_code, payload.message].filter((p) => p !== null).join(" · ")}
                    </p>
                  )}
                </div>
                <time className="shrink-0 text-muted-foreground tabular-nums">
                  {Number.isNaN(time) ? "—" : clockTime(time)}
                </time>
              </li>
            );
          })}
        </ul>
      )}
    </Card>
  );
}

function GearCards({ c }: { c: CharacterView }) {
  const { t } = useI18n();
  const rows = (list: [string, string][]) => (
    <dl className="grid grid-cols-[repeat(auto-fill,minmax(130px,1fr))] gap-x-4 gap-y-1 text-[12px]">
      {list.map(([key, value]) => (
        <div key={key} className="flex min-w-0 justify-between gap-2">
          <dt className="truncate text-muted-foreground">{readable(key)}</dt>
          <dd className="truncate tabular-nums">{value}</dd>
        </div>
      ))}
    </dl>
  );
  const worn = c.equipment.filter((e) => e.code !== "");
  return (
    <>
      <Card title={t.detail.equipment}>
        {worn.length === 0 ? (
          <p className="text-muted-foreground">{c.loaded ? t.detail.noEquipment : "—"}</p>
        ) : (
          rows(worn.map((e) => [e.slot, readable(e.code)]))
        )}
      </Card>
      <Card title={t.detail.skills}>
        {c.skills.length === 0 ? (
          <p className="text-muted-foreground">{t.detail.noSkills}</p>
        ) : (
          rows(c.skills.map((s) => [s.name, String(s.level)]))
        )}
      </Card>
    </>
  );
}
