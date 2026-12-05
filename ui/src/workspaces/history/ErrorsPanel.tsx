// Erros por código ao longo do tempo (barras empilhadas), com os reinícios (▲) e os disparos do
// circuit-breaker (◆) marcados na base, e os totais ao lado.
import { useMemo } from "react";
import { Bar, CartesianGrid, ComposedChart, ResponsiveContainer, Scatter, Tooltip, XAxis, YAxis } from "recharts";
import { useI18n } from "@/i18n";
import { integer } from "@/lib/format";
import { errorStack } from "@/lib/history";
import type { HistoryEvent } from "@/protocol/HistoryEvent";
import type { HistoryView } from "@/protocol/HistoryView";
import { Empty, Panel } from "../economy/parts";
import { AXIS_TICK, timeLabel, TooltipBox } from "./chart";

const HEIGHT = 220;
// Conferidas contra daltonismo para segmentos vizinhos no fundo do cartão; o resto fica cinza.
const COLORS = ["#338ced", "#e76624", "#00a888", "#d28e05"];
const OTHER = "var(--muted-foreground)";
const MARK = { restart: "▲", breaker_trip: "◆" } as const;
const glyph = (kind: string) => (kind === "restart" ? MARK.restart : MARK.breaker_trip);

type Point = { t: number; mark?: number; glyphs?: string } & Record<string, number | string | undefined>;

export function ErrorsPanel({ view, animate }: { view: HistoryView; animate: boolean }) {
  const { lang, t } = useI18n();
  const { keys, points } = useMemo(() => errorStack(view), [view]);
  const data = useMemo(() => {
    const out: Point[] = points.map((p) => ({ ...p }));
    for (const e of view.events) {
      // Último intervalo que começa até o evento.
      const at = out.findLast((p) => p.t <= e.t) ?? out[0];
      if (!at) continue;
      at.mark = 0;
      const g = glyph(e.kind);
      if (!at.glyphs?.includes(g)) at.glyphs = (at.glyphs ?? "") + g;
    }
    return out;
  }, [points, view.events]);
  const totals = useMemo(() => {
    const by = new Map<number | null, number>();
    for (const e of view.errors) by.set(e.code, (by.get(e.code) ?? 0) + e.count);
    return [...by].sort((a, b) => b[1] - a[1]);
  }, [view.errors]);
  const time = (ms: number) => timeLabel(ms, view.bucket_ms, lang);
  const color = (key: string) => (key === "other" ? OTHER : COLORS[keys.indexOf(key) % COLORS.length]);
  const label = (key: string) => (key === "other" ? t.history.otherCodes : key === "?" ? t.history.noCode : key);
  const eventName = (e: HistoryEvent) => (e.kind === "restart" ? t.history.restart : t.history.trip);

  return (
    <Panel
      title={t.history.errors}
      right={
        <span className="flex flex-wrap items-center gap-3 text-[11.5px] text-muted-foreground tabular-nums">
          {keys.map((key) => (
            <span key={key} className="inline-flex items-center gap-1.5">
              <span aria-hidden className="size-2 rounded-full" style={{ backgroundColor: color(key) }} />
              {label(key)}
            </span>
          ))}
          <span>
            {MARK.restart} {t.history.restart}
          </span>
          <span>
            {MARK.breaker_trip} {t.history.trip}
          </span>
        </span>
      }
    >
      {view.errors.length === 0 && view.events.length === 0 ? (
        <Empty text={t.history.noErrors} />
      ) : (
        <div className="grid grid-cols-1 divide-y divide-border lg:grid-cols-[1.6fr_1fr] lg:divide-x lg:divide-y-0">
          <div className="min-w-0 p-3">
            <ResponsiveContainer width="100%" height={HEIGHT} minWidth={1} initialDimension={{ width: 600, height: HEIGHT }}>
              <ComposedChart data={data} margin={{ top: 8, right: 8, bottom: 0, left: 0 }}>
                <CartesianGrid vertical={false} stroke="var(--border)" strokeDasharray="3 3" />
                <XAxis dataKey="t" tickFormatter={time} tick={AXIS_TICK} stroke="var(--border)" minTickGap={48} />
                <YAxis allowDecimals={false} tick={AXIS_TICK} stroke="var(--border)" width={34} />
                <Tooltip
                  isAnimationActive={false}
                  content={({ active, payload }) => {
                    const p = active ? (payload?.[0]?.payload as Point | undefined) : undefined;
                    if (!p) return null;
                    return (
                      <TooltipBox title={time(p.t)}>
                        {keys.map((key) =>
                          Number(p[key]) > 0 ? (
                            <div key={key} className="flex justify-between gap-4">
                              <span>{label(key)}</span>
                              <span>{integer(Number(p[key]), lang)}</span>
                            </div>
                          ) : null,
                        )}
                        {p.glyphs && <div>{p.glyphs}</div>}
                      </TooltipBox>
                    );
                  }}
                />
                {keys.map((key) => (
                  // O contorno na cor do cartão dá o vão de 2 px entre segmentos e barras.
                  <Bar key={key} dataKey={key} stackId="errors" fill={color(key)} stroke="var(--card)" strokeWidth={2} isAnimationActive={animate} />
                ))}
                <Scatter dataKey="mark" shape={<Mark />} isAnimationActive={false} />
              </ComposedChart>
            </ResponsiveContainer>
            {view.events.length > 0 && (
              <ul className="mt-2 max-h-[96px] overflow-y-auto text-[12px] text-muted-foreground tabular-nums">
                {view.events.map((e, i) => (
                  <li key={`${e.t}-${e.character}-${i}`} data-selectable className="break-words">
                    {glyph(e.kind)} {eventName(e)} · {e.character} · {time(e.t)} · {e.detail}
                  </li>
                ))}
              </ul>
            )}
          </div>
          <div className="max-h-[316px] overflow-y-auto">
            <table aria-label={t.history.errors} className="w-full border-collapse text-left text-[12.5px]">
              <thead>
                <tr className="border-b border-border/60 text-[11px] font-medium tracking-wide text-muted-foreground uppercase">
                  <th className="px-4 py-2">{t.history.colCode}</th>
                  <th className="px-4 py-2 text-right">{t.history.colCount}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border/50">
                {totals.map(([code, count]) => (
                  <tr key={code ?? "?"}>
                    <td className="px-4 py-1.5 font-mono text-[12px] tabular-nums">{code ?? t.history.noCode}</td>
                    <td className="px-4 py-1.5 text-right tabular-nums">{integer(count, lang)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </Panel>
  );
}

function Mark({ cx, cy, payload }: { cx?: number | null; cy?: number | null; payload?: Point }) {
  if (cx == null || cy == null || !payload?.glyphs) return null;
  return (
    <text x={cx} y={cy - 4} textAnchor="middle" fontSize={11} fill="var(--foreground)" stroke="var(--card)" strokeWidth={3} paintOrder="stroke">
      {payload.glyphs}
    </text>
  );
}
