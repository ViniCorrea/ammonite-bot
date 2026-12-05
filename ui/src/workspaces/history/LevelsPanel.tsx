// Níveis em degraus, um gráfico por personagem, da habilidade escolhida.
import { useMemo, useState } from "react";
import { CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { useI18n } from "@/i18n";
import { humanize, integer } from "@/lib/format";
import { levelSteps } from "@/lib/history";
import type { HistoryView } from "@/protocol/HistoryView";
import { Empty, Panel } from "../economy/parts";
import { AXIS_TICK, SERIES, timeLabel, TooltipBox } from "./chart";
import { SELECT } from "./select";

const HEIGHT = 96;

export function LevelsPanel({ view }: { view: HistoryView }) {
  const { lang, t } = useI18n();
  const [skill, setSkill] = useState("");
  const skills = useMemo(() => [...new Set(["", skill, ...view.levels.map((l) => l.skill)])].sort(), [view.levels, skill]);
  const all = useMemo(() => levelSteps(view, skill), [view, skill]);
  const time = (ms: number) => timeLabel(ms, view.bucket_ms, lang);
  // Mesma escala para todos: dá para comparar quem está na frente.
  const levels = all.flatMap((c) => c.points.map((p) => p.level));
  const domain: [number, number] = [Math.max(0, Math.min(...levels) - 1), Math.max(...levels) + 1];

  return (
    <Panel
      title={t.history.levels}
      right={
        <select aria-label={t.history.skillAria} value={skill} onChange={(e) => setSkill(e.target.value)} className={SELECT}>
          {skills.map((s) => (
            <option key={s} value={s}>
              {s === "" ? t.history.characterLevel : humanize(s)}
            </option>
          ))}
        </select>
      }
    >
      {all.length === 0 ? (
        <Empty text={t.history.noLevels} />
      ) : (
        <div className="grid max-h-[372px] grid-cols-1 gap-x-3 gap-y-2 overflow-y-auto p-3 sm:grid-cols-2">
          {all.map((c) => (
            <div key={c.character} className="min-w-0">
              <h3 className="text-[12px] font-medium text-foreground tabular-nums">
                {c.character} · {t.history.level(integer(c.points[c.points.length - 1].level, lang))}
              </h3>
              <ResponsiveContainer width="100%" height={HEIGHT} minWidth={1} initialDimension={{ width: 500, height: HEIGHT }}>
                <LineChart data={c.points} margin={{ top: 6, right: 8, bottom: 0, left: 0 }}>
                  <CartesianGrid vertical={false} stroke="var(--border)" strokeDasharray="3 3" />
                  <XAxis dataKey="t" type="number" domain={[view.from, view.to]} tickFormatter={time} tick={AXIS_TICK} stroke="var(--border)" minTickGap={48} />
                  <YAxis domain={domain} allowDecimals={false} tick={AXIS_TICK} stroke="var(--border)" width={32} />
                  <Tooltip
                    isAnimationActive={false}
                    content={({ active, payload }) => {
                      const p = active ? (payload?.[0]?.payload as { t: number; level: number } | undefined) : undefined;
                      return p ? <TooltipBox title={time(p.t)}>{t.history.level(integer(p.level, lang))}</TooltipBox> : null;
                    }}
                  />
                  <Line dataKey="level" type="stepAfter" stroke={SERIES} strokeWidth={2} dot={false} isAnimationActive={false} />
                </LineChart>
              </ResponsiveContainer>
            </div>
          ))}
        </div>
      )}
    </Panel>
  );
}
