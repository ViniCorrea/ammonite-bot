// Tela de Saúde: resumo operacional, estabilidade do supervisor, gráficos de cota/latência/erros
// e histórico de disparos do circuit-breaker.
import { AlertTriangle, ShieldAlert } from "lucide-react";
import { type JSX, useId, useMemo } from "react";
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { useNow } from "@/hooks/useNow";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { translateRole, useI18n, type Language } from "@/i18n";
import { characterStatus, type Tone } from "@/lib/fleet";
import { integer } from "@/lib/format";
import {
  errorSeries,
  latencySeries,
  rateSeries,
  tripsByCharacter,
  type ErrorBucketPoint,
  type LatencyPoint,
  type RatePoint,
} from "@/lib/health";
import { clockTime, rateLeftPct, uptime } from "@/lib/status";
import { cn } from "@/lib/utils";
import type { CircuitBreakerTrip } from "@/protocol/CircuitBreakerTrip";
import type { ErrorCount } from "@/protocol/ErrorCount";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

const RESTART_CAP = 5;
const ERROR_BUCKET_MS = 5 * 60_000;
const TOP_ERROR_CODES = 5;
const CHART_HEIGHT = 200;
const INITIAL_CHART_DIM = { width: 600, height: CHART_HEIGHT };
const RING = "focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring";

const VALUE = "text-[24px] leading-[30px] font-semibold tracking-[-0.025em] text-foreground tabular-nums";

const DOT: Record<Tone, string> = {
  good: "bg-status-good",
  neutral: "bg-muted-foreground/70",
  warning: "bg-status-warning",
  serious: "bg-status-serious",
  critical: "bg-status-critical",
};

const ERROR_BAR_COLORS = [
  "var(--color-status-critical)",
  "var(--color-status-warning)",
  "var(--color-status-serious)",
  "var(--color-act-fight)",
  "var(--color-act-gather)",
] as const;

const AXIS_TICK = { fontSize: 11, fill: "var(--muted-foreground)" };

export function Health(): JSX.Element | null {
  const data = useBot((s) => s.data);
  const hello = useBot((s) => s.hello);
  const conn = useBot((s) => s.conn);
  const offset = useBot((s) => s.clockOffsetMs);
  const botState = useBot((s) => s.data?.bot.state ?? "running");
  const openCharacter = useSettings((s) => s.openCharacter);
  const { lang, t } = useI18n();
  const reduced = useReducedMotionPref();

  const live = conn.phase === "live";
  // Relógio ao vivo para uptime, contagens regressivas do supervisor e janela de erros.
  const now = useNow(15_000, live);
  const botNow = now + offset;

  const samples = data?.health.samples;
  const feed = data?.feed;
  const trips = data?.health.circuit_breaker_trips;
  const errorsByCode = data?.health.errors_by_code;

  // PERF: memoiza séries derivadas para que o relógio de 15 s não recalcule amostras inalteradas.
  const ratePoints = useMemo(() => (samples ? rateSeries(samples) : []), [samples]);
  const { points: latencyPoints, stats: latencyStats } = useMemo(
    () => (samples ? latencySeries(samples) : { points: [], stats: { current: null, avg: null, p95: null, max: null } }),
    [samples],
  );

  // PERF: ancora a janela de 1 h no próximo minuto fechado (inclusive na virada exata) para não varrer
  // até 20 mil eventos a cada 15 s nem descartar erros recém-chegados no minuto corrente.
  const errorWindowAnchor = Math.floor(botNow / 60_000) * 60_000 + 60_000;
  const { points: errorPoints, codes: errorCodes } = useMemo(
    () => (feed ? errorSeries(feed, errorWindowAnchor, ERROR_BUCKET_MS) : { points: [], codes: [] }),
    [feed, errorWindowAnchor],
  );

  const tripMap = useMemo(() => (trips ? tripsByCharacter(trips) : {}), [trips]);

  // Ordena disparos do mais novo para o mais antigo; timestamps inválidos vão sempre para o fim (ordem transitiva).
  const recentTrips = useMemo(() => {
    if (!trips || trips.length === 0) return [];
    return trips.slice().sort((a, b) => {
      const ta = Date.parse(a.at);
      const tb = Date.parse(b.at);
      const aInvalid = Number.isNaN(ta);
      const bInvalid = Number.isNaN(tb);
      if (aInvalid && bInvalid) return 0;
      if (aInvalid) return 1;
      if (bInvalid) return -1;
      return tb - ta;
    });
  }, [trips]);

  // Códigos ordenados por total acumulado decrescente para a tabela de erros.
  const sortedErrors = useMemo(() => {
    if (!errorsByCode || errorsByCode.length === 0) return [];
    return errorsByCode
      .filter((e) => Number.isFinite(e.code) && Number.isFinite(e.count) && e.count > 0)
      .slice()
      .sort((a, b) => b.count - a.count || a.code - b.code);
  }, [errorsByCode]);

  // Limita o empilhamento de barras aos códigos mais frequentes da última hora para legibilidade.
  const chartErrorCodes = useMemo(() => {
    if (errorCodes.length <= TOP_ERROR_CODES) return errorCodes;
    const totals = new Map<number, number>();
    for (const code of errorCodes) totals.set(code, 0);
    for (const p of errorPoints) {
      for (const code of errorCodes) {
        const v = p[String(code)];
        if (typeof v === "number") totals.set(code, (totals.get(code) ?? 0) + v);
      }
    }
    return errorCodes
      .slice()
      .sort((a, b) => (totals.get(b) ?? 0) - (totals.get(a) ?? 0) || a - b)
      .slice(0, TOP_ERROR_CODES)
      .sort((a, b) => a - b);
  }, [errorCodes, errorPoints]);

  if (!data) return null;

  const { characters, health } = data;
  // "Bot no ar" conta desde o Start e só com a frota rodando, como a barra de status (o
  // `hello.started_at` é do processo, que fica no ar mesmo parado).
  const startedMs = data.bot.state === "running" ? Date.parse(data.bot.since) : NaN;
  const hasStart = Number.isFinite(startedMs);
  const currentLatency =
    health.latency_ms !== null && Number.isFinite(health.latency_ms) ? health.latency_ms : latencyStats.current;
  const minBudget = rateLeftPct(health.rate);
  const latestTrip = recentTrips[0] ?? null;
  const latestTripMs = latestTrip ? Date.parse(latestTrip.at) : NaN;
  const tripsTotal = Number.isFinite(health.circuit_breaker_total) ? health.circuit_breaker_total : 0;

  const hasAnyError = errorCodes.length > 0 || sortedErrors.length > 0;
  const totalCumulativeErrors = sortedErrors.reduce((sum, e) => sum + e.count, 0);

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-[1440px] flex-col gap-4 p-4">
        {/* Faixa de KPIs */}
        <section className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-border bg-border min-[900px]:grid-cols-4">
          <KpiCard
            label={t.health.uptime}
            caption={hasStart ? t.health.startedAt(clockTime(startedMs)) : undefined}
          >
            <span className={VALUE}>{hasStart ? uptime(botNow - startedMs, lang) : "—"}</span>
          </KpiCard>

          <KpiCard
            label={t.health.versions}
            caption={hello ? t.health.protocol(hello.protocol_version) : undefined}
          >
            {hello && (
              <span className="flex items-baseline gap-2">
                <span className={VALUE}>{hello.bot_version}</span>
                <span className="rounded-md bg-accent-track px-1.5 py-0.5 text-[11px] font-medium text-primary tabular-nums">
                  v{hello.protocol_version}
                </span>
              </span>
            )}
          </KpiCard>

          <KpiCard
            label={t.health.trips}
            caption={
              latestTrip
                ? t.health.latestTrip(
                    latestTrip.character,
                    Number.isFinite(latestTripMs) ? clockTime(latestTripMs) : "—",
                  )
                : t.health.noTripsShort
            }
          >
            <span
              data-testid="health-trips-total"
              className={cn(VALUE, tripsTotal > 0 && "text-status-warning")}
            >
              {integer(tripsTotal, lang)}
            </span>
          </KpiCard>

          <KpiCard
            label={t.health.latencyAndBudget}
            caption={
              latencyStats.p95 !== null || minBudget !== null ? (
                <span className="flex flex-wrap items-center gap-x-2 gap-y-0.5 tabular-nums">
                  {latencyStats.p95 !== null && <span>{t.health.p95Ms(integer(latencyStats.p95, lang))}</span>}
                  {latencyStats.p95 !== null && minBudget !== null && <span className="text-white/15">·</span>}
                  {minBudget !== null && (
                    <span className={cn(minBudget < 10 && "text-status-serious")}>
                      {t.health.budgetLeft(Math.floor(minBudget))}
                    </span>
                  )}
                </span>
              ) : undefined
            }
          >
            {currentLatency !== null && (
              <span className={VALUE}>{t.health.latencyMs(integer(currentLatency, lang))}</span>
            )}
          </KpiCard>
        </section>

        {/* Tabela de estabilidade do supervisor */}
        <section className="overflow-hidden rounded-xl border border-border bg-card shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]">
          <div className="flex items-center justify-between border-b border-border px-4 py-3">
            <h2 className="text-[13px] font-semibold text-foreground">{t.health.supervisorTitle}</h2>
            <span className="text-[12px] text-muted-foreground tabular-nums">{integer(characters.length, lang)}</span>
          </div>
          {characters.length === 0 ? (
            <p className="px-4 py-6 text-center text-[12.5px] text-muted-foreground">{t.health.noCharacters}</p>
          ) : (
            <div className="overflow-x-auto">
              <table aria-label={t.health.supervisorTitle} className="w-full border-collapse text-left text-[12.5px]">
                <thead>
                  <tr className="border-b border-border text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
                    <th className="px-4 py-2.5">{t.health.colCharacter}</th>
                    <th className="px-4 py-2.5">{t.health.colRole}</th>
                    <th className="px-4 py-2.5">{t.health.colState}</th>
                    <th className="px-4 py-2.5 text-right">{t.health.colRestarts}</th>
                    <th className="px-4 py-2.5 text-right">{t.health.colTrips}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {characters.map((c) => {
                    const status = characterStatus(c, botNow, lang, botState);
                    const restarts = Number.isFinite(c.supervisor.restarts_last_hour)
                      ? c.supervisor.restarts_last_hour
                      : 0;
                    const trip = tripMap[c.name];
                    const restartTone =
                      restarts >= RESTART_CAP
                        ? "text-status-critical font-medium"
                        : restarts >= 3
                          ? "text-status-warning font-medium"
                          : "text-muted-foreground";

                    return (
                      <tr key={c.name} className="transition-colors hover:bg-white/[0.02]">
                        <td className="px-4 py-2.5">
                          <button
                            type="button"
                            onClick={() => openCharacter(c.name)}
                            className={cn(
                              "rounded-sm font-medium text-foreground transition-colors hover:text-primary",
                              RING,
                            )}
                          >
                            {c.name}
                          </button>
                        </td>
                        <td className="px-4 py-2.5 text-muted-foreground">{translateRole(c.role, lang)}</td>
                        <td className="px-4 py-2.5">
                          <span className="inline-flex flex-wrap items-center gap-2">
                            <span className="inline-flex items-center gap-1.5">
                              <span aria-hidden className={cn("size-[7px] shrink-0 rounded-full", DOT[status.tone])} />
                              <span
                                className={cn(
                                  "tabular-nums",
                                  status.tone === "critical" && "text-status-critical",
                                  status.tone === "serious" && "text-status-serious",
                                  status.tone === "warning" && "text-status-warning",
                                )}
                              >
                                {status.label}
                              </span>
                            </span>
                            {c.stuck !== null && (
                              <span
                                title={c.stuck}
                                className="inline-flex items-center gap-1 rounded-full border border-status-warning/40 bg-status-warning/10 px-2 py-0.5 text-[11px] font-medium text-status-warning"
                              >
                                <AlertTriangle aria-hidden className="size-3" />
                                {t.steering.stuck}
                              </span>
                            )}
                          </span>
                        </td>
                        <td className="px-4 py-2.5 text-right">
                          <span className={cn("tabular-nums", restartTone)}>
                            {t.health.restartsOf(integer(restarts, lang), RESTART_CAP)}
                          </span>
                        </td>
                        <td className="px-4 py-2.5 text-right">
                          <span
                            title={trip?.lastReason}
                            className={cn("tabular-nums", trip ? "font-medium text-status-warning" : "text-muted-foreground")}
                          >
                            {integer(trip?.count ?? 0, lang)}
                          </span>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>

        {/* Gráficos de cota e latência */}
        <section className="grid grid-cols-1 gap-4 lg:grid-cols-2">
          <ChartCard
            title={t.health.rateTitle}
            headerRight={
              <span className="flex items-center gap-3 text-[11.5px] text-muted-foreground">
                <LegendDot color="var(--color-act-fight)" label={t.health.rateAction} />
                <LegendDot color="var(--color-act-gather)" label={t.health.rateData} />
              </span>
            }
          >
            {ratePoints.length < 2 ? (
              <ChartEmpty text={t.health.rateEmpty} />
            ) : (
              <div className="h-[200px] w-full">
                <ResponsiveContainer
                  width="100%"
                  height={CHART_HEIGHT}
                  minWidth={1}
                  initialDimension={INITIAL_CHART_DIM}
                >
                  <AreaChart data={ratePoints} margin={{ top: 8, right: 12, left: 0, bottom: 0 }}>
                    <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                    <XAxis dataKey="label" stroke="var(--border)" tick={AXIS_TICK} minTickGap={28} />
                    <YAxis
                      domain={[0, 100]}
                      ticks={[0, 25, 50, 75, 100]}
                      unit="%"
                      stroke="var(--border)"
                      tick={AXIS_TICK}
                      width={42}
                    />
                    <ReferenceLine
                      y={10}
                      stroke="var(--color-status-warning)"
                      strokeDasharray="4 4"
                      ifOverflow="extendDomain"
                    />
                    <Tooltip
                      content={(props) => (
                        <RateTooltip
                          active={props.active}
                          point={props.payload?.[0]?.payload as RatePoint | undefined}
                          lang={lang}
                        />
                      )}
                    />
                    <Area
                      type="monotone"
                      dataKey="actionLeftPct"
                      name={t.health.rateAction}
                      stroke="var(--color-act-fight)"
                      fill="var(--color-act-fight)"
                      fillOpacity={0.14}
                      strokeWidth={1.75}
                      dot={false}
                      connectNulls
                      isAnimationActive={!reduced}
                    />
                    <Area
                      type="monotone"
                      dataKey="dataLeftPct"
                      name={t.health.rateData}
                      stroke="var(--color-act-gather)"
                      fill="var(--color-act-gather)"
                      fillOpacity={0.12}
                      strokeWidth={1.75}
                      dot={false}
                      connectNulls
                      isAnimationActive={!reduced}
                    />
                  </AreaChart>
                </ResponsiveContainer>
              </div>
            )}
          </ChartCard>

          <ChartCard
            title={t.health.latencyTitle}
            headerRight={
              latencyStats.p95 !== null && latencyStats.avg !== null ? (
                <span className="flex items-center gap-2.5 text-[11.5px] text-muted-foreground tabular-nums">
                  <span>{t.health.avgMs(integer(latencyStats.avg, lang))}</span>
                  <span className="text-white/15">·</span>
                  <span>{t.health.p95Ms(integer(latencyStats.p95, lang))}</span>
                  {latencyStats.max !== null && (
                    <>
                      <span className="text-white/15">·</span>
                      <span>{t.health.maxMs(integer(latencyStats.max, lang))}</span>
                    </>
                  )}
                </span>
              ) : undefined
            }
          >
            {latencyPoints.length < 2 ? (
              <ChartEmpty text={t.health.latencyEmpty} />
            ) : (
              <div className="h-[200px] w-full">
                <ResponsiveContainer
                  width="100%"
                  height={CHART_HEIGHT}
                  minWidth={1}
                  initialDimension={INITIAL_CHART_DIM}
                >
                  <AreaChart data={latencyPoints} margin={{ top: 8, right: 12, left: 0, bottom: 0 }}>
                    <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                    <XAxis dataKey="label" stroke="var(--border)" tick={AXIS_TICK} minTickGap={28} />
                    <YAxis stroke="var(--border)" tick={AXIS_TICK} width={48} unit=" ms" />
                    <Tooltip
                      content={(props) => (
                        <LatencyTooltip
                          active={props.active}
                          point={props.payload?.[0]?.payload as LatencyPoint | undefined}
                          lang={lang}
                        />
                      )}
                    />
                    <Area
                      type="monotone"
                      dataKey="latencyMs"
                      name={t.health.latencyTitle}
                      stroke="var(--color-act-fight)"
                      fill="var(--color-act-fight)"
                      fillOpacity={0.16}
                      strokeWidth={1.75}
                      dot={false}
                      isAnimationActive={!reduced}
                    />
                  </AreaChart>
                </ResponsiveContainer>
              </div>
            )}
          </ChartCard>
        </section>

        {/* Erros da API ao longo do tempo + tabela acumulada */}
        <section className="overflow-hidden rounded-xl border border-border bg-card shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-3">
            <div className="flex items-baseline gap-2.5">
              <h2 className="text-[13px] font-semibold text-foreground">{t.health.errorsTitle}</h2>
              {hasAnyError && <span className="text-[11.5px] text-muted-foreground">{t.health.errorsOverTime}</span>}
            </div>
            {hasAnyError && (
              <div className="flex flex-wrap items-center gap-3 text-[11.5px] text-muted-foreground tabular-nums">
                {chartErrorCodes.map((code, idx) => (
                  <LegendDot
                    key={code}
                    color={ERROR_BAR_COLORS[idx % ERROR_BAR_COLORS.length]}
                    label={String(code)}
                  />
                ))}
                {totalCumulativeErrors > 0 && (
                  <span>{t.health.errorsTotal(integer(totalCumulativeErrors, lang))}</span>
                )}
              </div>
            )}
          </div>

          {!hasAnyError ? (
            <div className="px-4 py-8 text-center text-[12.5px] text-muted-foreground">{t.health.errorsEmpty}</div>
          ) : (
            <div className="grid grid-cols-1 divide-y divide-border lg:grid-cols-[1.6fr_1fr] lg:divide-x lg:divide-y-0">
              <div className="p-4">
                {chartErrorCodes.length === 0 ? (
                  <ChartEmpty text={t.health.errorsLastHourEmpty} />
                ) : (
                  <div className="h-[200px] w-full">
                    <ResponsiveContainer
                      width="100%"
                      height={CHART_HEIGHT}
                      minWidth={1}
                      initialDimension={INITIAL_CHART_DIM}
                    >
                      <BarChart data={errorPoints} margin={{ top: 8, right: 12, left: 0, bottom: 0 }}>
                        <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                        <XAxis dataKey="label" stroke="var(--border)" tick={AXIS_TICK} />
                        <YAxis allowDecimals={false} stroke="var(--border)" tick={AXIS_TICK} width={34} />
                        <Tooltip
                          content={(props) => (
                            <ErrorTooltip
                              active={props.active}
                              point={props.payload?.[0]?.payload as ErrorBucketPoint | undefined}
                              codes={chartErrorCodes}
                              lang={lang}
                            />
                          )}
                        />
                        {chartErrorCodes.map((code, idx) => (
                          <Bar
                            key={code}
                            dataKey={String(code)}
                            stackId="errors"
                            fill={ERROR_BAR_COLORS[idx % ERROR_BAR_COLORS.length]}
                            radius={idx === chartErrorCodes.length - 1 ? [3, 3, 0, 0] : [0, 0, 0, 0]}
                            isAnimationActive={!reduced}
                          />
                        ))}
                      </BarChart>
                    </ResponsiveContainer>
                  </div>
                )}
              </div>

              <div className="flex flex-col">
                <div className="border-b border-border/60 px-4 py-2 text-[11.5px] font-medium text-muted-foreground">
                  {t.health.errorsCumulativeTitle}
                </div>
                <CumulativeErrorsTable errors={sortedErrors} lang={lang} />
              </div>
            </div>
          )}
        </section>

        {/* Disparos recentes do circuit-breaker */}
        <section className="overflow-hidden rounded-xl border border-border bg-card shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]">
          <div className="flex items-center justify-between border-b border-border px-4 py-3">
            <h2 className="flex items-center gap-2 text-[13px] font-semibold text-foreground">
              <ShieldAlert aria-hidden className="size-4 text-muted-foreground" />
              {t.health.tripsTitle}
            </h2>
            <span className="text-[12px] text-muted-foreground tabular-nums">{integer(tripsTotal, lang)}</span>
          </div>
          {recentTrips.length === 0 ? (
            <p className="px-4 py-6 text-center text-[12.5px] text-muted-foreground">{t.health.tripsEmpty}</p>
          ) : (
            <ul className="divide-y divide-border/60">
              {recentTrips.map((trip, idx) => (
                <TripRow
                  key={`${trip.at}-${trip.character}-${idx}`}
                  trip={trip}
                  onSelectCharacter={openCharacter}
                />
              ))}
            </ul>
          )}
        </section>
      </div>
    </div>
  );
}

function KpiCard({
  label,
  caption,
  children,
}: {
  label: string;
  caption?: React.ReactNode;
  children: React.ReactNode;
}) {
  const id = useId();
  const { t } = useI18n();
  const missing = children === false || children === null || children === undefined;
  return (
    <div
      role="group"
      aria-labelledby={id}
      className="flex min-w-0 flex-col bg-card px-4 pt-3.5 pb-3 shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]"
    >
      <span id={id} className="truncate text-[12px] font-medium text-muted-foreground">
        {label}
      </span>
      <div className="mt-2 flex min-h-[30px] items-end justify-between gap-3">
        {missing ? <span className={cn(VALUE, "text-muted-foreground")}>—</span> : children}
      </div>
      <div className="mt-1.5 flex min-h-[18px] items-center text-[12px] text-muted-foreground">
        {caption === undefined ? <span>{t.fleet.waiting}</span> : caption}
      </div>
    </div>
  );
}

function ChartCard({
  title,
  headerRight,
  children,
}: {
  title: string;
  headerRight?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <div className="flex flex-col overflow-hidden rounded-xl border border-border bg-card shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-3">
        <h2 className="text-[13px] font-semibold text-foreground">{title}</h2>
        {headerRight}
      </div>
      <div className="p-4">{children}</div>
    </div>
  );
}

function ChartEmpty({ text }: { text: string }) {
  return (
    <div className="grid h-[200px] place-items-center rounded-lg border border-dashed border-border/80 bg-background/40 px-4 text-center text-[12.5px] text-muted-foreground">
      {text}
    </div>
  );
}

function LegendDot({ color, label }: { color: string; label: string }) {
  return (
    <span className="inline-flex items-center gap-1.5">
      <span aria-hidden className="size-2 shrink-0 rounded-full" style={{ backgroundColor: color }} />
      <span>{label}</span>
    </span>
  );
}

function RateTooltip({ active, point, lang }: { active?: boolean; point?: RatePoint; lang: Language }) {
  const { t } = useI18n();
  if (!active || !point) return null;
  return (
    <div className="rounded-lg border border-border bg-popover px-3 py-2 text-[12px] text-popover-foreground shadow-md tabular-nums">
      <div className="mb-1.5 font-medium text-muted-foreground">{point.label}</div>
      {point.actionLeftPct !== null && point.actionUsed !== null && point.actionLimit !== null && (
        <div className="flex items-center justify-between gap-4">
          <LegendDot color="var(--color-act-fight)" label={t.health.rateAction} />
          <span>
            {Math.floor(point.actionLeftPct)}% ({t.health.rateUsedLimit(integer(point.actionUsed, lang), integer(point.actionLimit, lang))})
          </span>
        </div>
      )}
      {point.dataLeftPct !== null && point.dataUsed !== null && point.dataLimit !== null && (
        <div className="mt-0.5 flex items-center justify-between gap-4">
          <LegendDot color="var(--color-act-gather)" label={t.health.rateData} />
          <span>
            {Math.floor(point.dataLeftPct)}% ({t.health.rateUsedLimit(integer(point.dataUsed, lang), integer(point.dataLimit, lang))})
          </span>
        </div>
      )}
    </div>
  );
}

function LatencyTooltip({ active, point, lang }: { active?: boolean; point?: LatencyPoint; lang: Language }) {
  const { t } = useI18n();
  if (!active || !point) return null;
  return (
    <div className="rounded-lg border border-border bg-popover px-3 py-2 text-[12px] text-popover-foreground shadow-md tabular-nums">
      <div className="mb-1 font-medium text-muted-foreground">{point.label}</div>
      <div className="font-medium text-foreground">{t.health.latencyMs(integer(point.latencyMs, lang))}</div>
    </div>
  );
}

function ErrorTooltip({
  active,
  point,
  codes,
  lang,
}: {
  active?: boolean;
  point?: ErrorBucketPoint;
  codes: number[];
  lang: Language;
}) {
  const { t } = useI18n();
  if (!active || !point) return null;
  return (
    <div className="rounded-lg border border-border bg-popover px-3 py-2 text-[12px] text-popover-foreground shadow-md tabular-nums">
      <div className="mb-1 flex items-center justify-between gap-4">
        <span className="font-medium text-muted-foreground">{point.label}</span>
        <span>{t.health.errorsTotal(integer(point.total, lang))}</span>
      </div>
      {codes.map((code, idx) => {
        const val = point[String(code)];
        if (typeof val !== "number" || val <= 0) return null;
        return (
          <div key={code} className="flex items-center justify-between gap-4">
            <LegendDot color={ERROR_BAR_COLORS[idx % ERROR_BAR_COLORS.length]} label={String(code)} />
            <span>{integer(val, lang)}</span>
          </div>
        );
      })}
    </div>
  );
}

function CumulativeErrorsTable({ errors, lang }: { errors: ErrorCount[]; lang: Language }) {
  const { t } = useI18n();
  if (errors.length === 0) {
    return <p className="px-4 py-6 text-center text-[12px] text-muted-foreground">{t.health.errorsEmpty}</p>;
  }
  return (
    <div className="max-h-[216px] overflow-y-auto">
      <table aria-label={t.health.errorsCumulativeAria} className="w-full border-collapse text-left text-[12.5px]">
        <thead>
          <tr className="border-b border-border/60 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
            <th className="px-4 py-2">{t.health.colCode}</th>
            <th className="px-4 py-2 text-right">{t.health.colCount}</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border/50">
          {errors.map((e) => (
            <tr key={e.code}>
              <td className="px-4 py-1.5 font-mono text-[12px] text-status-critical tabular-nums">{e.code}</td>
              <td className="px-4 py-1.5 text-right text-foreground tabular-nums">{integer(e.count, lang)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function TripRow({
  trip,
  onSelectCharacter,
}: {
  trip: CircuitBreakerTrip;
  onSelectCharacter(name: string): void;
}) {
  const ms = Date.parse(trip.at);
  const timeText = Number.isFinite(ms) ? clockTime(ms) : "—";
  return (
    <li className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5 text-[12.5px]">
      <time className="w-[62px] shrink-0 text-[11.5px] text-muted-foreground tabular-nums">{timeText}</time>
      <button
        type="button"
        onClick={() => onSelectCharacter(trip.character)}
        className={cn(
          "shrink-0 rounded-[5px] border border-white/[0.08] px-1.5 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:border-primary/50 hover:text-primary",
          RING,
        )}
      >
        {trip.character}
      </button>
      <span data-selectable className="min-w-0 flex-1 break-words text-muted-foreground">
        {trip.reason}
      </span>
    </li>
  );
}
