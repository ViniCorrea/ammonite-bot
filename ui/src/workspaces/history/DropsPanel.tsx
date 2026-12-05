// Drops por item e origem, com quanto cada ação naquela origem rendeu.
import { useMemo } from "react";
import { useI18n } from "@/i18n";
import { humanize, integer } from "@/lib/format";
import { dropRows } from "@/lib/history";
import type { HistoryView } from "@/protocol/HistoryView";
import { Empty, Panel } from "../economy/parts";

function percent(rate: number | null): string {
  if (rate === null) return "—";
  const pct = rate * 100;
  return `${pct < 10 ? Math.round(pct * 10) / 10 : Math.round(pct)}%`;
}

export function DropsPanel({ view }: { view: HistoryView }) {
  const { lang, t } = useI18n();
  const rows = useMemo(() => dropRows(view), [view]);

  return (
    <Panel title={t.history.drops}>
      {rows.length === 0 ? (
        <Empty text={t.history.noDrops} />
      ) : (
        // PERF: sem virtualização; os itens por origem de uma season são algumas centenas de linhas.
        <div className="max-h-[360px] overflow-auto">
          <table aria-label={t.history.drops} className="w-full border-collapse text-left text-[12.5px]">
            <thead>
              <tr className="border-b border-border text-[11px] font-medium tracking-wide text-muted-foreground uppercase">
                <th className="px-4 py-2.5">{t.history.colItem}</th>
                <th className="px-4 py-2.5 text-right">{t.history.colQty}</th>
                <th className="px-4 py-2.5">{t.history.colSource}</th>
                <th className="px-4 py-2.5 text-right">{t.history.colRate}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border/60">
              {rows.map((r) => (
                <tr key={`${r.code}|${r.kind}|${r.source}`}>
                  <td className="px-4 py-1.5">{humanize(r.code)}</td>
                  <td className="px-4 py-1.5 text-right tabular-nums">{integer(r.quantity, lang)}</td>
                  <td className="px-4 py-1.5 text-muted-foreground">{r.source === null ? "—" : humanize(r.source)}</td>
                  <td className="px-4 py-1.5 text-right tabular-nums">{percent(r.rate)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}
