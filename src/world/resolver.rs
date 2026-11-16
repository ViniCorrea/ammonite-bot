// Resolvedor recursivo de cadeias de craft: "produzir `qty` de `item`" → a PRÓXIMA
// necessidade concreta (coletar / fabricar / sacar do banco / bloqueado por skill) e o
// esforço esperado (em ações) da cadeia INTEIRA restante. Puro: sem I/O, sem async.
use crate::models::{InventorySlot, ItemStack, Skills};
use crate::world::knowledge::Knowledge;

// Estoque possuído: inventário + banco. Emprestado (sem cópia) do estado do tick.
pub struct Owned<'a> {
    pub inventory: &'a [InventorySlot],
    pub bank: &'a [ItemStack],
}

#[derive(Debug, Clone, PartialEq)]
pub enum Need {
    Gather { resource: String, item: String, qty: i32 },
    Craft { item: String, qty: i32 },
    Withdraw { items: Vec<(String, i32)> },
    Blocked { skill: String, level: i32 },
    Unresolvable,
    Done,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    pub next: Need,
    // Ações esperadas da cadeia inteira restante. Pode ser f64::INFINITY (cadeia
    // inresolvível): quem chama deve comparar com `total_cmp` e/ou checar `is_finite()` —
    // aritmética com infinito gera NaN (inf - inf, inf / inf), que quebra comparações.
    pub effort: f64,
    pub needs_skills: Vec<(String, i32)>,
}

// Profundidade máxima da árvore de receitas (raiz = 0). Cadeias reais têm ~3-4 níveis;
// 6 dá folga e impede explosão em catálogo malformado.
pub const MAX_DEPTH: usize = 6;

// Nó da árvore expandida. `short` = quanto falta PRODUZIR depois de descontar o estoque;
// `from_bank` = quanto deste nó é coberto pelo banco (vira Withdraw antes de ser usado).
struct Node<'a> {
    item: &'a str,
    qty: i32, // quanto o pai pediu deste nó (o lote decide "1 craft na mão" com qty / crafts do pai)
    from_bank: i32,
    short: i32,
    kind: Kind<'a>,
}

enum Kind<'a> {
    Covered,                       // short == 0: o estoque cobre tudo
    Raw { resource: &'a str },     // folha crua com fonte de coleta
    // Folha crua cuja única fonte exige skill de coleta acima da atual (lacuna → Blocked).
    RawBlocked { skill: &'a str, level: i32 },
    Craft { skill: &'a str, level: i32, gap: bool, crafts: i32, children: Vec<Node<'a>> },
    Unresolvable,                  // sem fonte / ciclo / profundidade / sem workshop
}

// Estado mutável da expansão (um passe depth-first).
struct Expander<'a, 's> {
    k: &'a Knowledge,
    skills: &'s Skills,
    // code -> (inventário, banco) ainda NÃO alocados a nenhum nó. Compartilhado pela árvore
    // inteira: um ore usado num ramo não é contado de novo noutro.
    // PERF: BTreeMap (não HashMap) por determinismo de iteração; nunca iteramos aqui, mas o
    // custo O(log n) num mapa de ~dezenas de códigos é irrelevante (bot I/O-bound).
    pool: std::collections::BTreeMap<&'a str, (i32, i32)>,
    // Total faltante por item cru na cadeia inteira (o Gather devolve o total p/ o chamador
    // poder coletar em lote).
    gather_totals: std::collections::BTreeMap<&'a str, i32>,
    // Lacunas de skill (skill, nível) na ordem em que aparecem; maior nível por skill.
    needs_skills: Vec<(String, i32)>,
    effort: f64,
    unresolvable: bool,
    // Caminho da raiz até o nó atual (guarda de ciclo).
    // PERF: Vec + contains linear — profundidade ≤ MAX_DEPTH, então O(6); um HashSet
    // custaria mais (hash + alocação) do que varrer 6 ponteiros.
    path: Vec<&'a str>,
    max_depth: usize,
    // Modo em lote por craft (resolve_batched): fabrica assim que 1 craft cabe na mão.
    batch: bool,
    // Inventário REAL (sem a sobra "a produzir" que o pool ganha): o teste "1 craft na mão"
    // tem de olhar só o que existe, senão emitiria um craft que a API recusaria (478).
    real_inv: std::collections::BTreeMap<&'a str, i32>,
}

impl<'a, 's> Expander<'a, 's> {
    fn take(&mut self, item: &'a str, qty: i32) -> (i32, i32) {
        let Some(e) = self.pool.get_mut(item) else { return (qty, 0) };
        let inv = e.0.min(qty);
        e.0 -= inv;
        let bank = e.1.min(qty - inv);
        e.1 -= bank;
        (qty - inv - bank, bank)
    }

    fn gap(&mut self, skill: &str, level: i32) {
        match self.needs_skills.iter_mut().find(|(s, _)| s == skill) {
            Some(e) => e.1 = e.1.max(level),
            None => self.needs_skills.push((skill.to_string(), level)),
        }
    }

    fn expand(&mut self, item: &'a str, qty: i32, depth: usize) -> Node<'a> {
        let (short, from_bank) = self.take(item, qty);
        let mut node = Node { item, qty, from_bank, short, kind: Kind::Covered };
        if short <= 0 { return node; }
        if depth > self.max_depth || self.path.contains(&item) {
            self.unresolvable = true;
            node.kind = Kind::Unresolvable;
            return node;
        }
        node.kind = match self.k.recipe(item) {
            Some(r) if r.quantity > 0 && !self.k.workshop_tiles(&r.skill).is_empty() => {
                let gap = r.level > self.skills.level(&r.skill);
                if gap { self.gap(&r.skill, r.level); }
                // Cada craft rende r.quantity unidades → crafts = ceil(short / rendimento).
                let crafts = (short + r.quantity - 1) / r.quantity;
                self.effort += crafts as f64;
                self.path.push(item);
                // Filhos na ordem da receita (determinístico).
                let children = r.items.iter()
                    .map(|ing| self.expand(&ing.code, ing.quantity * crafts, depth + 1))
                    .collect();
                self.path.pop();
                // Sobra do último craft (rendimento > falta) volta ao pool como estoque "a
                // produzir": outro ramo que precise do mesmo intermediário a consome em vez de
                // fabricar a sua cópia → demanda somada por item, ceil(total/rendimento) crafts.
                // Seguro para o `next`: o produtor é sempre a 1ª ocorrência na DFS, que é também
                // a ordem do `next`, então o craft dele acontece antes de o consumidor ser usado.
                let surplus = crafts * r.quantity - short;
                if surplus > 0 { self.pool.entry(item).or_default().0 += surplus; }
                Kind::Craft { skill: &r.skill, level: r.level, gap, crafts, children }
            }
            Some(_) => { self.unresolvable = true; Kind::Unresolvable }
            None => match self.k.best_drop_source(item, self.skills) {
                Some((resource, per_unit)) => {
                    self.effort += short as f64 * per_unit;
                    *self.gather_totals.entry(item).or_default() += short;
                    Kind::Raw { resource }
                }
                // Nenhuma fonte dentro da skill: se existe recurso (com tile) em nível mais alto,
                // é uma lacuna de skill de COLETA (treinável), não ausência de fonte.
                None => match self.k.lowest_level_source(item) {
                    Some(res) => {
                        self.gap(&res.skill, res.level);
                        // Esforço como se a lacuna fechasse: mesma fórmula de best_drop_source
                        // (rate "1 em N" / quantidade média por drop) aplicada a esta fonte.
                        let per_unit = res.drops.iter().find(|d| d.code == item)
                            .map_or(1.0, |d| d.rate.max(1) as f64 / ((d.min_quantity + d.max_quantity) as f64 / 2.0).max(1.0));
                        self.effort += short as f64 * per_unit;
                        Kind::RawBlocked { skill: &res.skill, level: res.level }
                    }
                    None => { self.unresolvable = true; Kind::Unresolvable }
                },
            },
        };
        node
    }

    // Próxima ação para produzir o `short` de um nó (pós-ordem: filhos antes do pai).
    // `per_craft` = quanto 1 craft do PAI consome deste nó (None na raiz); só o lote o usa.
    fn next(&self, node: &Node<'a>, per_craft: Option<i32>) -> Need {
        match &node.kind {
            Kind::Covered => Need::Done,
            Kind::Unresolvable => Need::Unresolvable,
            Kind::RawBlocked { skill, level } => Need::Blocked { skill: skill.to_string(), level: *level },
            Kind::Raw { resource } => {
                let total = self.gather_totals.get(node.item).copied().unwrap_or(node.short);
                // Lote: só o que falta para o PRÓXIMO craft do pai (≥ 1), nunca acima do total.
                let qty = match (self.batch, per_craft) {
                    (true, Some(per)) => (per - self.in_hand(node.item)).clamp(1, total.max(1)),
                    _ => total,
                };
                Need::Gather { resource: resource.to_string(), item: node.item.to_string(), qty }
            }
            Kind::Craft { skill, level, gap, crafts, children } => {
                // Subárvore de uma receita fora do alcance: nada de coletar/sacar para ela.
                if *gap { return Need::Blocked { skill: skill.to_string(), level: *level }; }
                // Lote: ingredientes de 1 craft já NA MÃO (inventário real) → fabrica agora, antes
                // de sacar/coletar o resto. Mantém o inventário pequeno (cadeias maiores que a
                // capacidade terminam) ao custo de mais idas ao workshop.
                if self.batch && children.iter().all(|c| self.in_hand(c.item) >= c.qty / crafts) {
                    return Need::Craft { item: node.item.to_string(), qty: 1 };
                }
                // Ingredientes deste craft guardados no banco: um único saque agrupado. No lote,
                // só o que falta para o PRÓXIMO craft (por − na mão): saque grande enchia a
                // mochila e travava o saque/coleta do ingrediente seguinte (review da Task 5).
                let items: Vec<(String, i32)> = children.iter()
                    .filter(|c| c.from_bank > 0)
                    .map(|c| {
                        let q = if self.batch { c.from_bank.min(c.qty / crafts - self.in_hand(c.item)) } else { c.from_bank };
                        (c.item.to_string(), q)
                    })
                    .filter(|(_, q)| *q > 0)
                    .collect();
                if !items.is_empty() { return Need::Withdraw { items }; }
                // No lote, desce primeiro no ingrediente que AINDA não tem 1 craft na mão (senão
                // seguiria coletando o 1º filho até o total da cadeia, sem nunca fabricar).
                let pending = |c: &&Node<'a>| c.short > 0 && (!self.batch || self.in_hand(c.item) < c.qty / crafts);
                match children.iter().find(pending).or_else(|| children.iter().find(|c| c.short > 0)) {
                    Some(c) => self.next(c, Some(c.qty / crafts)),
                    None => Need::Craft { item: node.item.to_string(), qty: *crafts },
                }
            }
        }
    }
}

impl<'a, 's> Expander<'a, 's> {
    fn in_hand(&self, item: &str) -> i32 { self.real_inv.get(item).copied().unwrap_or(0) }
}

// Resolve "produzir `qty` de `item`" contra o estoque possuído (inventário primeiro, depois
// banco). `effort` = ações esperadas da cadeia inteira restante (coletas + 1 por craft),
// calculado como se as lacunas de skill estivessem fechadas (o treino é somado por quem chama);
// saques não contam. Inresolvível → effort infinito. `Craft{qty}` = número de crafts (o
// `quantity` do endpoint de crafting), não unidades produzidas.
//
// PERF: O(nós da árvore × recursos) — cada folha crua chama best_drop_source, que varre os
// recursos. Árvores reais têm ~10 nós e o catálogo ~50 recursos: microssegundos, contra um
// cooldown de segundos (project_cpu_budget_cooldown). Se virar hot path (ex.: avaliar todo o
// catálogo por tick), memoizar best_drop_source por item dentro do tick.
pub fn resolve(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32) -> Resolution {
    resolve_with(k, skills, owned, item, qty, MAX_DEPTH, false)
}

// Igual a `resolve` (mesma árvore, mesmo esforço, mesmas lacunas), mas o `next` trabalha EM
// LOTE POR CRAFT: um craft cujos ingredientes de 1 unidade de receita já estão no inventário
// sai primeiro (Craft{qty: 1}), e o Gather pede só o que falta para o próximo craft do pai.
// É o modo do L1 (staging de capacidade, spec slice 3 Goal 5): o inventário nunca precisa
// guardar a matéria-prima da cadeia inteira (ex.: 60+ ore) — barras prontas podem ir ao banco
// e voltam por Withdraw. Custo: mais idas e voltas entre recurso e workshop.
pub fn resolve_batched(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32) -> Resolution {
    resolve_with(k, skills, owned, item, qty, MAX_DEPTH, true)
}

// Igual a `resolve`, com a guarda de profundidade explícita (testes isolam a guarda de ciclo).
#[cfg(test)]
fn resolve_with_depth(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, max_depth: usize) -> Resolution {
    resolve_with(k, skills, owned, item, qty, max_depth, false)
}

fn resolve_with(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, max_depth: usize, batch: bool) -> Resolution {
    if qty <= 0 { return Resolution { next: Need::Done, effort: 0.0, needs_skills: vec![] }; }
    let mut pool: std::collections::BTreeMap<&str, (i32, i32)> = std::collections::BTreeMap::new();
    for s in owned.inventory { pool.entry(s.code.as_str()).or_default().0 += s.quantity.max(0); }
    for s in owned.bank { pool.entry(s.code.as_str()).or_default().1 += s.quantity.max(0); }
    // PERF: um 2º mapa só com o inventário (o pool é mutado na expansão); ~dezenas de códigos.
    let real_inv = pool.iter().map(|(c, (i, _))| (*c, *i)).collect();
    let mut ex = Expander {
        batch, real_inv,
        k, skills, pool,
        gather_totals: Default::default(),
        needs_skills: vec![],
        effort: 0.0,
        unresolvable: false,
        path: vec![],
        max_depth,
    };
    let root = ex.expand(item, qty, 0);
    let next = if ex.unresolvable {
        Need::Unresolvable
    } else if root.from_bank > 0 && !matches!(root.kind, Kind::Craft { gap: true, .. }) {
        // O próprio alvo (ou parte dele) está no banco: saca antes de produzir o resto.
        Need::Withdraw { items: vec![(root.item.to_string(), root.from_bank)] }
    } else {
        ex.next(&root, None)
    };
    let effort = if ex.unresolvable { f64::INFINITY } else { ex.effort };
    Resolution { next, effort, needs_skills: ex.needs_skills }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{CraftInfo, DropRate, Item, MapContent, MapInteractions, MapTile, RecipeItem, Resource};
    use std::collections::BTreeMap;

    fn skills1() -> Skills {
        Skills { mining: 1, woodcutting: 1, fishing: 1, cooking: 1, alchemy: 1,
            weaponcrafting: 1, gearcrafting: 1, jewelrycrafting: 1 }
    }
    fn res(code: &str, drop: &str, rate: i32) -> Resource {
        Resource { code: code.to_string(), skill: "mining".to_string(), level: 1,
            drops: vec![DropRate { code: drop.to_string(), rate, min_quantity: 1, max_quantity: 1 }] }
    }
    fn tile(x: i32, y: i32, type_: &str, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: type_.to_string(), code: code.to_string() }) } }
    }
    fn raw(code: &str) -> Item {
        Item { code: code.to_string(), name: code.to_string(), level: 1, type_: "resource".to_string(),
            subtype: String::new(), craft: None, effects: vec![], conditions: vec![] }
    }
    fn crafted(code: &str, skill: &str, level: i32, yield_: i32, ings: &[(&str, i32)]) -> Item {
        let items = ings.iter().map(|(c, q)| RecipeItem { code: c.to_string(), quantity: *q }).collect();
        Item { craft: Some(CraftInfo { skill: skill.to_string(), level, items, quantity: yield_ }), ..raw(code) }
    }
    fn maps() -> Vec<MapTile> {
        vec![tile(0, 0, "resource", "copper_rocks"), tile(1, 0, "workshop", "mining"),
             tile(2, 0, "workshop", "weaponcrafting")]
    }
    // Cadeia de referência: copper_ore (cru, 1 coleta/un) → copper_bar (3 ore) → copper_dagger (2 bar).
    fn chain(ore_rate: i32, bar_yield: i32, dagger_level: i32) -> Knowledge {
        Knowledge::build(
            vec![res("copper_rocks", "copper_ore", ore_rate)],
            maps(),
            vec![],
            vec![raw("copper_ore"),
                 crafted("copper_bar", "mining", 1, bar_yield, &[("copper_ore", 3)]),
                 crafted("copper_dagger", "weaponcrafting", dagger_level, 1, &[("copper_bar", 2)])],
        )
    }
    fn inv(items: &[(&str, i32)]) -> Vec<InventorySlot> {
        items.iter().enumerate()
            .map(|(i, (c, q))| InventorySlot { slot: i as i32 + 1, code: c.to_string(), quantity: *q }).collect()
    }
    fn bank(items: &[(&str, i32)]) -> Vec<ItemStack> {
        items.iter().map(|(c, q)| ItemStack { code: c.to_string(), quantity: *q }).collect()
    }
    fn gather(item: &str, qty: i32) -> Need {
        Need::Gather { resource: "copper_rocks".to_string(), item: item.to_string(), qty }
    }
    fn craft(item: &str, qty: i32) -> Need { Need::Craft { item: item.to_string(), qty } }

    // "Aplica" uma necessidade num inventário/banco simulados (como o jogo faria).
    fn apply(k: &Knowledge, need: &Need, inv: &mut BTreeMap<String, i32>, bank: &mut BTreeMap<String, i32>) {
        match need {
            Need::Gather { item, qty, .. } => *inv.entry(item.clone()).or_default() += qty,
            Need::Craft { item, qty } => {
                let r = k.recipe(item).unwrap();
                for ing in &r.items {
                    let e = inv.get_mut(&ing.code).expect("ingrediente ausente no craft");
                    *e -= ing.quantity * qty;
                    assert!(*e >= 0, "craft consumiu mais do que havia");
                }
                *inv.entry(item.clone()).or_default() += r.quantity * qty;
            }
            Need::Withdraw { items } => for (c, q) in items {
                let b = bank.get_mut(c).expect("saque de item ausente no banco");
                *b -= q;
                assert!(*b >= 0, "saque maior que o estoque do banco");
                *inv.entry(c.clone()).or_default() += q;
            },
            other => panic!("necessidade não aplicável: {other:?}"),
        }
    }
    // Itera o resolvedor aplicando cada necessidade até Done; devolve a sequência.
    fn run(k: &Knowledge, s: &Skills, inv0: &[(&str, i32)], bank0: &[(&str, i32)], item: &str, qty: i32) -> Vec<Need> {
        let mut inv: BTreeMap<String, i32> = inv0.iter().map(|(c, q)| (c.to_string(), *q)).collect();
        let mut bk: BTreeMap<String, i32> = bank0.iter().map(|(c, q)| (c.to_string(), *q)).collect();
        let mut seq = vec![];
        for _ in 0..50 {
            let i: Vec<InventorySlot> = inv.iter().filter(|(_, q)| **q > 0).enumerate()
                .map(|(n, (c, q))| InventorySlot { slot: n as i32 + 1, code: c.clone(), quantity: *q }).collect();
            let b: Vec<ItemStack> = bk.iter().filter(|(_, q)| **q > 0)
                .map(|(c, q)| ItemStack { code: c.clone(), quantity: *q }).collect();
            let r = resolve(k, s, &Owned { inventory: &i, bank: &b }, item, qty);
            if r.next == Need::Done { return seq; }
            apply(k, &r.next, &mut inv, &mut bk);
            seq.push(r.next);
        }
        panic!("resolvedor não convergiu: {seq:?}");
    }

    #[test]
    fn depth1_missing_raw_returns_gather() {
        let k = chain(1, 1, 1);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_bar", 1);
        assert_eq!(r.next, gather("copper_ore", 3));
        assert!(r.needs_skills.is_empty());
        assert_eq!(r.effort, 4.0); // 3 coletas + 1 craft
    }

    #[test]
    fn depth2_chain_returns_gather_then_craft_intermediate_then_craft_target() {
        let k = chain(1, 1, 1);
        let seq = run(&k, &skills1(), &[], &[], "copper_dagger", 1);
        assert_eq!(seq, vec![gather("copper_ore", 6), craft("copper_bar", 2), craft("copper_dagger", 1)]);
    }

    #[test]
    fn owned_stock_is_subtracted() {
        let k = chain(1, 1, 1);
        let i = inv(&[("copper_bar", 1), ("copper_ore", 2)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1);
        // falta 1 bar → 3 ore, tenho 2 → coleta 1
        assert_eq!(r.next, gather("copper_ore", 1));
        assert_eq!(r.effort, 3.0); // 1 coleta + 1 craft bar + 1 craft dagger
        // o próprio alvo possuído também conta
        let i = inv(&[("copper_dagger", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1);
        assert_eq!(r.next, Need::Done);
        assert_eq!(r.effort, 0.0);
    }

    #[test]
    fn bank_stock_returns_withdraw_before_gathering() {
        let k = chain(1, 1, 1);
        let b = bank(&[("copper_ore", 4)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_bar", 2);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 4)] });
        assert_eq!(r.effort, 4.0); // 2 coletas + 2 crafts (o saque não é contado)
        let seq = run(&k, &skills1(), &[], &[("copper_ore", 4)], "copper_bar", 2);
        assert_eq!(seq, vec![Need::Withdraw { items: vec![("copper_ore".to_string(), 4)] },
                             gather("copper_ore", 2), craft("copper_bar", 2)]);
        // inventário é consumido antes do banco: só o que falta sai do banco
        let i = inv(&[("copper_ore", 5)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &b }, "copper_bar", 2);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 1)] });
    }

    #[test]
    fn craft_quantity_per_craft_rounds_up() {
        let k = chain(1, 3, 1); // 1 craft de bar rende 3
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_bar", 4);
        assert_eq!(r.next, gather("copper_ore", 6)); // ceil(4/3)=2 crafts × 3 ore
        assert_eq!(r.effort, 8.0);
        let seq = run(&k, &skills1(), &[], &[], "copper_bar", 4);
        assert_eq!(seq, vec![gather("copper_ore", 6), craft("copper_bar", 2)]);
    }

    #[test]
    fn effort_sums_gathers_and_crafts() {
        let k = chain(2, 1, 1); // ore rate 1-em-2 → 2 coletas por unidade
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1);
        assert_eq!(r.effort, 6.0 * 2.0 + 2.0 + 1.0);
    }

    #[test]
    fn skill_gap_returns_blocked_and_lists_needs_skills() {
        let k = chain(1, 1, 5); // dagger exige weaponcrafting 5; tenho 1
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1);
        assert_eq!(r.next, Need::Blocked { skill: "weaponcrafting".to_string(), level: 5 });
        assert_eq!(r.needs_skills, vec![("weaponcrafting".to_string(), 5)]);
        assert_eq!(r.effort, 9.0); // calculado como se a skill estivesse satisfeita
        // lacuna num nó intermediário também bloqueia (a subárvore inteira)
        let mut s = skills1();
        s.mining = 0;
        let r = resolve(&k, &s, &Owned { inventory: &[], bank: &[] }, "copper_bar", 1);
        assert!(r.needs_skills.contains(&("mining".to_string(), 1)));
    }

    #[test]
    fn cyclic_recipe_terminates_unresolvable() {
        let k = Knowledge::build(vec![], maps(), vec![], vec![
            crafted("a", "mining", 1, 1, &[("b", 1)]),
            crafted("b", "mining", 1, 1, &[("a", 1)]),
        ]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "a", 1);
        assert_eq!(r.next, Need::Unresolvable);
        assert!(r.effort.is_infinite());
    }

    #[test]
    fn depth_guard_makes_deep_chain_unresolvable() {
        // i0 ← i1 ← ... ← i8 (cru com fonte): 9 níveis > guarda de 6
        let mut items: Vec<Item> = (0..8).map(|n| crafted(&format!("i{n}"), "mining", 1, 1, &[(&format!("i{}", n + 1), 1)])).collect();
        items.push(raw("i8"));
        let k = Knowledge::build(vec![res("copper_rocks", "i8", 1)], maps(), vec![], items);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "i0", 1);
        assert_eq!(r.next, Need::Unresolvable);
        // dentro da guarda resolve normalmente
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "i3", 1);
        assert_eq!(r.next, gather("i8", 1));
    }

    #[test]
    fn item_without_source_is_unresolvable() {
        let k = Knowledge::build(vec![], maps(), vec![], vec![
            raw("mystery_ore"), crafted("mystery_bar", "mining", 1, 1, &[("mystery_ore", 2)])]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "mystery_bar", 1);
        assert_eq!(r.next, Need::Unresolvable);
        // ...a menos que o estoque possuído cubra a folha
        let i = inv(&[("mystery_ore", 2)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "mystery_bar", 1);
        assert_eq!(r.next, craft("mystery_bar", 1));
        // item desconhecido do catálogo
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "nope", 1);
        assert_eq!(r.next, Need::Unresolvable);
    }

    #[test]
    fn qty_non_positive_is_done() {
        let k = chain(1, 1, 1);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 0);
        assert_eq!(r, Resolution { next: Need::Done, effort: 0.0, needs_skills: vec![] });
    }

    #[test]
    fn resolution_independent_of_hashmap_order() {
        // Dois recursos empatados (mesmo custo) dropando o mesmo ore; catálogos em ordens opostas.
        let build = |rev: bool| {
            let mut rs = vec![res("b_rocks", "copper_ore", 1), res("a_rocks", "copper_ore", 1)];
            let mut ms = maps();
            ms.push(tile(5, 5, "resource", "a_rocks"));
            ms.push(tile(6, 6, "resource", "b_rocks"));
            let mut its = vec![raw("copper_ore"),
                crafted("copper_bar", "mining", 1, 1, &[("copper_ore", 3)]),
                crafted("copper_dagger", "weaponcrafting", 1, 1, &[("copper_bar", 2)])];
            if rev { rs.reverse(); ms.reverse(); its.reverse(); }
            Knowledge::build(rs, ms, vec![], its)
        };
        let o = Owned { inventory: &[], bank: &[] };
        let r1 = resolve(&build(false), &skills1(), &o, "copper_dagger", 1);
        let r2 = resolve(&build(true), &skills1(), &o, "copper_dagger", 1);
        assert_eq!(r1, r2);
        assert_eq!(r1.next, Need::Gather { resource: "a_rocks".to_string(), item: "copper_ore".to_string(), qty: 6 });
    }

    // ---- fix da revisão: lacuna de skill de COLETA, intermediário compartilhado, guardas ----

    fn res_at(code: &str, drop: &str, level: i32) -> Resource {
        Resource { level, ..res(code, drop, 1) }
    }
    fn skills_mining(m: i32) -> Skills { Skills { mining: m, ..skills1() } }
    // copper_rocks (nv 1) → copper_ore; mithril_rocks (nv 20) e deep_rocks (nv 30) → mithril_ore.
    fn gathering_world() -> Knowledge {
        let mut ms = maps();
        ms.push(tile(3, 3, "resource", "mithril_rocks"));
        ms.push(tile(4, 4, "resource", "deep_rocks"));
        Knowledge::build(
            vec![res("copper_rocks", "copper_ore", 1), res_at("deep_rocks", "mithril_ore", 30),
                 res_at("mithril_rocks", "mithril_ore", 20)],
            ms, vec![],
            vec![raw("copper_ore"), raw("mithril_ore"),
                 crafted("mithril_bar", "mining", 1, 1, &[("mithril_ore", 3)]),
                 crafted("alloy", "mining", 1, 1, &[("copper_ore", 2), ("mithril_ore", 1)])],
        )
    }

    #[test]
    fn gathering_skill_gap_returns_blocked_with_needs_skills() {
        let k = gathering_world();
        let r = resolve(&k, &skills_mining(10), &Owned { inventory: &[], bank: &[] }, "mithril_bar", 1);
        assert_eq!(r.next, Need::Blocked { skill: "mining".to_string(), level: 20 }); // menor nível, não 30
        assert!(r.needs_skills.contains(&("mining".to_string(), 20)));
        assert!(r.effort.is_finite());
        assert_eq!(r.effort, 4.0); // 3 coletas (como se a lacuna fechasse) + 1 craft
    }

    #[test]
    fn no_source_at_any_level_is_unresolvable() {
        // Recurso existe mas sem tile conhecido → não há fonte em NENHUM nível.
        let k = Knowledge::build(vec![res_at("ghost_rocks", "ghost_ore", 20)], maps(), vec![],
            vec![raw("ghost_ore"), crafted("ghost_bar", "mining", 1, 1, &[("ghost_ore", 1)])]);
        let r = resolve(&k, &skills_mining(10), &Owned { inventory: &[], bank: &[] }, "ghost_bar", 1);
        assert_eq!(r.next, Need::Unresolvable);
        assert!(r.needs_skills.is_empty());
        assert!(r.effort.is_infinite());
    }

    #[test]
    fn blocked_gathering_gap_does_not_hide_earlier_gatherable_sibling() {
        let k = gathering_world();
        let s = skills_mining(10);
        let r = resolve(&k, &s, &Owned { inventory: &[], bank: &[] }, "alloy", 1);
        assert_eq!(r.next, gather("copper_ore", 2)); // irmão anterior coletável vem primeiro
        assert_eq!(r.needs_skills, vec![("mining".to_string(), 20)]);
        let i = inv(&[("copper_ore", 2)]);
        let r = resolve(&k, &s, &Owned { inventory: &i, bank: &[] }, "alloy", 1);
        assert_eq!(r.next, Need::Blocked { skill: "mining".to_string(), level: 20 });
    }

    #[test]
    fn shared_intermediate_in_two_branches_is_not_double_gathered() {
        // root ← [left 1, right 1]; left ← [shared 1]; right ← [shared 1]; shared rende 2 por craft (3 ore).
        // Demanda total de shared = 2 → 1 craft → 3 ore (não 2 crafts / 6 ore).
        let k = Knowledge::build(vec![res("copper_rocks", "copper_ore", 1)], maps(), vec![], vec![
            raw("copper_ore"),
            crafted("shared", "mining", 1, 2, &[("copper_ore", 3)]),
            crafted("left", "weaponcrafting", 1, 1, &[("shared", 1)]),
            crafted("right", "weaponcrafting", 1, 1, &[("shared", 1)]),
            crafted("root", "weaponcrafting", 1, 1, &[("left", 1), ("right", 1)]),
        ]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "root", 1);
        assert_eq!(r.next, gather("copper_ore", 3));
        assert_eq!(r.effort, 3.0 + 1.0 + 1.0 + 1.0 + 1.0);
        let seq = run(&k, &skills1(), &[], &[], "root", 1);
        assert_eq!(seq, vec![gather("copper_ore", 3), craft("shared", 1), craft("left", 1),
                             craft("right", 1), craft("root", 1)]);
        // demanda além da sobra: 2 + 3 = 5 → ceil(5/2) = 3 crafts → 9 ore
        let k2 = Knowledge::build(vec![res("copper_rocks", "copper_ore", 1)], maps(), vec![], vec![
            raw("copper_ore"),
            crafted("shared", "mining", 1, 2, &[("copper_ore", 3)]),
            crafted("left", "weaponcrafting", 1, 1, &[("shared", 2)]),
            crafted("right", "weaponcrafting", 1, 1, &[("shared", 3)]),
            crafted("root", "weaponcrafting", 1, 1, &[("left", 1), ("right", 1)]),
        ]);
        let r = resolve(&k2, &skills1(), &Owned { inventory: &[], bank: &[] }, "root", 1);
        assert_eq!(r.next, gather("copper_ore", 9));
        assert_eq!(r.effort, 9.0 + 3.0 + 3.0);
    }

    #[test]
    fn visited_path_cycle_guard_terminates_without_depth_guard() {
        // Guarda de profundidade desligada (usize::MAX): só o caminho visitado pode parar A→B→A
        // (sem ele, a recursão estouraria a pilha).
        let k = Knowledge::build(vec![], maps(), vec![], vec![
            crafted("a", "mining", 1, 1, &[("b", 1)]),
            crafted("b", "mining", 1, 1, &[("a", 1)]),
        ]);
        let r = resolve_with_depth(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "a", 1, usize::MAX);
        assert_eq!(r.next, Need::Unresolvable);
        assert!(r.effort.is_infinite());
    }

    #[test]
    fn recipe_without_workshop_is_unresolvable() {
        // Sem tile de workshop "mining" no mapa.
        let k = Knowledge::build(vec![res("copper_rocks", "copper_ore", 1)],
            vec![tile(0, 0, "resource", "copper_rocks")], vec![],
            vec![raw("copper_ore"), crafted("copper_bar", "mining", 1, 1, &[("copper_ore", 3)])]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_bar", 1);
        assert_eq!(r.next, Need::Unresolvable);
    }

    #[test]
    fn craftable_sibling_comes_before_blocked_sibling() {
        // ring ← [copper_bar 1, gem 1]; bar fabricável (ore no inventário); gem exige jewelrycrafting 5.
        // Ordem da receita: Craft bar primeiro; o gap do irmão só aparece em needs_skills. Depois → Blocked.
        let k = Knowledge::build(vec![res("copper_rocks", "copper_ore", 1)],
            { let mut m = maps(); m.push(tile(7, 7, "workshop", "jewelrycrafting")); m }, vec![],
            vec![raw("copper_ore"),
                 crafted("copper_bar", "mining", 1, 1, &[("copper_ore", 3)]),
                 crafted("gem", "jewelrycrafting", 5, 1, &[("copper_ore", 1)]),
                 crafted("ring", "jewelrycrafting", 1, 1, &[("copper_bar", 1), ("gem", 1)])]);
        let i = inv(&[("copper_ore", 3)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "ring", 1);
        assert_eq!(r.next, craft("copper_bar", 1));
        assert_eq!(r.needs_skills, vec![("jewelrycrafting".to_string(), 5)]);
        let i = inv(&[("copper_bar", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "ring", 1);
        assert_eq!(r.next, Need::Blocked { skill: "jewelrycrafting".to_string(), level: 5 });
    }

    // --- Modo em lote por craft (resolve_batched, Task 5 da slice 3) ---

    // Igual a `run`, mas com resolve_batched.
    fn run_batched(k: &Knowledge, s: &Skills, inv0: &[(&str, i32)], bank0: &[(&str, i32)], item: &str, qty: i32) -> Vec<Need> {
        let mut inv: BTreeMap<String, i32> = inv0.iter().map(|(c, q)| (c.to_string(), *q)).collect();
        let mut bk: BTreeMap<String, i32> = bank0.iter().map(|(c, q)| (c.to_string(), *q)).collect();
        let mut seq = vec![];
        for _ in 0..50 {
            let i: Vec<InventorySlot> = inv.iter().filter(|(_, q)| **q > 0).enumerate()
                .map(|(n, (c, q))| InventorySlot { slot: n as i32 + 1, code: c.clone(), quantity: *q }).collect();
            let b: Vec<ItemStack> = bk.iter().filter(|(_, q)| **q > 0)
                .map(|(c, q)| ItemStack { code: c.clone(), quantity: *q }).collect();
            let r = resolve_batched(k, s, &Owned { inventory: &i, bank: &b }, item, qty);
            if r.next == Need::Done { return seq; }
            apply(k, &r.next, &mut inv, &mut bk);
            seq.push(r.next);
        }
        panic!("resolvedor em lote não convergiu: {seq:?}");
    }

    #[test]
    fn batched_crafts_intermediate_as_soon_as_one_craft_is_in_hand() {
        // 3 ore = 1 barra: o modo em lote fabrica JÁ (não coleta os 6 da cadeia inteira).
        let k = chain(1, 1, 1);
        let i = inv(&[("copper_ore", 3)]);
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1);
        assert_eq!(r.next, craft("copper_bar", 1));
        // O modo normal continua coletando o total (comportamento da Task 2 intacto).
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1);
        assert_eq!(r.next, gather("copper_ore", 3));
    }

    #[test]
    fn batched_gathers_only_what_the_next_craft_needs() {
        let k = chain(1, 1, 1);
        let seq = run_batched(&k, &skills1(), &[], &[], "copper_dagger", 1);
        assert_eq!(seq, vec![gather("copper_ore", 3), craft("copper_bar", 1), gather("copper_ore", 3),
                             craft("copper_bar", 1), craft("copper_dagger", 1)]);
        // Mesmo esforço total que o modo normal (só a ordem muda).
        let a = resolve_batched(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1);
        let b = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1);
        assert_eq!(a.effort, b.effort);
    }

    #[test]
    fn batched_never_counts_virtual_surplus_as_in_hand() {
        // Barra rende 2: a sobra "a produzir" do 1º craft não pode habilitar um craft que
        // falharia ao vivo (478). Com 0 ore na mão, nada de Craft.
        let k = chain(1, 2, 1);
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 2);
        assert_eq!(r.next, gather("copper_ore", 3));
    }

    #[test]
    fn batched_withdraws_only_one_craft_from_bank() {
        // 6 ore no banco, adaga = 2 barras × 3 ore: o lote saca só o próximo craft (3), não os 6 —
        // um saque grande enchia a mochila e travava o saque do ingrediente seguinte.
        let k = chain(1, 1, 1);
        let b = bank(&[("copper_ore", 6)]);
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 3)] });
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 6)] });
        // Com o lote completo: nada a sacar, fabrica.
        let seq = run_batched(&k, &skills1(), &[], &[("copper_ore", 6)], "copper_dagger", 1);
        assert_eq!(seq.len(), 5, "{seq:?}");
    }

    #[test]
    fn batched_gathers_the_missing_ingredient_not_the_one_already_in_hand() {
        // Barra = 3 ore + 1 coal. Com 3 ore na mão (1 craft), o lote vai buscar o COAL; antes
        // seguia coletando ore (1º filho com falta) até o total da cadeia — estourava a mochila.
        let k = Knowledge::build(
            vec![res("copper_rocks", "copper_ore", 1), res("coal_rocks", "coal", 1)],
            vec![tile(0, 0, "resource", "copper_rocks"), tile(3, 0, "resource", "coal_rocks"),
                 tile(1, 0, "workshop", "mining"), tile(2, 0, "workshop", "weaponcrafting")],
            vec![],
            vec![raw("copper_ore"), raw("coal"),
                 crafted("copper_bar", "mining", 1, 1, &[("copper_ore", 3), ("coal", 1)]),
                 crafted("copper_dagger", "weaponcrafting", 1, 1, &[("copper_bar", 4)])],
        );
        let i = inv(&[("copper_ore", 3)]);
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1);
        assert_eq!(r.next, Need::Gather { resource: "coal_rocks".to_string(), item: "coal".to_string(), qty: 1 });
    }
}
