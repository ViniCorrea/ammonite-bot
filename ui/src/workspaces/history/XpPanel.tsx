// XP ao longo do tempo: um gráfico por personagem, todos na mesma escala (cinco linhas num só
// gráfico não se distinguem para quem tem daltonismo).
import { useMemo } from "react";
import { Area, AreaChart, CartesianGrid, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { useI18n } from "@/i18n";
import { integer } from "@/lib/format";
import { niceCeil, xpByCharacter } from "@/lib/history";
import type { HistoryView } from "@/protocol/HistoryView";
import { Empty, Panel } from "../economy/parts";
import { AXIS_TICK, SERIES, timeLabel, TooltipBox } from "./chart";

const HEIGHT = 140;

export function XpPanel({ view, animate }: { view: HistoryView; animate: boolean }) {
  const { lang, t } = useI18n();
  const all = useMemo(() => xpByCharacter(view), [view]);
  // PERF: uma passada em todos os pontos por resposta nova; no máximo ~170 por personagem.
  const top = useMemo(() => niceCeil(Math.max(0, ...all.flatMap((c) => c.points.map((p) => p.xp)))), [all]);
  const time = (ms: number) => timeLabel(ms, view.bucket_ms, lang);

  return (
    <Panel
      title={view.bucket_ms > 3_600_000 ? t.history.xpDaily : t.history.xpHourly}
      right={<span className="text-[11.5px] text-muted-foreground">{t.history.xpHint}</span>}
    >
      {all.length === 0 ? (
        <Empty text={t.history.noXp} />
      ) : (
        <div className="grid grid-cols-1 gap-x-2 min-[900px]:grid-cols-2 min-[1280px]:grid-cols-3">
          {all.map((c) => (
            <div key={c.character} className="min-w-0 p-3">
              <h3 className="mb-1 text-[12px] font-medium text-foreground tabular-nums">
                {c.character} · {t.history.xpTotal(integer(c.total, lang))}
              </h3>
              <ResponsiveContainer width="100%" height={HEIGHT} minWidth={1} initialDimension={{ width: 300, height: HEIGHT }}>
                <AreaChart data={c.points} margin={{ top: 6, right: 8, bottom: 0, left: 0 }}>
                  <CartesianGrid vertical={false} stroke="var(--border)" strokeDasharray="3 3" />
                  <XAxis dataKey="t" tickFormatter={time} tick={AXIS_TICK} stroke="var(--border)" minTickGap={40} />
                  <YAxis domain={[0, top]} tickFormatter={(v: number) => integer(v, lang)} tick={AXIS_TICK} stroke="var(--border)" width={48} />
                  <Tooltip
                    isAnimationActive={false}
                    content={({ active, payload }) => {
                      const p = active ? (payload?.[0]?.payload as { t: number; xp: number } | undefined) : undefined;
                      return p ? <TooltipBox title={time(p.t)}>{t.history.xpTotal(integer(p.xp, lang))}</TooltipBox> : null;
                    }}
                  />
                  <Area dataKey="xp" type="linear" stroke={SERIES} fill={SERIES} fillOpacity={0.16} strokeWidth={2} dot={false} isAnimationActive={animate} />
                </AreaChart>
              </ResponsiveContainer>
            </div>
          ))}
        </div>
      )}
    </Panel>
  );
}
