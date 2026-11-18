// Política de venda de excedentes (slice 4, Goal 4) — funções puras, sem I/O.
//
// Duas perguntas, uma resposta por chamada (o live_loop chama de novo nos ticks seguintes):
//   - `surplus_to_sell`: qual a PRÓXIMA venda (um item, uma quantidade, uma rota)?
//   - `stale_order`: qual ordem de venda própria no GE deve ser cancelada (para repostar)?
//
// Defesas (lentes das reviews anteriores):
//   - nunca vende o que a cadeia de gear / task de item precisa (`keep`, ver
//     utility::needed_codes), gear vestido ou no pool, nem `tasks_coin`;
//   - nunca vende o que acabou de comprar (`recently_bought`) — comprar e revender é ciclo de
//     prejuízo (taxas + spread);
//   - teto POR CICLO de unidades e de valor cotado: uma cotação ruim/isca só estraga uma fatia
//     pequena; o resto espera os próximos ticks (e um snapshot novo do mercado);
//   - a quantidade sai SEMPRE do inventário somado (nunca mais do que se tem);
//   - última unidade de ingrediente de gear craftável é poupada se for barata.

use std::collections::{HashMap, HashSet};

use crate::brain::loadout::GearPool;
use crate::gear::{Loadout, Slot};
use crate::models::{InventorySlot, TASKS_COIN};
use crate::world::knowledge::Knowledge;
use crate::world::market::{Market, SellQuote, SellRoute, MAX_ACTIVE_ORDERS, STALE_ORDER_TICKS};
use crate::world::models::GeOrder;

/// Teto de unidades por venda (por chamada/ciclo).
pub const MAX_SELL_UNITS_PER_CYCLE: i32 = 20;
/// Teto de valor COTADO (ouro) por venda.
pub const MAX_SELL_VALUE_PER_CYCLE: i32 = 400;
/// A última unidade de um ingrediente de gear só é vendida se valer pelo menos isto.
pub const LAST_UNIT_MIN_PRICE: i32 = 50;
/// Guarda anti-despejo: nunca vender ao NPC se o GE mostra um preço (qualquer listagem de outra
/// conta, ou a mediana do histórico) ≥ este fator × o preço do NPC. Um raro de ~5000 com book
/// fino (GE descartado pelo piso de sanidade) não pode sair a 200 no NPC. Viés conservador: uma
/// listagem cara absurda segura a venda NPC daquele item — perde-se só a venda, nunca valor.
pub const NPC_DUMP_GUARD_FACTOR: f64 = 3.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SellPlan {
    pub item: String,
    pub qty: i32,
    pub quote: SellQuote,
}

impl SellPlan {
    /// Preço unitário cotado (o da rota escolhida).
    pub fn unit_price(&self) -> i32 { route_price(&self.quote.route) }
}

fn route_price(r: &SellRoute) -> i32 {
    match r {
        SellRoute::Npc { price, .. } | SellRoute::Ge { price } => *price,
    }
}

/// A próxima venda: entre os itens vendáveis do inventário, o de MAIOR valor cotado total
/// (preço unitário × quantidade já capada); empate → menor código (determinístico).
///
/// Vendável = não está em `keep` (cadeia de gear + task de item, ver utility::needed_codes), não
/// está vestido (qualquer slot de `equipped`) nem no `pool` de gear (qualquer origem), não é
/// `tasks_coin` (a reserva TASKS_COIN_RESERVE nem entra na conta: a moeda nunca é vendida), não
/// tem ordem de venda própria aberta (`own_orders`) e não foi comprado há pouco
/// (`recently_bought`, mantido pelo chamador).
///
/// Quantidade (anti-dump): o excedente (tudo que se tem do código, somando as pilhas; menos 1
/// se for a última unidade barata de um ingrediente de gear — ver `ingredients` /
/// `LAST_UNIT_MIN_PRICE`) capado por `MAX_SELL_UNITS_PER_CYCLE` unidades e por
/// `MAX_SELL_VALUE_PER_CYCLE` de valor cotado (mínimo 1 unidade, senão um item que vale mais
/// que o teto nunca seria vendido). POR QUÊ: a cotação vem de um snapshot e pode estar errada
/// (isca no book, NPC mal lido); o teto limita o estrago de UMA decisão. É por ciclo: o chamador
/// vende de novo nos ticks seguintes, já com snapshot novo.
///
/// Rota: a de `Market::sell_quote`; com `active_orders >= MAX_ACTIVE_ORDERS` só NPC (postar no GE
/// estouraria o limite do jogo) — se o item não tem NPC comprador, fica de fora.
/// Valor total < `min_value` → ignorado (não vale a viagem).
// PERF: O(inventário × (keep/pool/ordens)) com buscas lineares em pool/own_orders (dezenas de
// linhas); 1 HashMap de quantidades por chamada. Cold path (1x por decisão de venda).
#[allow(clippy::too_many_arguments)]
pub fn surplus_to_sell(
    inventory: &[InventorySlot],
    keep: &HashSet<String>,
    equipped: &Loadout,
    pool: &GearPool,
    market: &Market,
    own_orders: &[GeOrder],
    active_orders: usize,
    min_value: i32,
    recently_bought: &HashSet<String>,
    ingredients: &HashSet<String>,
) -> Option<SellPlan> {
    // Soma por código: o mesmo item pode estar em várias pilhas; negativos/zero não contam.
    // PERF: HashMap<&str,_> empresta os códigos do inventário (sem alocar Strings).
    let mut owned: HashMap<&str, i32> = HashMap::new();
    for s in inventory.iter().filter(|s| s.quantity > 0 && !s.code.is_empty()) {
        *owned.entry(s.code.as_str()).or_default() += s.quantity;
    }
    let worn = |code: &str| Slot::ALL.iter().any(|sl| equipped.get(*sl) == code);
    let in_pool = |code: &str| pool.items.iter().any(|(c, _, _)| c == code);
    let listed = |code: &str| own_orders.iter().any(|o| o.is_sell() && o.code == code);
    let ge_allowed = active_orders < MAX_ACTIVE_ORDERS;

    let mut best: Option<(i64, SellPlan)> = None;
    for (code, have) in owned {
        if code == TASKS_COIN || keep.contains(code) || worn(code) || in_pool(code)
            || listed(code) || recently_bought.contains(code)
        {
            continue;
        }
        let Some(mut quote) = market.sell_quote(code, have) else { continue };
        if matches!(quote.route, SellRoute::Ge { .. }) && !ge_allowed {
            let Some(npc) = market.npc_sell_quote(code) else { continue };
            quote = npc;
        }
        let price = route_price(&quote.route);
        // Guarda anti-despejo (review I1): rota NPC com o GE dizendo que o item vale ≥ 3× mais
        // (listagem de outra conta ou mediana) → não vende neste ciclo. Cobre o fallback de book
        // fino (GE descartado pelo piso) e o fallback por limite de ordens.
        if matches!(quote.route, SellRoute::Npc { .. })
            && market.ge_price_signal(code).is_some_and(|s| s >= NPC_DUMP_GUARD_FACTOR * price as f64)
        {
            continue;
        }
        if price <= 0 {
            continue;
        }
        let surplus = if ingredients.contains(code) && price < LAST_UNIT_MIN_PRICE { have - 1 } else { have };
        let by_value = (MAX_SELL_VALUE_PER_CYCLE / price).max(1);
        let qty = surplus.min(MAX_SELL_UNITS_PER_CYCLE).min(by_value);
        if qty <= 0 {
            continue;
        }
        // i64: preço × qtd não estoura mesmo com preços absurdos.
        let value = price as i64 * qty as i64;
        if value < min_value as i64 {
            continue;
        }
        let better = best.as_ref().is_none_or(|(v, p)| value > *v || (value == *v && code < p.item.as_str()));
        if better {
            best = Some((value, SellPlan { item: code.to_string(), qty, quote }));
        }
    }
    best.map(|(_, p)| p)
}

/// Códigos que alimentam alguma receita de gear craftável dentro do nível do personagem:
/// itens equipáveis (tipo com slot, ver `Slot::for_item_type`) com receita e `level <= level`,
/// e toda a cadeia de cada um (ingredientes, intermediários, matérias-primas — via
/// utility::chain_per_craft, a mesma do depósito), sem o próprio item de gear.
/// Regra conservadora: protege só a ÚLTIMA unidade barata (ver `surplus_to_sell`), para o bot não
/// zerar um material que uma cadeia futura vai pedir por centavos.
// PERF: O(itens do catálogo × árvore); dezenas de gears baixos. Recalcular só quando o nível
// mudar (o chamador pode cachear).
pub fn ingredient_codes(k: &Knowledge, level: i32) -> HashSet<String> {
    let mut out = HashSet::new();
    for it in k.items() {
        if it.craft.is_none() || it.level > level || Slot::for_item_type(&it.type_).is_empty() {
            continue;
        }
        out.extend(crate::brain::utility::chain_per_craft(k, &it.code).into_keys().filter(|c| *c != it.code));
    }
    out
}

/// Ordem de VENDA própria a cancelar (para repostar a preço atual), no máximo uma por chamada:
/// a de menor id entre as que estão
///   - furadas: um concorrente (outra conta — o `Market` já exclui as nossas) lista o mesmo item
///     pelo menos 1 ouro mais barato E o mercado é cotável (`Market::ge_sell_price` existe, i.e.
///     a listagem mais barata passa o piso de sanidade). Review I2: uma isca a 1 ouro abaixo do
///     piso não conta — senão cancel → repost (no piso, acima da isca) → "furada" de novo, em
///     loop (cada repost tem id novo, `first_seen` não ajuda). Com a isca no book, só a idade
///     cancela a ordem; ou
///   - velhas: `tick - first_seen[id] >= STALE_ORDER_TICKS`. Sem `first_seen` → tratada como
///     recém-vista (o chamador registra a primeira vez que a vê; nunca cancela "às cegas").
///
/// Ordens de compra próprias são ignoradas. Desempate: menor id em ordem LEXICOGRÁFICA de string
/// (não numérica nem cronológica) — só precisa ser determinístico; as outras saem nas chamadas
/// seguintes.
// PERF: O(ordens próprias); ≤ 100 pelo limite do jogo.
pub fn stale_order(
    own_orders: &[GeOrder],
    market: &Market,
    tick: usize,
    first_seen: &HashMap<String, usize>,
) -> Option<String> {
    own_orders
        .iter()
        .filter(|o| o.is_sell())
        .filter(|o| {
            let undercut = market.cheapest_listing(&o.code).is_some_and(|p| p < o.price)
                && market.ge_sell_price(&o.code).is_some();
            let old = first_seen.get(&o.id).is_some_and(|t| tick.saturating_sub(*t) >= STALE_ORDER_TICKS);
            undercut || old
        })
        .map(|o| o.id.as_str())
        .min()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::loadout::Source;
    use crate::models::{ActiveTask, TaskKind};
    use crate::world::models::{CraftInfo, GeHistoryEntry, Item, NpcItem, RecipeItem};

    const ME: &str = "me";
    const GE: (i32, i32) = (5, 1);
    const SHOP: (i32, i32) = (2, 3);

    fn order(id: &str, account: &str, code: &str, qty: i32, price: i32) -> GeOrder {
        GeOrder {
            id: id.into(), type_: "sell".into(), account: Some(account.into()), code: code.into(),
            quantity: qty, price, created_at: "2026-11-18T00:00:00Z".into(),
        }
    }

    // NPC "merchant" que nos PAGA `price` por unidade de `code`.
    fn npc_pays(code: &str, price: i32) -> NpcItem {
        NpcItem { code: code.into(), npc: "merchant".into(), currency: "gold".into(), buy_price: None, sell_price: Some(price) }
    }

    fn hist(entries: &[(&str, i32)]) -> HashMap<String, Vec<GeHistoryEntry>> {
        let mut h: HashMap<String, Vec<GeHistoryEntry>> = HashMap::new();
        for (i, (code, price)) in entries.iter().enumerate() {
            for j in 0..3 {
                h.entry((*code).into()).or_default().push(GeHistoryEntry {
                    order_id: format!("h{i}-{j}"), seller: "x".into(), buyer: "y".into(), code: (*code).into(),
                    quantity: 1, price: *price, sold_at: "2026-11-17T00:00:00Z".into(),
                });
            }
        }
        h
    }

    fn market(orders: &[GeOrder], npcs: &[NpcItem], h: &HashMap<String, Vec<GeHistoryEntry>>) -> Market {
        let tiles = HashMap::from([("merchant".to_string(), SHOP)]);
        Market::build(orders, npcs, h, ME, Some(GE), &tiles)
    }

    // Mercado só de NPC: cada (código, preço pago).
    fn npc_market(prices: &[(&str, i32)]) -> Market {
        let npcs: Vec<NpcItem> = prices.iter().map(|(c, p)| npc_pays(c, *p)).collect();
        market(&[], &npcs, &HashMap::new())
    }

    fn inv(items: &[(&str, i32)]) -> Vec<InventorySlot> {
        items.iter().enumerate().map(|(i, (c, q))| InventorySlot { slot: i as i32, code: (*c).into(), quantity: *q }).collect()
    }

    fn set(codes: &[&str]) -> HashSet<String> { codes.iter().map(|c| (*c).to_string()).collect() }

    fn npc_route(price: i32) -> SellQuote {
        SellQuote { route: SellRoute::Npc { npc: "merchant".into(), tile: SHOP, price } }
    }

    // Chamada com defaults neutros (sem keep, sem gear, sem ordens, min_value 1).
    fn sell(inventory: &[InventorySlot], m: &Market) -> Option<SellPlan> {
        surplus_to_sell(inventory, &set(&[]), &Loadout::default(), &GearPool::default(), m, &[], 0, 1, &set(&[]), &set(&[]))
    }

    // --- surplus_to_sell ----------------------------------------------------------------

    #[test]
    fn never_sells_chain_or_task_materials() {
        let m = npc_market(&[("copper_ore", 5), ("feather", 2)]);
        let i = inv(&[("copper_ore", 10), ("feather", 4)]);
        let keep = set(&["copper_ore", "feather"]);
        let got = surplus_to_sell(&i, &keep, &Loadout::default(), &GearPool::default(), &m, &[], 0, 1, &set(&[]), &set(&[]));
        assert_eq!(got, None);
    }

    #[test]
    fn never_sells_equipped_or_pool_gear() {
        let m = npc_market(&[("iron_sword", 40), ("copper_dagger", 30), ("feather", 1)]);
        let i = inv(&[("iron_sword", 1), ("copper_dagger", 1), ("feather", 2)]);
        let mut worn = Loadout::default();
        worn.set(Slot::Weapon, "iron_sword".into());
        let pool = GearPool { items: vec![("copper_dagger".into(), 1, Source::Bank)] };
        let got = surplus_to_sell(&i, &set(&[]), &worn, &pool, &m, &[], 0, 1, &set(&[]), &set(&[])).unwrap();
        assert_eq!(got.item, "feather");
    }

    #[test]
    fn keeps_tasks_coin() {
        let m = npc_market(&[(TASKS_COIN, 100)]);
        assert_eq!(sell(&inv(&[(TASKS_COIN, 10)]), &m), None);
    }

    #[test]
    fn sells_highest_value_surplus_first() {
        // a: 10 × 2 = 20; b: 3 × 10 = 30 → b, toda a quantidade.
        let m = npc_market(&[("a", 2), ("b", 10)]);
        let got = sell(&inv(&[("a", 10), ("b", 3)]), &m).unwrap();
        assert_eq!(got, SellPlan { item: "b".into(), qty: 3, quote: npc_route(10) });
    }

    #[test]
    fn npc_route_used_when_it_pays_more() {
        // GE: mais barata 10 → anunciaria 9; NPC paga 12 → NPC.
        let orders = [order("o1", "x", "bar", 5, 10), order("o2", "y", "bar", 5, 11)];
        let m = market(&orders, &[npc_pays("bar", 12)], &hist(&[("bar", 10)]));
        let got = sell(&inv(&[("bar", 2)]), &m).unwrap();
        assert_eq!(got.quote, npc_route(12));
        // Sem o NPC, o mesmo item vai ao GE a 9.
        let m = market(&orders, &[], &hist(&[("bar", 10)]));
        assert_eq!(sell(&inv(&[("bar", 2)]), &m).unwrap().quote, SellQuote { route: SellRoute::Ge { price: 9 } });
    }

    #[test]
    fn skips_already_listed_item() {
        let m = npc_market(&[("a", 2), ("b", 10)]);
        let mine = [order("m1", ME, "b", 3, 12)];
        let got = surplus_to_sell(&inv(&[("a", 10), ("b", 3)]), &set(&[]), &Loadout::default(), &GearPool::default(),
            &m, &mine, 1, 1, &set(&[]), &set(&[])).unwrap();
        assert_eq!(got.item, "a");
    }

    #[test]
    fn no_ge_sell_when_order_limit_reached() {
        // gem: só GE (40/unid). bar: GE paga 19, NPC paga 12 → no limite, bar sai pelo NPC.
        let orders = [
            order("o1", "x", "gem", 5, 41), order("o2", "y", "gem", 5, 41),
            order("o3", "x", "bar", 5, 20), order("o4", "y", "bar", 5, 20),
        ];
        let m = market(&orders, &[npc_pays("bar", 12)], &hist(&[("gem", 40), ("bar", 20)]));
        let i = inv(&[("gem", 5), ("bar", 2)]);
        let free = surplus_to_sell(&i, &set(&[]), &Loadout::default(), &GearPool::default(), &m, &[], 0, 1, &set(&[]), &set(&[])).unwrap();
        assert_eq!(free.item, "gem");
        assert_eq!(free.quote.route, SellRoute::Ge { price: 40 });
        let full = surplus_to_sell(&i, &set(&[]), &Loadout::default(), &GearPool::default(), &m, &[], MAX_ACTIVE_ORDERS, 1,
            &set(&[]), &set(&[])).unwrap();
        assert_eq!(full, SellPlan { item: "bar".into(), qty: 2, quote: npc_route(12) });
    }

    #[test]
    fn ignores_items_below_min_value() {
        let m = npc_market(&[("a", 2), ("b", 10)]);
        let i = inv(&[("a", 10), ("b", 3)]);
        let go = |min| surplus_to_sell(&i, &set(&[]), &Loadout::default(), &GearPool::default(), &m, &[], 0, min, &set(&[]), &set(&[]));
        assert_eq!(go(25).unwrap().item, "b"); // a (20) abaixo, b (30) passa
        assert_eq!(go(31), None);
    }

    #[test]
    fn sell_qty_capped_per_cycle_by_units_and_value() {
        // 100 × 1 ouro → teto de 20 unidades.
        assert_eq!(sell(&inv(&[("a", 100)]), &npc_market(&[("a", 1)])).unwrap().qty, MAX_SELL_UNITS_PER_CYCLE);
        // 100 × 50 ouro → teto de valor: 400 / 50 = 8 unidades.
        assert_eq!(sell(&inv(&[("a", 100)]), &npc_market(&[("a", 50)])).unwrap().qty, 8);
        // Uma unidade acima do teto de valor ainda vende 1 (senão nunca venderia).
        assert_eq!(sell(&inv(&[("a", 3)]), &npc_market(&[("a", 500)])).unwrap().qty, 1);
    }

    #[test]
    fn never_sells_more_than_owned() {
        // Pilhas espalhadas somam (3 + 4); slot com quantidade negativa/zero não conta.
        let got = sell(&inv(&[("a", 3), ("b", 0), ("a", 4), ("a", -5)]), &npc_market(&[("a", 1), ("b", 9)])).unwrap();
        assert_eq!((got.item.as_str(), got.qty), ("a", 7));
    }

    #[test]
    fn recently_bought_item_not_sold() {
        let m = npc_market(&[("a", 2), ("b", 10)]);
        let got = surplus_to_sell(&inv(&[("a", 10), ("b", 3)]), &set(&[]), &Loadout::default(), &GearPool::default(),
            &m, &[], 0, 1, &set(&["b"]), &set(&[])).unwrap();
        assert_eq!(got.item, "a");
    }

    #[test]
    fn last_unit_of_chain_ingredient_kept_when_cheap() {
        let ing = set(&["ore", "gem"]);
        let go = |i: &[InventorySlot], m: &Market| surplus_to_sell(i, &set(&[]), &Loadout::default(), &GearPool::default(),
            m, &[], 0, 1, &set(&[]), &ing);
        let m = npc_market(&[("ore", 5), ("gem", LAST_UNIT_MIN_PRICE)]);
        assert_eq!(go(&inv(&[("ore", 1)]), &m), None); // última unidade barata: fica
        assert_eq!(go(&inv(&[("ore", 3)]), &m).unwrap().qty, 2); // vende o excedente, guarda 1
        assert_eq!(go(&inv(&[("gem", 1)]), &m).unwrap().qty, 1); // ≥ 50 ouro: pode vender a última
    }

    #[test]
    fn no_sell_when_market_empty() {
        assert_eq!(sell(&inv(&[("a", 10), ("b", 3)]), &Market::default()), None);
    }

    #[test]
    fn ingredient_codes_covers_chains_of_gear_within_level() {
        let item = |code: &str, ty: &str, level: i32, recipe: &[(&str, i32)]| Item {
            code: code.into(), name: code.into(), level, type_: ty.into(), subtype: String::new(),
            craft: (!recipe.is_empty()).then(|| CraftInfo {
                skill: "weaponcrafting".into(), level: 1, quantity: 1,
                items: recipe.iter().map(|(c, q)| RecipeItem { code: (*c).into(), quantity: *q }).collect(),
            }),
            effects: vec![], conditions: vec![],
        };
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item("copper_dagger", "weapon", 1, &[("copper_bar", 6)]),
            item("copper_bar", "resource", 1, &[("copper_ore", 10)]),
            item("iron_sword", "weapon", 20, &[("iron_bar", 6)]),
            item("cooked_chicken", "consumable", 1, &[("raw_chicken", 1)]),
        ]);
        assert_eq!(ingredient_codes(&k, 5), set(&["copper_bar", "copper_ore"]));
    }

    #[test]
    fn needed_codes_unites_gear_chain_and_item_task() {
        let item = |code: &str, recipe: &[(&str, i32)]| Item {
            code: code.into(), name: code.into(), level: 1, type_: "weapon".into(), subtype: String::new(),
            craft: (!recipe.is_empty()).then(|| CraftInfo {
                skill: "weaponcrafting".into(), level: 1, quantity: 1,
                items: recipe.iter().map(|(c, q)| RecipeItem { code: (*c).into(), quantity: *q }).collect(),
            }),
            effects: vec![], conditions: vec![],
        };
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item("copper_dagger", &[("copper_bar", 6)]),
            item("copper_bar", &[("copper_ore", 10)]),
            item("ash_plank", &[("ash_wood", 10)]),
        ]);
        let task = Some(ActiveTask { code: "ash_plank", kind: Some(TaskKind::Items), progress: 0, total: 5 });
        let got = crate::brain::utility::needed_codes(&k, Some("copper_dagger"), task);
        assert_eq!(got, set(&["copper_dagger", "copper_bar", "copper_ore", "ash_plank", "ash_wood"]));
        // Task de monstros ou concluída não protege nada.
        let done = Some(ActiveTask { code: "ash_plank", kind: Some(TaskKind::Items), progress: 5, total: 5 });
        assert_eq!(crate::brain::utility::needed_codes(&k, None, done), set(&[]));
    }

    // --- stale_order ----------------------------------------------------------------------

    #[test]
    fn stale_order_when_undercut() {
        let mine = [order("m1", ME, "bar", 5, 20)];
        let m = market(&[order("o1", "x", "bar", 5, 19)], &[], &hist(&[("bar", 20)]));
        assert_eq!(stale_order(&mine, &m, 0, &HashMap::new()), Some("m1".into()));
        // Concorrente no MESMO preço não é undercut.
        let m = market(&[order("o1", "x", "bar", 5, 20)], &[], &hist(&[("bar", 20)]));
        assert_eq!(stale_order(&mine, &m, 0, &HashMap::new()), None);
    }

    #[test]
    fn stale_order_when_old() {
        let mine = [order("m1", ME, "bar", 5, 20)];
        let m = Market::default();
        let seen = HashMap::from([("m1".to_string(), 10)]);
        assert_eq!(stale_order(&mine, &m, 10 + STALE_ORDER_TICKS - 1, &seen), None);
        assert_eq!(stale_order(&mine, &m, 10 + STALE_ORDER_TICKS, &seen), Some("m1".into()));
        // Sem first_seen → tratada como recém-vista (não velha).
        assert_eq!(stale_order(&mine, &m, 10_000, &HashMap::new()), None);
        // Ordem de COMPRA própria nunca é "stale" por esta política.
        let mut buy = order("m2", ME, "bar", 5, 20);
        buy.type_ = "buy".into();
        let seen = HashMap::from([("m2".to_string(), 0)]);
        assert_eq!(stale_order(&[buy], &m, 10_000, &seen), None);
    }

    #[test]
    fn stale_order_picks_lowest_id_only_one() {
        let mine = [order("m3", ME, "bar", 5, 20), order("m1", ME, "gem", 5, 50), order("m2", ME, "bar", 5, 20)];
        let m = market(&[order("o1", "x", "bar", 5, 10)], &[], &hist(&[("bar", 12)]));
        let seen = HashMap::from([("m1".to_string(), 0)]);
        // m2 e m3 furados, m1 velho → o menor id.
        assert_eq!(stale_order(&mine, &m, STALE_ORDER_TICKS, &seen), Some("m1".into()));
        assert_eq!(stale_order(&mine, &m, 0, &seen), Some("m2".into()));
    }

    // --- review da Task 4: I1 (despejo no NPC), I2 (isca), I3 (cadeia profunda da task) ------

    #[test]
    fn npc_fallback_skipped_when_ge_listing_far_above_npc_price() {
        // Book fino (1 listagem, sem histórico): o GE é descartado e sell_quote cai no NPC (200),
        // mas há sinal de 5000 no GE → não despeja.
        let m = market(&[order("o1", "x", "rare", 1, 5000)], &[npc_pays("rare", 200)], &HashMap::new());
        assert_eq!(sell(&inv(&[("rare", 2)]), &m), None);
        // Mediana de histórico alta também é sinal (sem listagens).
        let m = market(&[], &[npc_pays("rare", 200)], &hist(&[("rare", 600)]));
        assert_eq!(sell(&inv(&[("rare", 2)]), &m), None);
        // Fallback por limite de ordens: GE são (40) ≥ 3 × NPC (12) → não despeja no NPC.
        let orders = [order("o1", "x", "gem", 5, 41), order("o2", "y", "gem", 5, 41)];
        let m = market(&orders, &[npc_pays("gem", 12)], &hist(&[("gem", 40)]));
        let full = surplus_to_sell(&inv(&[("gem", 5)]), &set(&[]), &Loadout::default(), &GearPool::default(), &m, &[],
            MAX_ACTIVE_ORDERS, 1, &set(&[]), &set(&[]));
        assert_eq!(full, None);
    }

    #[test]
    fn npc_fallback_used_when_no_ge_signal() {
        let m = market(&[], &[npc_pays("rare", 200)], &HashMap::new());
        assert_eq!(sell(&inv(&[("rare", 2)]), &m).unwrap(), SellPlan { item: "rare".into(), qty: 2, quote: npc_route(200) });
    }

    #[test]
    fn npc_fallback_used_when_ge_only_slightly_above_npc() {
        // 500 < 3 × 200: o GE não é sinal forte o bastante para segurar a venda.
        let m = market(&[order("o1", "x", "rare", 1, 500)], &[npc_pays("rare", 200)], &HashMap::new());
        assert_eq!(sell(&inv(&[("rare", 2)]), &m).unwrap().quote, npc_route(200));
    }

    #[test]
    fn bait_listing_does_not_make_own_order_stale_forever() {
        // Mediana 20 → piso 10. A isca a 1 é a mais barata, mas o preço que postaríamos (0→1) fica
        // abaixo do piso: a cotação do GE não existe → a ordem própria NÃO está furada.
        let mine = [order("m1", ME, "bar", 5, 19)];
        let orders = [order("bait", "z", "bar", 1, 1), order("o1", "x", "bar", 5, 20), order("o2", "y", "bar", 5, 20)];
        let m = market(&orders, &[], &hist(&[("bar", 20)]));
        assert_eq!(stale_order(&mine, &m, 0, &HashMap::new()), None);
    }

    #[test]
    fn real_undercut_still_makes_order_stale() {
        let mine = [order("m1", ME, "bar", 5, 20)];
        let orders = [order("o1", "x", "bar", 5, 18), order("o2", "y", "bar", 5, 20)];
        let m = market(&orders, &[], &hist(&[("bar", 20)]));
        assert_eq!(stale_order(&mine, &m, 0, &HashMap::new()), Some("m1".into()));
    }

    #[test]
    fn needed_codes_covers_deep_item_task_chain() {
        let item = |code: &str, recipe: &[(&str, i32)]| Item {
            code: code.into(), name: code.into(), level: 1, type_: "ring".into(), subtype: String::new(),
            craft: (!recipe.is_empty()).then(|| CraftInfo {
                skill: "jewelrycrafting".into(), level: 1, quantity: 1,
                items: recipe.iter().map(|(c, q)| RecipeItem { code: (*c).into(), quantity: *q }).collect(),
            }),
            effects: vec![], conditions: vec![],
        };
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item("copper_ring", &[("copper_bar", 6)]),
            item("copper_bar", &[("copper_ore", 10)]),
        ]);
        let task = Some(ActiveTask { code: "copper_ring", kind: Some(TaskKind::Items), progress: 1, total: 3 });
        let got = crate::brain::utility::needed_codes(&k, None, task);
        assert_eq!(got, set(&["copper_ring", "copper_bar", "copper_ore"]));
    }
}
