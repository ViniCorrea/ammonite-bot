import type { EconomyView } from "@/protocol/EconomyView";
import type { TradeView } from "@/protocol/TradeView";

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

export type GoldRange = "day" | "week" | "all";
export type GoldPointMs = { t: number; total: number };
export type GoldMarker = GoldPointMs & { side: "in" | "out"; trade: TradeView };

const WEEK_MS = 7 * 24 * 3_600_000;

// PERF: converte ≤ 500 instantes a cada render do gráfico; o chamador memoiza.
export function goldSeries(e: EconomyView, range: GoldRange, now: number): GoldPointMs[] {
  const points = (range === "day" ? e.gold_day : e.gold_all)
    .map((p) => ({ t: Date.parse(p.at), total: p.total }))
    .filter((p) => Number.isFinite(p.t));
  return range === "week" ? points.filter((p) => p.t >= now - WEEK_MS) : points;
}

/** Vendas e compras dentro do período, na altura da última amostra antes delas. */
// PERF: busca linear por negócio (≤ 200 × 500); busca binária só valeria com séries maiores.
export function goldMarkers(trades: TradeView[], series: GoldPointMs[]): GoldMarker[] {
  return trades.flatMap((trade) => {
    const side = trade.kind === "sold" || trade.kind === "npc_sold" ? "in" : trade.kind === "bought" || trade.kind === "npc_bought" ? "out" : null;
    const t = Date.parse(trade.at);
    const before = series.findLast((p) => p.t <= t);
    return side && before ? [{ t, total: before.total, side, trade }] : [];
  });
}
