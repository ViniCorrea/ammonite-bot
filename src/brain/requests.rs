// Lógica PURA do quadro de pedidos (slice 5, Task 4): quem produz o quê, e a vista do banco
// descontada das reservas dos outros. O estado (pedidos, claims, reservas) mora em
// brain::account::RequestBoard; os candidatos da L1 (FulfillRequest, a espera do solicitante) em
// brain::utility. Nada aqui faz I/O nem pega lock.
use crate::brain::account::{Request, RequestId};
use crate::brain::loadout::GEAR_MAX_EFFORT_ACTIONS;
use crate::models::{ItemStack, Skills};
use crate::world::knowledge::Knowledge;
use crate::world::resolver::{resolve, Need, Owned};

/// Teto de esforço (ações esperadas) de um pedido para um produtor: 2× o da meta de gear. O
/// produtor faz isso no lugar do treino/coleta de papel (faixa ociosa), então pode ir mais longe que
/// uma meta própria; o orçamento (GoalBudget, chave fulfill:<id>) ainda corta em 2× o esforço.
pub const FULFILL_MAX_EFFORT_ACTIONS: f64 = GEAR_MAX_EFFORT_ACTIONS * 2.0;

/// Chave do pedido no GoalBudget (mesmo espaço de nomes das metas; o prefixo não colide com itens).
pub fn fulfill_key(id: RequestId) -> String { format!("fulfill:{id}") }

/// Esforço para um personagem com `skills` produzir `qty` de `item` a partir do BANCO (a vista dele,
/// já sem as reservas dos outros), sem mercado (pedido nunca gasta ouro) e SEM nenhuma lacuna de
/// skill na cadeia (nem de coleta). None = não consegue agora / inresolvível / acima de `cap`.
/// A escolha ignora o inventário e a posição: é estável entre ticks (invariante de slice 2/3).
// PERF: 1 resolve (O(nós × recursos)) por pedido aberto por tick; ≤ 30 pedidos, cold path.
// O PRODUTO no banco não conta: "atender" sacando o próprio item só o mudaria de lugar (e, com o
// cache do banco velho, viraria um saque recusado) — a unidade livre no banco o solicitante já vê.
pub fn producer_effort(k: &Knowledge, skills: &Skills, bank: &[ItemStack], item: &str, qty: i32, cap: f64) -> Option<f64> {
    let bank = without(bank, item);
    let r = resolve(k, skills, &Owned { inventory: &[], bank: &bank }, item, qty, None);
    let ok = r.effort.is_finite() && r.effort <= cap && r.needs_skills.is_empty()
        && !matches!(r.next, Need::Unresolvable | Need::Blocked { .. } | Need::Buy { .. });
    ok.then_some(r.effort)
}

/// Pedido que `producer` deve pegar: entre os Open de OUTROS solicitantes, fora os itens no
/// `skip` dele, os que ele consegue produzir (producer_effort ≤ cap); o de MENOR esforço, empate →
/// menor id. Devolve (id, esforço) — o esforço inicial do orçamento.
pub fn pick_request_with_effort(open: &[Request], producer: &str, skills: &Skills, bank: &[ItemStack], k: &Knowledge,
    cap: f64, skip: &[String]) -> Option<(RequestId, f64)> {
    open.iter()
        .filter(|r| r.is_open() && r.requester != producer && !skip.contains(&r.item))
        .filter_map(|r| producer_effort(k, skills, bank, &r.item, r.qty, cap).map(|e| (r.id, e)))
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
}

/// Como `pick_request_with_effort`, só o id.
pub fn pick_request(open: &[Request], producer: &str, skills: &Skills, bank: &[ItemStack], k: &Knowledge,
    cap: f64, skip: &[String]) -> Option<RequestId> {
    pick_request_with_effort(open, producer, skills, bank, k, cap, skip).map(|(id, _)| id)
}

/// `bank` sem as pilhas de `item`.
// PERF: clona o banco (dezenas de pilhas); só no caminho do quadro.
pub fn without(bank: &[ItemStack], item: &str) -> Vec<ItemStack> { bank.iter().filter(|b| b.code != item).cloned().collect() }

/// Orçamento de ações de um pedido: 3× o esforço (piso 40, teto 600). Mais folga que a meta de gear
/// (2×): a produção em lote anda entre recurso, workshops e banco a cada unidade, e esses Move
/// (que contam no orçamento) chegam a igualar o próprio trabalho.
pub fn fulfill_budget_for(effort: f64) -> u32 {
    let e = if effort.is_finite() && effort > 0.0 { effort } else { 0.0 };
    ((3.0 * e).ceil() as u32).clamp(crate::brain::budget::GEAR_BUDGET_MIN_ACTIONS, 600)
}

/// Banco visto por um personagem: o cache do banco menos o que está reservado para OUTROS
/// (`reserved` = (código, quantidade reservada para outros)). Satura em 0 (cache velho).
// PERF: O(banco × reservas) com reservas ≤ 30; clona o banco (dezenas de pilhas) por tick.
pub fn bank_minus_reserved(bank: &[ItemStack], reserved: &[(String, i32)]) -> Vec<ItemStack> {
    if reserved.is_empty() { return bank.to_vec(); }
    let mut left: Vec<(String, i32)> = reserved.to_vec();
    bank.iter().filter_map(|s| {
        let mut q = s.quantity;
        if let Some(r) = left.iter_mut().find(|(c, _)| *c == s.code) {
            let take = r.1.min(q.max(0));
            q -= take;
            r.1 -= take;
        }
        (q > 0).then(|| ItemStack { code: s.code.clone(), quantity: q })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::account::RequestBoard;
    use crate::world::models::{CraftInfo, DropRate, Item, MapContent, MapInteractions, MapTile, RecipeItem, Resource};

    fn item(code: &str, craft: Option<CraftInfo>) -> Item {
        Item { code: code.into(), name: code.into(), level: 1, type_: "resource".into(), subtype: String::new(),
            craft, effects: vec![], conditions: vec![] }
    }
    fn recipe(skill: &str, level: i32, ings: &[(&str, i32)]) -> Option<CraftInfo> {
        Some(CraftInfo { skill: skill.into(), level, quantity: 1,
            items: ings.iter().map(|(c, q)| RecipeItem { code: c.to_string(), quantity: *q }).collect() })
    }
    fn tile(x: i32, y: i32, t: &str, c: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() }
    }
    // ore (cru) → bar (mining 1, 3 ore) → sword (weaponcrafting 5, 2 bar); ring (jewelrycrafting 9);
    // gem: cru de um recurso de mining 30 (lacuna de coleta); epic: 400 ore (esforço alto).
    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "rocks".into(), skill: "mining".into(), level: 1,
                    drops: vec![DropRate { code: "ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] },
                 Resource { code: "deep".into(), skill: "mining".into(), level: 30,
                    drops: vec![DropRate { code: "gem".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(0, 0, "resource", "rocks"), tile(9, 9, "resource", "deep"), tile(1, 0, "workshop", "mining"),
                 tile(2, 0, "workshop", "weaponcrafting"), tile(3, 0, "workshop", "jewelrycrafting")],
            vec![],
            vec![item("ore", None), item("gem", None),
                 item("bar", recipe("mining", 1, &[("ore", 3)])),
                 item("sword", recipe("weaponcrafting", 5, &[("bar", 2)])),
                 item("ring", recipe("jewelrycrafting", 9, &[("bar", 1)])),
                 item("gem_ring", recipe("weaponcrafting", 1, &[("gem", 1)])),
                 item("epic", recipe("weaponcrafting", 1, &[("ore", 400)]))],
        )
    }
    fn smith() -> Skills { Skills { mining: 1, weaponcrafting: 5, ..Default::default() } }
    fn open_board(items: &[(&str, &str)]) -> Vec<Request> {
        let mut b = RequestBoard::default();
        for (it, who) in items { b.post(it, 1, who, 0).unwrap(); }
        b.open_for("smith")
    }

    #[test]
    fn pick_request_never_picks_blocked_or_over_cap_effort() {
        let k = world();
        // ring: jewelrycrafting 9 (lacuna de craft); gem_ring: gem só de recurso nível 30 (lacuna de
        // coleta); epic: 400 coletas > teto. Nenhum é escolhido.
        let open = open_board(&[("ring", "f"), ("gem_ring", "f"), ("epic", "g")]);
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &[]), None);
        // Com a espada (que ele faz) no quadro, é ela.
        let open = open_board(&[("ring", "f"), ("sword", "g"), ("epic", "g")]);
        let id = open.iter().find(|r| r.item == "sword").unwrap().id;
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &[]), Some(id));
        // Teto menor que o esforço (2 bar × 3 ore + 2 + 1 = 9) → nada.
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, 8.0, &[]), None);
        // Item no skip do produtor → nada.
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &["sword".into()]), None);
        // O próprio pedido nunca é escolhido.
        let open = open_board(&[("sword", "smith")]);
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &[]), None);
    }

    #[test]
    fn producer_position_independent_choice() {
        // A escolha não recebe posição nem inventário: mesmo resultado sempre; menor esforço vence,
        // empate → menor id; com o banco cobrindo as barras, o esforço cai.
        let k = world();
        let mut b = RequestBoard::default();
        let s1 = b.post("sword", 1, "f", 0).unwrap();
        let bar = b.post("bar", 1, "g", 0).unwrap();
        let s2 = b.post("sword", 1, "g", 0).unwrap();
        let open = b.open_for("smith");
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &[]), Some(bar), "bar (4) < sword (9)");
        let open: Vec<Request> = open.into_iter().filter(|r| r.id != bar).collect();
        assert_eq!(pick_request(&open, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &[]), Some(s1), "empate → menor id");
        let mut rev = open.clone();
        rev.reverse();
        assert_eq!(pick_request(&rev, "smith", &smith(), &[], &k, FULFILL_MAX_EFFORT_ACTIONS, &[]), Some(s1), "ordem da lista não importa");
        let _ = s2;
        let bank = vec![ItemStack { code: "bar".into(), quantity: 2 }];
        let (_, e) = pick_request_with_effort(&open, "smith", &smith(), &bank, &k, FULFILL_MAX_EFFORT_ACTIONS, &[]).unwrap();
        assert_eq!(e, 1.0, "barras no banco: só o craft da espada");
    }

    #[test]
    fn bank_view_subtracts_reservations_of_others() {
        let bank = vec![ItemStack { code: "bar".into(), quantity: 5 }, ItemStack { code: "ore".into(), quantity: 2 }];
        let t = |v: Vec<ItemStack>| v.into_iter().map(|s| (s.code, s.quantity)).collect::<Vec<_>>();
        assert_eq!(t(bank_minus_reserved(&bank, &[("bar".into(), 3)])), vec![("bar".to_string(), 2), ("ore".to_string(), 2)]);
        assert_eq!(t(bank_minus_reserved(&bank, &[("bar".into(), 9)])), vec![("ore".to_string(), 2)], "cache velho: satura em 0");
        assert_eq!(t(bank_minus_reserved(&bank, &[])), t(bank.clone()));
    }

    #[test]
    fn product_in_bank_is_not_production() {
        // Sem weaponcrafting 5 mas com a espada no banco: "atender" seria só sacá-la — não pega.
        let k = world();
        let weak = Skills { mining: 1, weaponcrafting: 1, ..Default::default() };
        let bank = vec![ItemStack { code: "sword".into(), quantity: 1 }];
        assert_eq!(producer_effort(&k, &weak, &bank, "sword", 1, FULFILL_MAX_EFFORT_ACTIONS), None);
        // Quem faz, faz do zero (a unidade no banco não é insumo).
        assert_eq!(producer_effort(&k, &smith(), &bank, "sword", 1, FULFILL_MAX_EFFORT_ACTIONS), Some(9.0));
    }

    #[test]
    fn fulfill_budget_is_three_times_effort() {
        assert_eq!(fulfill_budget_for(30.0), 90);
        assert_eq!(fulfill_budget_for(1.0), crate::brain::budget::GEAR_BUDGET_MIN_ACTIONS);
        assert_eq!(fulfill_budget_for(FULFILL_MAX_EFFORT_ACTIONS), 600);
        assert_eq!(fulfill_budget_for(f64::INFINITY), crate::brain::budget::GEAR_BUDGET_MIN_ACTIONS);
    }
}
