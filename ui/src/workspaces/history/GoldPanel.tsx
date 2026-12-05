// Ouro (banco + personagens), do registro de economia que o app já recebe; não é por personagem.
import { useMemo } from "react";
import { CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import type { HistoryRange } from "@/connection/history";
import { useI18n } from "@/i18n";
import { goldSeries, type GoldRange } from "@/lib/economy";
import { integer } from "@/lib/format";
import type { EconomyView } from "@/protocol/EconomyView";
import { Empty, Panel, shortTime } from "../economy/parts";
import { AXIS_TICK, SERIES, TooltipBox } from "./chart";

const HEIGHT = 220;
const GOLD_RANGE: Record<HistoryRange, GoldRange> = { "24h": "day", "7d": "week", season: "all" };

export function GoldPanel({ economy, range, now, filtered }: { economy: EconomyView; range: HistoryRange; now: number; filtered: boolean }) {
  const { lang, t } = useI18n();
  const series = useMemo(() => goldSeries(economy, GOLD_RANGE[range], now), [economy, range, now]);
  const time = (ms: number) => shortTime(new Date(ms).toISOString(), lang);

  return (
    <Panel
      title={t.history.gold}
      right={filtered ? <span className="text-[11.5px] text-muted-foreground">{t.history.goldNotFiltered}</span> : undefined}
    >
      {series.length < 2 ? (
        <Empty text={t.economy.chartEmpty} />
      ) : (
        <div className="p-3">
          <ResponsiveContainer width="100%" height={HEIGHT} minWidth={1} initialDimension={{ width: 500, height: HEIGHT }}>
            <LineChart data={series} margin={{ top: 6, right: 8, bottom: 0, left: 0 }}>
              <CartesianGrid vertical={false} stroke="var(--border)" strokeDasharray="3 3" />
              <XAxis dataKey="t" type="number" domain={["dataMin", "dataMax"]} tickFormatter={time} tick={AXIS_TICK} stroke="var(--border)" minTickGap={48} padding={{ left: 20 }} />
              <YAxis domain={["auto", "auto"]} tickFormatter={(v: number) => integer(v, lang)} tick={AXIS_TICK} stroke="var(--border)" width={56} />
              <Tooltip
                isAnimationActive={false}
                content={({ active, payload }) => {
                  const p = active ? (payload?.[0]?.payload as { t: number; total: number } | undefined) : undefined;
                  return p ? <TooltipBox title={time(p.t)}>{integer(p.total, lang)}</TooltipBox> : null;
                }}
              />
              <Line dataKey="total" type="stepAfter" stroke={SERIES} strokeWidth={2} dot={false} isAnimationActive={false} />
            </LineChart>
          </ResponsiveContainer>
        </div>
      )}
    </Panel>
  );
}
