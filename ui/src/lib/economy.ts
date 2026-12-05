import type { EconomyView } from "@/protocol/EconomyView";

/** Vista sem nada lido: o que o bot manda antes da primeira leitura. */
export function emptyEconomy(over: Partial<EconomyView> = {}): EconomyView {
  return {
    as_of: null,
    bank_gold: null,
    hand_gold: null,
    spent_today: 0,
    daily_cap: 0,
    bank_slots: null,
    bank_slots_used: null,
    next_expansion_cost: null,
    sold_7d: 0,
    bought_7d: 0,
    listed_asking: 0,
    listed_typical: 0,
    unpriced_orders: 0,
    gold_day: [],
    gold_all: [],
    orders: [],
    trades: [],
    items: [],
    pending: [],
    merchants: [],
    ...over,
  };
}
