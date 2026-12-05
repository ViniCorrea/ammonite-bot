// Ouro total ao longo do tempo (uma série, um eixo), com as vendas (▲) e compras (▼) em cima.
import { useMemo, useState } from "react";
import { CartesianGrid, ComposedChart, Line, ResponsiveContainer, Scatter, Tooltip, XAxis, YAxis } from "recharts";
import { useI18n } from "@/i18n";
import { humanize, integer } from "@/lib/format";
import { goldMarkers, goldSeries, type GoldMarker, type GoldRange } from "@/lib/economy";
import { cn } from "@/lib/utils";
import type { EconomyView } from "@/protocol/EconomyView";
import { Empty, Panel, shortTime } from "./parts";

const RANGES: GoldRange[] = ["day", "week", "all"];
const HEIGHT = 240;
const AXIS_TICK = { fontSize: 11, fill: "var(--muted-foreground)" };
const IN = "var(--color-status-good)";
const OUT = "var(--color-status-warning)";

export function GoldChart({ economy, now }: { economy: EconomyView; now: number }) {
  const { lang, t } = useI18n();
  const [range, setRange] = useState<GoldRange>("week");
  // PERF: o relógio de 30 s refaz as séries; são ≤ 500 pontos.
  const series = useMemo(() => goldSeries(economy, range, now), [economy, range, now]);
  const markers = useMemo(() => goldMarkers(economy.trades, series), [economy.trades, series]);
  const time = (ms: number) => shortTime(new Date(ms).toISOString(), lang);

  return (
    <Panel
      title={t.economy.chart}
      right={
        <div className="flex flex-wrap items-center gap-3 text-[11.5px] text-muted-foreground">
          <span>
            <span aria-hidden style={{ color: IN }}>▲</span> {t.economy.markerIn}
          </span>
          <span>
            <span aria-hidden style={{ color: OUT }}>▼</span> {t.economy.markerOut}
          </span>
          <span className="flex rounded-lg border border-border p-0.5">
            {RANGES.map((r) => (
              <button
                key={r}
                type="button"
                aria-pressed={range === r}
                onClick={() => setRange(r)}
                className={cn(
                  "rounded-md px-2 py-0.5 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring",
                  range === r ? "bg-white/[0.07] text-foreground" : "hover:text-foreground",
                )}
              >
                {t.economy.range[r]}
              </button>
            ))}
          </span>
        </div>
      }
    >
      {series.length < 2 ? (
        <Empty text={t.economy.chartEmpty} />
      ) : (
        <div className="p-4">
          <ResponsiveContainer width="100%" height={HEIGHT} initialDimension={{ width: 600, height: HEIGHT }}>
            <ComposedChart data={series} margin={{ top: 8, right: 8, bottom: 0, left: 0 }}>
              <CartesianGrid vertical={false} stroke="var(--color-border)" />
              <XAxis dataKey="t" type="number" domain={["dataMin", "dataMax"]} tickFormatter={time} tick={AXIS_TICK} tickLine={false} axisLine={false} minTickGap={48} />
              <YAxis domain={["auto", "auto"]} tickFormatter={(v: number) => integer(v, lang)} tick={AXIS_TICK} tickLine={false} axisLine={false} width={56} />
              <Tooltip
                isAnimationActive={false}
                content={({ active, payload }) => {
                  const p = active ? (payload?.[0]?.payload as { t: number; total: number; trade?: GoldMarker["trade"] } | undefined) : undefined;
                  if (!p) return null;
                  return (
                    <div className="rounded-lg border border-border bg-popover px-3 py-2 text-[12px] shadow-md">
                      <div className="text-muted-foreground">{time(p.t)}</div>
                      <div className="font-medium text-foreground">
                        {t.economy.goldSeries}: {integer(p.total, lang)}
                      </div>
                      {p.trade && (
                        <div className="text-muted-foreground">
                          {t.economy.kind[p.trade.kind]} {humanize(p.trade.code ?? "")} · {integer(p.trade.total, lang)}
                        </div>
                      )}
                    </div>
                  );
                }}
              />
              <Line type="stepAfter" dataKey="total" stroke="var(--primary)" strokeWidth={2} dot={false} isAnimationActive={false} />
              <Scatter data={markers.filter((m) => m.side === "in")} dataKey="total" shape={<Triangle up />} isAnimationActive={false} />
              <Scatter data={markers.filter((m) => m.side === "out")} dataKey="total" shape={<Triangle />} isAnimationActive={false} />
            </ComposedChart>
          </ResponsiveContainer>
        </div>
      )}
    </Panel>
  );
}

// Forma E cor distinguem venda de compra; o anel na cor do cartão separa do traço.
function Triangle({ cx, cy, up }: { cx?: number; cy?: number; up?: boolean }) {
  if (cx === undefined || cy === undefined) return null;
  const d = up ? `M${cx},${cy - 6}L${cx + 5.5},${cy + 4}L${cx - 5.5},${cy + 4}Z` : `M${cx},${cy + 6}L${cx + 5.5},${cy - 4}L${cx - 5.5},${cy - 4}Z`;
  return <path d={d} fill={up ? IN : OUT} stroke="var(--card)" strokeWidth={1.5} />;
}
