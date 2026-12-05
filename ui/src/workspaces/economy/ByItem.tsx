// O que rende e o que custa, por item (já ordenado por volume pelo bot).
import { useI18n } from "@/i18n";
import { humanize, integer } from "@/lib/format";
import type { ItemTotals } from "@/protocol/ItemTotals";
import { Empty, Panel } from "./parts";

const TH = "px-3 py-2 text-right font-medium first:pl-4 first:text-left last:pr-4";
const TD = "px-3 py-1.5 text-right tabular-nums first:pl-4 first:text-left last:pr-4";

export function ByItem({ items }: { items: ItemTotals[] }) {
  const { lang, t } = useI18n();
  const n = (v: number) => (v > 0 ? integer(v, lang) : "—");
  const avg = (gold: number, qty: number) => (qty > 0 ? integer(gold / qty, lang) : "—");
  return (
    <Panel title={t.economy.byItem}>
      {items.length === 0 ? (
        <Empty text={t.economy.noItems} />
      ) : (
        <div className="max-h-[360px] overflow-auto">
          <table aria-label={t.economy.byItem} className="w-full text-[12.5px]">
            <thead className="text-[11.5px] text-muted-foreground">
              <tr className="border-b border-border">
                {[t.economy.colItem, t.economy.colSoldQty, t.economy.colIn, t.economy.colAvgSale, t.economy.colBoughtQty, t.economy.colOut, t.economy.colAvgBuy].map((h) => (
                  <th key={h} scope="col" className={TH}>
                    {h}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-border">
              {items.map((i) => (
                <tr key={i.code}>
                  <td className={`${TD} font-medium text-foreground`}>{humanize(i.code)}</td>
                  <td className={TD}>{n(i.sold_qty)}</td>
                  <td className={`${TD} ${i.sold_gold > 0 ? "text-status-good" : ""}`}>{n(i.sold_gold)}</td>
                  <td className={TD}>{avg(i.sold_gold, i.sold_qty)}</td>
                  <td className={TD}>{n(i.bought_qty)}</td>
                  <td className={`${TD} ${i.bought_gold > 0 ? "text-status-warning" : ""}`}>{n(i.bought_gold)}</td>
                  <td className={TD}>{avg(i.bought_gold, i.bought_qty)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}
