// Os cinco números do topo. Dado ainda não lido vira "—", nunca um zero inventado.
import { useId, type ReactNode } from "react";
import { useI18n } from "@/i18n";
import { integer } from "@/lib/format";
import type { EconomyView } from "@/protocol/EconomyView";

const VALUE = "text-[24px] leading-[30px] font-semibold tracking-[-0.025em] text-foreground tabular-nums";

export function Kpis({ economy: e }: { economy: EconomyView }) {
  const { lang, t } = useI18n();
  const n = (v: number) => integer(v, lang);
  const read = e.as_of !== null;
  const total = e.bank_gold !== null && e.hand_gold !== null ? e.bank_gold + e.hand_gold : null;
  const net = e.sold_7d - e.bought_7d;
  return (
    <div className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-border bg-border min-[900px]:grid-cols-5">
      <Tile
        label={t.economy.totalGold}
        value={total === null ? null : n(total)}
        caption={total === null ? null : t.economy.totalGoldCaption(n(e.bank_gold ?? 0), n(e.hand_gold ?? 0))}
      />
      <Tile
        label={t.economy.sales}
        value={read ? n(e.sold_7d) : null}
        caption={read ? t.economy.salesCaption(n(e.bought_7d), `${net > 0 ? "+" : ""}${n(net)}`) : null}
      />
      <Tile label={t.economy.spent} value={read ? n(e.spent_today) : null} caption={read ? t.economy.spentCaption(n(e.daily_cap)) : null} />
      <Tile
        label={t.economy.listed}
        value={read ? n(e.listed_asking) : null}
        caption={
          read ? (
            <>
              {t.economy.listedCaption(n(e.listed_typical))}
              {e.unpriced_orders > 0 && <span className="block">{t.economy.unpriced(e.unpriced_orders)}</span>}
            </>
          ) : null
        }
      />
      <Tile
        label={t.economy.slots}
        value={e.bank_slots === null || e.bank_slots_used === null ? null : `${n(e.bank_slots_used)} / ${n(e.bank_slots)}`}
        caption={e.next_expansion_cost === null ? null : t.economy.slotsCaption(n(e.next_expansion_cost))}
      />
    </div>
  );
}

function Tile({ label, value, caption }: { label: string; value: string | null; caption: ReactNode }) {
  const id = useId();
  return (
    <div role="group" aria-labelledby={id} className="flex min-w-0 flex-col bg-card px-4 pt-3.5 pb-3">
      <span id={id} className="truncate text-[12px] font-medium text-muted-foreground">
        {label}
      </span>
      <span className={`mt-2 ${VALUE}`}>{value ?? "—"}</span>
      <span className="mt-1.5 min-h-[18px] text-[12px] text-muted-foreground">{caption}</span>
    </div>
  );
}
