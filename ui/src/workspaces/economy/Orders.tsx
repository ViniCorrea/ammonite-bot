// Ordens de venda abertas contra o mercado, com os alertas explicados.
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n } from "@/i18n";
import { duration, humanize, integer } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { OrderView } from "@/protocol/OrderView";
import { Empty, Panel } from "./parts";

const TH = "px-3 py-2 text-left font-medium first:pl-4 last:pr-4";
const TD = "px-3 py-2 first:pl-4 last:pr-4 tabular-nums";

export function Orders({ orders, now }: { orders: OrderView[]; now: number }) {
  const { lang, t } = useI18n();
  const n = (v: number) => integer(v, lang);
  return (
    <Panel title={t.economy.orders}>
      {orders.length === 0 ? (
        <Empty text={t.economy.noOrders} />
      ) : (
        <div className="overflow-x-auto">
          <table aria-label={t.economy.orders} className="w-full text-[12.5px]">
            <thead className="text-[11.5px] text-muted-foreground">
              <tr className="border-b border-border">
                {[t.economy.colItem, t.economy.colQty, t.economy.colPrice, t.economy.colRival, t.economy.colTypical, t.economy.colAge, t.economy.colFlags].map(
                  (h) => (
                    <th key={h} scope="col" className={TH}>
                      {h}
                    </th>
                  ),
                )}
              </tr>
            </thead>
            <tbody className="divide-y divide-border">
              {orders.map((o) => {
                const created = Date.parse(o.created_at);
                return (
                  <tr key={o.id} className="hover:bg-white/[0.02]">
                    <td className={cn(TD, "font-medium text-foreground")}>{humanize(o.code)}</td>
                    <td className={TD}>{n(o.quantity)}</td>
                    <td className={cn(TD, "text-foreground", o.overpriced && "text-status-warning")}>{n(o.price)}</td>
                    <td className={TD}>{o.rival === null ? "—" : n(o.rival)}</td>
                    <td className={TD}>{o.typical === null ? <span className="text-muted-foreground">{t.economy.notEnoughSales}</span> : n(o.typical)}</td>
                    <td className={TD}>{Number.isFinite(created) ? duration((now - created) / 1000, lang) : "—"}</td>
                    <td className={TD}>
                      <span className="flex flex-wrap gap-1">
                        {o.overpriced && <Flag label={t.economy.overpriced} hint={t.economy.overpricedHint} warn />}
                        {o.undercut && <Flag label={t.economy.undercut} hint={t.economy.undercutHint} warn />}
                        {o.wont_cancel && <Flag label={t.economy.wontCancel} hint={t.economy.wontCancelHint} />}
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}

function Flag({ label, hint, warn }: { label: string; hint: string; warn?: boolean }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          className={cn(
            "rounded-md border px-1.5 py-0.5 text-[11px] whitespace-nowrap focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring",
            warn ? "border-status-warning/40 text-status-warning" : "border-border text-muted-foreground",
          )}
        >
          {label}
        </button>
      </TooltipTrigger>
      <TooltipContent className="max-w-64">{hint}</TooltipContent>
    </Tooltip>
  );
}
