// Monta a `EconomyView` (aba Economia) a partir do registro e das últimas leituras. Funções
// puras, sem I/O: tudo o que a tela mostra é calculado (e testado) aqui.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use protocol::{
    EconomyView, GoldPoint, ItemTotals, MerchantView, OrderView, PendingView, ReasonKey, ReasonView, TradeKind, TradeView,
};
use serde::{Deserialize, Serialize};

use crate::brain::ledger::{GoldRec, Reason, ReasonRec, Record, TradeRec};
use crate::models::BankDetails;
use crate::world::market::{DAILY_SPEND_CAP, PRICE_CAP_FACTOR};
use crate::world::models::GeOrder;

const FEED_CAP: usize = 200;
const SERIES_CAP: usize = 500;
const ITEMS_CAP: usize = 50;
// Compra e motivo da mesma ordem casam se o horário difere no máximo isto.
const REASON_WINDOW_SECS: i64 = 300;

/// Último valor lido de cada fonte (persistido, para a tela abrir com o bot parado).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Readings {
    pub as_of: Option<String>,
    pub bank_gold: Option<i32>,
    pub hand_gold: Option<i32>,
    pub bank: Option<BankDetails>,
    pub bank_slots_used: Option<u32>,
    pub orders: Vec<GeOrder>,
    /// Concorrente mais barata (outra conta) por código.
    pub rivals: HashMap<String, i32>,
    /// Preço típico (mediana com ≥ 3 vendas) por código.
    pub typical: HashMap<String, f64>,
    /// Ids das ordens criadas pelo bot desde que ligou (só elas ele cancela).
    pub mine: HashSet<String>,
    pub pending: Vec<PendingView>,
    pub merchants: Vec<MerchantView>,
    pub spent_today: i32,
}

fn parse(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at).ok().map(|d| d.with_timezone(&Utc))
}

pub fn build_view(records: &[Record], r: &Readings, account: &str, now: DateTime<Utc>) -> EconomyView {
    let mut golds: Vec<&GoldRec> = Vec::new();
    let mut trades: Vec<&TradeRec> = Vec::new();
    // Em passada própria: o motivo de um negócio com NPC é gravado logo DEPOIS dele.
    let reasons: Vec<&ReasonRec> = records.iter()
        .filter_map(|r| match r { Record::Reason(x) => Some(x), _ => None })
        .collect();
    let mut feed: Vec<TradeView> = Vec::new();
    // PERF: duas passadas por todos os registros a cada publicação (≤ 1x a cada ~20 ticks).
    for rec in records {
        match rec {
            Record::Gold(g) => golds.push(g),
            Record::Trade(t) => trades.push(t),
            Record::Reason(_) => {}
            Record::Npc(n) => feed.push(TradeView {
                at: n.at.clone(),
                kind: if n.buy { TradeKind::NpcBought } else { TradeKind::NpcSold },
                code: Some(n.code.clone()),
                quantity: n.quantity,
                price: (n.quantity > 0).then(|| n.total / n.quantity),
                total: n.total,
                character: Some(n.character.clone()),
                reason: reasons.iter().rev()
                    .find(|x| x.order_id.is_none() && x.code == n.code && x.at == n.at)
                    .map(|x| reason_view(&x.reason)),
            }),
        }
    }

    // Cancelamentos e saques não aparecem no histórico do GE: vêm do próprio motivo.
    for x in &reasons {
        let kind = match x.reason {
            Reason::Undercut | Reason::Old => TradeKind::Cancelled,
            Reason::Withdraw { .. } => TradeKind::Withdrew,
            _ => continue,
        };
        feed.push(TradeView {
            at: x.at.clone(),
            kind,
            code: (kind == TradeKind::Cancelled).then(|| x.code.clone()),
            quantity: x.quantity,
            price: None,
            total: x.gold,
            character: Some(x.character.clone()),
            reason: Some(reason_view(&x.reason)),
        });
    }

    // "7 dias" e "24 horas" contam a partir da hora do DADO: com o bot parado há dias, contar do
    // relógio zeraria as vendas.
    let anchor = r.as_of.as_deref().and_then(parse).unwrap_or(now);
    let week_ago = anchor - Duration::days(7);
    let (mut sold_7d, mut bought_7d) = (0i32, 0i32);
    let mut items: HashMap<&str, ItemTotals> = HashMap::new();
    for t in &trades {
        let sold = t.seller.eq_ignore_ascii_case(account);
        let total = t.price.saturating_mul(t.quantity);
        if parse(&t.at).is_some_and(|at| at >= week_ago) {
            let sum = if sold { &mut sold_7d } else { &mut bought_7d };
            *sum = sum.saturating_add(total);
        }
        let item = items.entry(t.code.as_str()).or_insert_with(|| ItemTotals {
            code: t.code.clone(), sold_qty: 0, sold_gold: 0, bought_qty: 0, bought_gold: 0,
        });
        let (qty, gold) = if sold {
            (&mut item.sold_qty, &mut item.sold_gold)
        } else {
            (&mut item.bought_qty, &mut item.bought_gold)
        };
        *qty = qty.saturating_add(t.quantity);
        *gold = gold.saturating_add(total);

        let why = match_reason(&reasons, t, sold);
        feed.push(TradeView {
            at: t.at.clone(),
            kind: if sold { TradeKind::Sold } else { TradeKind::Bought },
            code: Some(t.code.clone()),
            quantity: t.quantity,
            price: Some(t.price),
            total,
            character: why.map(|x| x.character.clone()),
            reason: why.map(|x| reason_view(&x.reason)),
        });
    }
    // PERF: ordena o feed inteiro e corta; um heap de 200 só valeria com dezenas de milhares.
    feed.sort_by_key(|t| std::cmp::Reverse(parse(&t.at)));
    feed.truncate(FEED_CAP);

    let mut items: Vec<ItemTotals> = items.into_values().collect();
    items.sort_by(|a, b| {
        let volume = |i: &ItemTotals| i.sold_gold.saturating_add(i.bought_gold);
        volume(b).cmp(&volume(a)).then_with(|| a.code.cmp(&b.code))
    });
    items.truncate(ITEMS_CAP);

    let (mut asking, mut typical_total, mut unpriced) = (0f64, 0f64, 0u32);
    let orders: Vec<OrderView> = r.orders.iter().filter(|o| o.is_sell()).map(|o| {
        let typical = r.typical.get(&o.code).copied();
        let rival = r.rivals.get(&o.code).copied();
        asking += f64::from(o.price) * f64::from(o.quantity);
        match typical {
            Some(t) => typical_total += t * f64::from(o.quantity),
            None => unpriced += 1,
        }
        OrderView {
            id: o.id.clone(),
            code: o.code.clone(),
            quantity: o.quantity,
            price: o.price,
            rival,
            typical,
            created_at: o.created_at.clone(),
            overpriced: typical.is_some_and(|t| f64::from(o.price) > PRICE_CAP_FACTOR * t),
            undercut: rival.is_some_and(|p| p < o.price),
            wont_cancel: !r.mine.contains(&o.id),
        }
    }).collect();

    let point = |g: &GoldRec| GoldPoint { at: g.at.clone(), total: g.bank.saturating_add(g.hand) };
    let day_ago = anchor - Duration::hours(24);
    let day: Vec<GoldPoint> = golds.iter().filter(|g| parse(&g.at).is_some_and(|at| at >= day_ago)).map(|g| point(g)).collect();
    let all: Vec<GoldPoint> = golds.iter().map(|g| point(g)).collect();

    EconomyView {
        as_of: r.as_of.clone(),
        bank_gold: r.bank_gold,
        hand_gold: r.hand_gold,
        spent_today: r.spent_today,
        daily_cap: DAILY_SPEND_CAP,
        bank_slots: r.bank.as_ref().map(|b| b.slots.max(0) as u32),
        bank_slots_used: r.bank_slots_used,
        next_expansion_cost: r.bank.as_ref().map(|b| b.next_expansion_cost),
        sold_7d,
        bought_7d,
        listed_asking: asking,
        listed_typical: typical_total,
        unpriced_orders: unpriced,
        gold_day: downsample(day),
        gold_all: downsample(all),
        orders,
        trades: feed,
        items,
        pending: r.pending.clone(),
        merchants: r.merchants.iter().filter(|m| parse(&m.expires_at).is_none_or(|e| e > now)).cloned().collect(),
    }
}

// Motivo de um negócio do histórico: mesma ordem. Venda → o anúncio (Surplus). Compra → a
// compra nossa daquela ordem com o horário mais próximo, dentro da janela.
// PERF: busca linear nos motivos por negócio (O(n·m), centenas de cada); um índice por
// order_id resolveria se crescer.
fn match_reason<'a>(reasons: &[&'a ReasonRec], t: &TradeRec, sold: bool) -> Option<&'a ReasonRec> {
    let same_order = reasons.iter().copied().filter(|x| x.order_id.as_deref() == Some(t.order_id.as_str()));
    if sold {
        return same_order.filter(|x| x.reason == Reason::Surplus).last();
    }
    let at = parse(&t.at)?;
    same_order
        .filter(|x| matches!(x.reason, Reason::GearBuy { .. } | Reason::Purchase))
        .filter_map(|x| Some(((parse(&x.at)? - at).num_seconds().abs(), x)))
        .filter(|(gap, _)| *gap <= REASON_WINDOW_SECS)
        .min_by_key(|(gap, _)| *gap)
        .map(|(_, x)| x)
}

fn reason_view(r: &Reason) -> ReasonView {
    let (key, item) = match r {
        Reason::GearBuy { goal } => (ReasonKey::GearBuy, Some(goal.clone())),
        Reason::Purchase => (ReasonKey::Purchase, None),
        Reason::Surplus => (ReasonKey::Surplus, None),
        Reason::Undercut => (ReasonKey::Undercut, None),
        Reason::Old => (ReasonKey::Old, None),
        Reason::Withdraw { code } => (ReasonKey::Withdraw, Some(code.clone())),
    };
    ReasonView { key, item }
}

// No máximo SERIES_CAP pontos igualmente espaçados, sempre com o primeiro e o último.
fn downsample(points: Vec<GoldPoint>) -> Vec<GoldPoint> {
    let n = points.len();
    if n <= SERIES_CAP {
        return points;
    }
    // PERF: clona os pontos escolhidos; mover com um iterador filtrado evitaria as cópias.
    (0..SERIES_CAP).map(|i| points[i * (n - 1) / (SERIES_CAP - 1)].clone()).collect()
}

/// Instante no formato do fio.
pub fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::ledger::NpcRec;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> { Utc.with_ymd_and_hms(2026, 12, 5, 12, 0, 0).unwrap() }

    fn trade(order: &str, seller: &str, code: &str, qty: i32, price: i32, at: &str) -> Record {
        Record::Trade(TradeRec { order_id: order.into(), seller: seller.into(), buyer: "other".into(),
            code: code.into(), quantity: qty, price, at: at.into() })
    }

    fn why(order: &str, who: &str, at: &str, reason: Reason) -> Record {
        Record::Reason(ReasonRec { at: at.into(), character: who.into(), order_id: Some(order.into()),
            code: "sap".into(), quantity: 1, gold: 2, reason })
    }

    fn order(id: &str, code: &str, qty: i32, price: i32) -> GeOrder {
        GeOrder { id: id.into(), type_: "sell".into(), account: Some("me".into()), code: code.into(),
            quantity: qty, price, created_at: "2026-12-05T01:00:00Z".into() }
    }

    fn view(records: &[Record], r: &Readings) -> EconomyView { build_view(records, r, "Me", now()) }

    #[test]
    fn empty_inputs_show_unknown_not_zero() {
        let v = view(&[], &Readings::default());
        assert_eq!((v.bank_gold, v.hand_gold, v.as_of, v.bank_slots), (None, None, None, None));
        assert!(v.orders.is_empty() && v.trades.is_empty() && v.gold_all.is_empty() && v.items.is_empty());
    }

    #[test]
    fn sale_and_buy_follow_the_account_name_and_seven_day_totals_ignore_older() {
        let v = view(&[
            trade("o0", "me", "sap", 1, 100, "2026-11-01T00:00:00Z"),
            trade("o1", "ME", "sap", 2, 10, "2026-12-04T00:00:00Z"),
            trade("o2", "x", "sap", 3, 5, "2026-12-04T01:00:00Z"),
        ], &Readings::default());
        assert_eq!((v.sold_7d, v.bought_7d), (20, 15));
        assert_eq!(v.trades.iter().map(|t| t.kind).collect::<Vec<_>>(), vec![TradeKind::Bought, TradeKind::Sold, TradeKind::Sold]);
        assert_eq!(v.items, vec![ItemTotals { code: "sap".into(), sold_qty: 3, sold_gold: 120, bought_qty: 3, bought_gold: 15 }]);
    }

    #[test]
    fn order_flags_and_typical_totals() {
        let r = Readings {
            orders: vec![order("a", "emerald", 1, 2497), order("b", "topaz", 1, 1350), order("c", "rare", 2, 10)],
            typical: HashMap::from([("emerald".into(), 900.0), ("topaz".into(), 900.0)]),
            rivals: HashMap::from([("emerald".into(), 1999), ("topaz".into(), 2496)]),
            mine: HashSet::from(["b".to_string()]),
            ..Readings::default()
        };
        let v = view(&[], &r);
        let flags: Vec<_> = v.orders.iter().map(|o| (o.overpriced, o.undercut, o.wont_cancel)).collect();
        assert_eq!(flags, vec![(true, true, true), (false, false, false), (false, false, true)]);
        assert_eq!((v.listed_asking, v.listed_typical, v.unpriced_orders), (3867.0, 1800.0, 1));
    }

    #[test]
    fn reason_joins_sale_by_order_id() {
        let v = view(&[
            why("o1", "Miner", "2026-12-01T00:00:00Z", Reason::Surplus),
            trade("o1", "me", "sap", 1, 2, "2026-12-04T00:00:00Z"),
            trade("o9", "me", "sap", 1, 2, "2026-12-03T00:00:00Z"),
        ], &Readings::default());
        assert_eq!(v.trades[0].character.as_deref(), Some("Miner"));
        assert_eq!(v.trades[0].reason, Some(ReasonView { key: ReasonKey::Surplus, item: None }));
        assert_eq!((v.trades[1].character.clone(), v.trades[1].reason.clone()), (None, None));
    }

    #[test]
    fn reason_joins_buy_by_order_and_nearest_time() {
        let goal = |g: &str| Reason::GearBuy { goal: g.into() };
        let v = view(&[
            why("o1", "a", "2026-12-04T00:00:02Z", goal("helmet")),
            why("o1", "b", "2026-12-04T01:00:02Z", goal("boots")),
            trade("o1", "x", "sap", 1, 2, "2026-12-04T00:00:00Z"),
            trade("o1", "x", "sap", 2, 2, "2026-12-04T01:00:00Z"),
            trade("o1", "x", "sap", 3, 2, "2026-12-04T02:00:00Z"),
        ], &Readings::default());
        let got: Vec<_> = v.trades.iter().map(|t| (t.quantity, t.character.clone())).collect();
        assert_eq!(got, vec![(3, None), (2, Some("b".into())), (1, Some("a".into()))]);
    }

    #[test]
    fn npc_cancel_and_withdraw_appear_in_the_feed() {
        let v = view(&[
            Record::Npc(NpcRec { at: "2026-12-04T00:00:00Z".into(), character: "a".into(), code: "egg".into(), quantity: 3, total: 6, buy: false }),
            why("o1", "a", "2026-12-04T01:00:00Z", Reason::Old),
            why("o2", "a", "2026-12-04T02:00:00Z", Reason::Withdraw { code: "helmet".into() }),
        ], &Readings::default());
        assert_eq!(v.trades.iter().map(|t| t.kind).collect::<Vec<_>>(),
            vec![TradeKind::Withdrew, TradeKind::Cancelled, TradeKind::NpcSold]);
        assert_eq!(v.trades[0].code, None);
    }

    #[test]
    fn a_shop_trade_shows_the_reason_recorded_right_after_it() {
        let at = "2026-12-04T00:00:00Z";
        let v = view(&[
            Record::Npc(NpcRec { at: at.into(), character: "a".into(), code: "egg".into(), quantity: 3, total: 6, buy: false }),
            Record::Reason(ReasonRec { at: at.into(), character: "a".into(), order_id: None,
                code: "egg".into(), quantity: 3, gold: 6, reason: Reason::Surplus }),
        ], &Readings::default());
        assert_eq!(v.trades[0].reason, Some(ReasonView { key: ReasonKey::Surplus, item: None }));
    }

    #[test]
    fn recent_windows_count_back_from_the_data_time_not_from_the_clock() {
        // Bot parado há duas semanas: a tela mostra o dado como era, não zeros.
        let r = Readings { as_of: Some("2026-11-21T00:00:00Z".into()), ..Readings::default() };
        let v = view(&[
            trade("o1", "me", "sap", 2, 10, "2026-11-20T00:00:00Z"),
            Record::Gold(GoldRec { at: "2026-11-20T12:00:00Z".into(), bank: 5, hand: 1 }),
        ], &r);
        assert_eq!((v.sold_7d, v.gold_day.len()), (20, 1));
    }

    #[test]
    fn caps_feed_and_series_and_expires_merchants() {
        let mut records: Vec<Record> = (0..300)
            .map(|i| trade(&format!("o{i}"), "me", "sap", 1, 1, &stamp(now() - Duration::minutes(i))))
            .collect();
        records.extend((0..2000).map(|i| Record::Gold(GoldRec { at: stamp(now() - Duration::minutes(3000 - i)), bank: i as i32, hand: 1 })));
        let merchant = |code: &str, at: &str| MerchantView { code: code.into(), expires_at: at.into() };
        let r = Readings {
            merchants: vec![merchant("here", "2026-12-05T12:30:00Z"), merchant("gone", "2026-12-05T11:00:00Z")],
            ..Readings::default()
        };
        let v = view(&records, &r);
        assert_eq!(v.trades.len(), 200);
        assert_eq!(v.trades[0].at, stamp(now()));
        assert!(v.gold_all.len() == 500 && v.gold_day.len() <= 500);
        assert_eq!(v.gold_all.last().unwrap().total, 2000);
        assert!(v.gold_day.iter().all(|p| parse(&p.at).unwrap() >= now() - Duration::hours(24)));
        assert_eq!(v.merchants.iter().map(|m| m.code.as_str()).collect::<Vec<_>>(), vec!["here"]);
    }
}
