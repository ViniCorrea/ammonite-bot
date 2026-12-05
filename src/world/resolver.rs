// Resolvedor recursivo de cadeias de craft: "produzir `qty` de `item`" → a PRÓXIMA
// necessidade concreta (coletar / fabricar / sacar do banco / bloqueado por skill) e o
// esforço esperado (em ações) da cadeia INTEIRA restante. Puro: sem I/O, sem async.
use crate::models::{InventorySlot, ItemStack, Skills};
use crate::world::knowledge::Knowledge;
use crate::world::market::{buy_effort, may_spend, BuyOffer, Market};

/// Caçar um item: o monstro (que o personagem vence) e quantas AÇÕES custa cada unidade.
#[derive(Debug, Clone, PartialEq)]
pub struct Hunt {
    pub monster: String,
    pub actions_per_unit: f64,
}

/// código do item → a caça mais barata. Vazia = ninguém caça (o resolvedor de sempre).
pub type HuntTable = std::collections::BTreeMap<String, Hunt>;

/// Ações por abate: a luta e a recuperação.
pub const HUNT_ACTIONS_PER_KILL: f64 = 2.0;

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
    // Lacuna de skill: `skill` abaixo de `level`. `item`/`qty` = o NÓ bloqueado (slice 5, quadro de
    // pedidos): na lacuna de CRAFT é o item cuja receita exige a skill (o que um produtor pode
    // fabricar e deixar no banco) e `qty` o que falta dele; na lacuna de COLETA é o item cru.
    Blocked { skill: String, level: i32, item: String, qty: i32 },
    // Lutar contra `monster` até juntar `qty` de `item` (drop).
    Hunt { monster: String, item: String, qty: i32 },
    // Comprar `qty` (exatamente o que falta depois do estoque) pela oferta `offer` do mercado.
    Buy { item: String, qty: i32, offer: BuyOffer },
    Unresolvable,
    Done,
}

// Entrada de mercado do resolvedor (evita 3 parâmetros soltos): o snapshot, o ouro atual do
// personagem e quanto já foi gasto hoje (teto diário). `None` no lugar dele = slice 3 exata.
pub struct MarketCtx<'a> {
    pub market: &'a Market,
    pub gold: i32,
    pub spent_today: i32,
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
struct Node<'a, 's> {
    item: &'a str,
    qty: i32, // quanto o pai pediu deste nó (o lote decide "1 craft na mão" com qty / crafts do pai)
    from_bank: i32,
    short: i32,
    kind: Kind<'a, 's>,
}

enum Kind<'a, 's> {
    Covered,                       // short == 0: o estoque cobre tudo
    Raw { resource: &'a str },     // folha crua com fonte de coleta
    Hunted { monster: &'s str },   // folha crua obtida lutando
    // Folha crua cuja única fonte exige skill de coleta acima da atual (lacuna → Blocked).
    RawBlocked { skill: &'a str, level: i32 },
    Craft { skill: &'a str, level: i32, gap: bool, crafts: i32, children: Vec<Node<'a, 's>> },
    Unresolvable,                  // sem fonte / ciclo / profundidade / sem workshop
    // Comprar o `short` inteiro: mais barato que fabricar (ou única fonte). Filhos não expandidos.
    Buy { offer: BuyOffer },
}

// Cópia do estado mutável da expansão, tirada antes de expandir o caminho "fabricar" de um nó:
// se comprar vence, a subárvore inteira é desfeita (estoque alocado, coletas, lacunas, esforço,
// compras aninhadas e o orçamento que elas consumiram).
struct Snapshot<'a> {
    pool: std::collections::BTreeMap<&'a str, (i32, i32)>,
    gather_totals: std::collections::BTreeMap<&'a str, i32>,
    needs_skills: Vec<(String, i32)>,
    effort: f64,
    unresolvable: bool,
    gold: i32,
    spent: i32,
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
    // Mercado (None = slice 3 exata: nenhuma oferta é consultada nem snapshot tirado).
    market: Option<&'s Market>,
    // O que este personagem sabe caçar (vazia = como antes).
    hunts: &'s HuntTable,
    // Orçamento CORRENTE da resolução: cada compra escolhida desconta do ouro e soma ao gasto do
    // dia, então a 2ª compra é checada (may_spend) contra o que a 1ª já consumiu.
    gold: i32,
    spent: i32,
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

    // Nó = estoque primeiro (inventário, depois banco); o que falta (`short`) vem do caminho
    // mais barato entre FABRICAR (receita/coleta, slice 3) e COMPRAR (mercado). Comprar é
    // considerado em todo nó não coberto — folha crua, intermediário ou o item final — e só
    // vence se for ESTRITAMENTE mais barato (empate → fabrica) e couber no orçamento corrente.
    // Compra-se exatamente o `short`: o que o banco tem já saiu dele (vira Withdraw), nunca é
    // comprado de novo.
    // PERF: com mercado, cada nó não coberto tira um Snapshot (clona 2 BTreeMaps de ~dezenas de
    // códigos + needs_skills) e faz 1 buy_offer (HashMap + varredura das ordens do item). Árvores
    // têm ~10 nós e best_gear_goal resolve ~dezenas de itens 1x por tick (TickCache): bem abaixo
    // de 1 ms frente a um cooldown de segundos. Sem mercado nada disso roda.
    fn expand(&mut self, item: &'a str, qty: i32, depth: usize) -> Node<'a, 's> {
        let (short, from_bank) = self.take(item, qty);
        let mut node = Node { item, qty, from_bank, short, kind: Kind::Covered };
        if short <= 0 { return node; }
        let snap = self.market.is_some().then(|| self.snapshot());
        node.kind = self.make(item, short, depth);
        if let Some(snap) = snap {
            // Esforço de fabricar = o que a subárvore somou; inresolvível nela → infinito.
            let make_eff = if self.unresolvable && !snap.unresolvable { f64::INFINITY } else { self.effort - snap.effort };
            if let Some((offer, buy_eff, cost)) = self.buy_option(item, short, &snap)
                && buy_eff < make_eff
            {
                self.restore(snap);
                self.effort += buy_eff;
                self.gold -= cost;
                self.spent += cost;
                node.kind = Kind::Buy { offer };
            }
        }
        node
    }

    // Oferta de compra de `short` unidades que cabe no orçamento ANTERIOR à subárvore (se o nó
    // for comprado, as compras aninhadas dela são desfeitas): (oferta, esforço, custo em ouro).
    fn buy_option(&self, item: &str, short: i32, snap: &Snapshot) -> Option<(BuyOffer, f64, i32)> {
        let offer = self.market?.buy_offer(item, short)?;
        if !may_spend(snap.gold, offer.unit_price, short, snap.spent) { return None; }
        // may_spend já garantiu que o produto não estoura i32.
        let cost = offer.unit_price * short;
        let eff = buy_effort(offer.unit_price, short);
        Some((offer, eff, cost))
    }

    fn snapshot(&self) -> Snapshot<'a> {
        Snapshot {
            pool: self.pool.clone(), gather_totals: self.gather_totals.clone(),
            needs_skills: self.needs_skills.clone(), effort: self.effort,
            unresolvable: self.unresolvable, gold: self.gold, spent: self.spent,
        }
    }

    fn restore(&mut self, s: Snapshot<'a>) {
        self.pool = s.pool;
        self.gather_totals = s.gather_totals;
        self.needs_skills = s.needs_skills;
        self.effort = s.effort;
        self.unresolvable = s.unresolvable;
        self.gold = s.gold;
        self.spent = s.spent;
    }

    // Caminho "fabricar" (slice 3): receita, coleta, lacuna de skill ou inresolvível.
    fn make(&mut self, item: &'a str, short: i32, depth: usize) -> Kind<'a, 's> {
        if depth > self.max_depth || self.path.contains(&item) {
            self.unresolvable = true;
            return Kind::Unresolvable;
        }
        match self.k.recipe(item) {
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
            // Folha crua: coleta ao alcance contra caça, a mais barata (empate → coleta). Sem
            // coleta ao alcance, caçar vale mais que treinar a coleta.
            None => match (self.k.best_drop_source(item, self.skills), self.hunts.get(item)) {
                (gather, Some(hunt)) if gather.as_ref().is_none_or(|(_, per)| hunt.actions_per_unit < *per) => {
                    self.effort += short as f64 * hunt.actions_per_unit;
                    *self.gather_totals.entry(item).or_default() += short;
                    Kind::Hunted { monster: &hunt.monster }
                }
                (Some((resource, per_unit)), _) => {
                    self.effort += short as f64 * per_unit;
                    *self.gather_totals.entry(item).or_default() += short;
                    Kind::Raw { resource }
                }
                // Nenhuma fonte dentro da skill: se existe recurso (com tile) em nível mais alto,
                // é uma lacuna de skill de COLETA (treinável), não ausência de fonte.
                (None, _) => match self.k.lowest_level_source(item) {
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
        }
    }

    // Próxima ação para produzir o `short` de um nó (pós-ordem: filhos antes do pai).
    // `per_craft` = quanto 1 craft do PAI consome deste nó (None na raiz); só o lote o usa.
    fn next(&self, node: &Node<'a, 's>, per_craft: Option<i32>) -> Need {
        match &node.kind {
            Kind::Covered => Need::Done,
            Kind::Unresolvable => Need::Unresolvable,
            Kind::Buy { offer } => Need::Buy { item: node.item.to_string(), qty: node.short, offer: offer.clone() },
            Kind::RawBlocked { skill, level } => Need::Blocked { skill: skill.to_string(), level: *level, item: node.item.to_string(), qty: node.short },
            Kind::Hunted { monster } => {
                let total = self.gather_totals.get(node.item).copied().unwrap_or(node.short);
                let qty = match (self.batch, per_craft) {
                    (true, Some(per)) => (per - self.in_hand(node.item)).clamp(1, total.max(1)),
                    _ => total,
                };
                Need::Hunt { monster: monster.to_string(), item: node.item.to_string(), qty }
            }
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
                if *gap { return Need::Blocked { skill: skill.to_string(), level: *level, item: node.item.to_string(), qty: node.short }; }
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
                let pending = |c: &&Node<'a, 's>| c.short > 0 && (!self.batch || self.in_hand(c.item) < c.qty / crafts);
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
pub fn resolve(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, market: Option<&MarketCtx>) -> Resolution {
    resolve_with(k, skills, owned, item, qty, MAX_DEPTH, false, market, &HuntTable::new())
}

/// `resolve` podendo caçar o que está em `hunts`.
pub fn resolve_hunting(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, market: Option<&MarketCtx>, hunts: &HuntTable) -> Resolution {
    resolve_with(k, skills, owned, item, qty, MAX_DEPTH, false, market, hunts)
}

// Igual a `resolve` (mesma árvore, mesmo esforço, mesmas lacunas), mas o `next` trabalha EM
// LOTE POR CRAFT: um craft cujos ingredientes de 1 unidade de receita já estão no inventário
// sai primeiro (Craft{qty: 1}), e o Gather pede só o que falta para o próximo craft do pai.
// É o modo do L1 (staging de capacidade, spec slice 3 Goal 5): o inventário nunca precisa
// guardar a matéria-prima da cadeia inteira (ex.: 60+ ore) — barras prontas podem ir ao banco
// e voltam por Withdraw. Custo: mais idas e voltas entre recurso e workshop.
pub fn resolve_batched(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, market: Option<&MarketCtx>) -> Resolution {
    resolve_with(k, skills, owned, item, qty, MAX_DEPTH, true, market, &HuntTable::new())
}

/// `resolve_batched` podendo caçar o que está em `hunts`.
pub fn resolve_batched_hunting(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, market: Option<&MarketCtx>, hunts: &HuntTable) -> Resolution {
    resolve_with(k, skills, owned, item, qty, MAX_DEPTH, true, market, hunts)
}

// Igual a `resolve`, com a guarda de profundidade explícita (testes isolam a guarda de ciclo).
#[cfg(test)]
fn resolve_with_depth(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, max_depth: usize) -> Resolution {
    resolve_with(k, skills, owned, item, qty, max_depth, false, None, &HuntTable::new())
}

#[allow(clippy::too_many_arguments)]
fn resolve_with(k: &Knowledge, skills: &Skills, owned: &Owned, item: &str, qty: i32, max_depth: usize, batch: bool, market: Option<&MarketCtx>, hunts: &HuntTable) -> Resolution {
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
        market: market.map(|m| m.market),
        hunts,
        gold: market.map_or(0, |m| m.gold),
        spent: market.map_or(0, |m| m.spent_today),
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
            content: Some(MapContent { type_: type_.to_string(), code: code.to_string() }) }, ..Default::default() }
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
    // ---- caça de drops ----

    // casaco = 3 penas (só caem de monstro) + 1 minério.
    fn coat_world() -> Knowledge {
        Knowledge::build(vec![res("copper_rocks", "copper_ore", 1)], maps(), vec![],
            vec![raw("copper_ore"), raw("feather"), crafted("coat", "weaponcrafting", 1, 1, &[("feather", 3), ("copper_ore", 1)])])
    }

    fn hunts(entries: &[(&str, f64)]) -> HuntTable {
        entries.iter().map(|(item, per)| (item.to_string(), Hunt { monster: "chicken".into(), actions_per_unit: *per })).collect()
    }

    fn hunted(k: &Knowledge, owned_inv: &[(&str, i32)], item: &str, qty: i32, table: &HuntTable) -> Resolution {
        let inventory = inv(owned_inv);
        resolve_hunting(k, &skills1(), &Owned { inventory: &inventory, bank: &[] }, item, qty, None, table)
    }

    #[test]
    fn a_drop_ingredient_is_hunted_and_priced_by_the_drop_rate() {
        let k = coat_world();
        let r = hunted(&k, &[], "coat", 1, &hunts(&[("feather", 16.0)]));
        assert_eq!(r.next, Need::Hunt { monster: "chicken".into(), item: "feather".into(), qty: 3 });
        assert_eq!(r.effort, 3.0 * 16.0 + 1.0 + 1.0, "penas + minério + o craft");
        // Sem tabela é o resultado de sempre: não há como obter.
        let none = hunted(&k, &[], "coat", 1, &HuntTable::new());
        assert_eq!(none.next, Need::Unresolvable);
        assert!(!none.effort.is_finite());
    }

    #[test]
    fn stock_is_discounted_before_hunting() {
        let r = hunted(&coat_world(), &[("feather", 2)], "coat", 1, &hunts(&[("feather", 16.0)]));
        assert_eq!(r.next, Need::Hunt { monster: "chicken".into(), item: "feather".into(), qty: 1 });
    }

    #[test]
    fn the_cheaper_of_gathering_and_hunting_wins() {
        let k = coat_world();
        // Coletar minério custa 1 por unidade; caçar a 0.5 ganha, a 5 perde.
        let cheap = hunted(&k, &[], "copper_ore", 4, &hunts(&[("copper_ore", 0.5)]));
        assert_eq!(cheap.next, Need::Hunt { monster: "chicken".into(), item: "copper_ore".into(), qty: 4 });
        assert_eq!(cheap.effort, 2.0);
        let dear = hunted(&k, &[], "copper_ore", 4, &hunts(&[("copper_ore", 5.0)]));
        assert_eq!(dear.next, gather("copper_ore", 4));
        assert_eq!(dear.effort, 4.0);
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
            // Compra: o item chega ao inventário (o ouro/gasto é contabilizado por quem chama).
            Need::Buy { item, qty, .. } => *inv.entry(item.clone()).or_default() += qty,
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
            let r = resolve(k, s, &Owned { inventory: &i, bank: &b }, item, qty, None);
            if r.next == Need::Done { return seq; }
            apply(k, &r.next, &mut inv, &mut bk);
            seq.push(r.next);
        }
        panic!("resolvedor não convergiu: {seq:?}");
    }

    #[test]
    fn depth1_missing_raw_returns_gather() {
        let k = chain(1, 1, 1);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_bar", 1, None);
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
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, None);
        // falta 1 bar → 3 ore, tenho 2 → coleta 1
        assert_eq!(r.next, gather("copper_ore", 1));
        assert_eq!(r.effort, 3.0); // 1 coleta + 1 craft bar + 1 craft dagger
        // o próprio alvo possuído também conta
        let i = inv(&[("copper_dagger", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(r.next, Need::Done);
        assert_eq!(r.effort, 0.0);
    }

    #[test]
    fn bank_stock_returns_withdraw_before_gathering() {
        let k = chain(1, 1, 1);
        let b = bank(&[("copper_ore", 4)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_bar", 2, None);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 4)] });
        assert_eq!(r.effort, 4.0); // 2 coletas + 2 crafts (o saque não é contado)
        let seq = run(&k, &skills1(), &[], &[("copper_ore", 4)], "copper_bar", 2);
        assert_eq!(seq, vec![Need::Withdraw { items: vec![("copper_ore".to_string(), 4)] },
                             gather("copper_ore", 2), craft("copper_bar", 2)]);
        // inventário é consumido antes do banco: só o que falta sai do banco
        let i = inv(&[("copper_ore", 5)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &b }, "copper_bar", 2, None);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 1)] });
    }

    #[test]
    fn craft_quantity_per_craft_rounds_up() {
        let k = chain(1, 3, 1); // 1 craft de bar rende 3
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_bar", 4, None);
        assert_eq!(r.next, gather("copper_ore", 6)); // ceil(4/3)=2 crafts × 3 ore
        assert_eq!(r.effort, 8.0);
        let seq = run(&k, &skills1(), &[], &[], "copper_bar", 4);
        assert_eq!(seq, vec![gather("copper_ore", 6), craft("copper_bar", 2)]);
    }

    #[test]
    fn effort_sums_gathers_and_crafts() {
        let k = chain(2, 1, 1); // ore rate 1-em-2 → 2 coletas por unidade
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(r.effort, 6.0 * 2.0 + 2.0 + 1.0);
    }

    #[test]
    fn skill_gap_returns_blocked_and_lists_needs_skills() {
        let k = chain(1, 1, 5); // dagger exige weaponcrafting 5; tenho 1
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(r.next, Need::Blocked { skill: "weaponcrafting".to_string(), level: 5, item: "copper_dagger".to_string(), qty: 1 });
        assert_eq!(r.needs_skills, vec![("weaponcrafting".to_string(), 5)]);
        assert_eq!(r.effort, 9.0); // calculado como se a skill estivesse satisfeita
        // lacuna num nó intermediário também bloqueia (a subárvore inteira)
        let mut s = skills1();
        s.mining = 0;
        let r = resolve(&k, &s, &Owned { inventory: &[], bank: &[] }, "copper_bar", 1, None);
        assert!(r.needs_skills.contains(&("mining".to_string(), 1)));
    }

    #[test]
    fn cyclic_recipe_terminates_unresolvable() {
        let k = Knowledge::build(vec![], maps(), vec![], vec![
            crafted("a", "mining", 1, 1, &[("b", 1)]),
            crafted("b", "mining", 1, 1, &[("a", 1)]),
        ]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "a", 1, None);
        assert_eq!(r.next, Need::Unresolvable);
        assert!(r.effort.is_infinite());
    }

    #[test]
    fn depth_guard_makes_deep_chain_unresolvable() {
        // i0 ← i1 ← ... ← i8 (cru com fonte): 9 níveis > guarda de 6
        let mut items: Vec<Item> = (0..8).map(|n| crafted(&format!("i{n}"), "mining", 1, 1, &[(&format!("i{}", n + 1), 1)])).collect();
        items.push(raw("i8"));
        let k = Knowledge::build(vec![res("copper_rocks", "i8", 1)], maps(), vec![], items);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "i0", 1, None);
        assert_eq!(r.next, Need::Unresolvable);
        // dentro da guarda resolve normalmente
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "i3", 1, None);
        assert_eq!(r.next, gather("i8", 1));
    }

    #[test]
    fn item_without_source_is_unresolvable() {
        let k = Knowledge::build(vec![], maps(), vec![], vec![
            raw("mystery_ore"), crafted("mystery_bar", "mining", 1, 1, &[("mystery_ore", 2)])]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "mystery_bar", 1, None);
        assert_eq!(r.next, Need::Unresolvable);
        // ...a menos que o estoque possuído cubra a folha
        let i = inv(&[("mystery_ore", 2)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "mystery_bar", 1, None);
        assert_eq!(r.next, craft("mystery_bar", 1));
        // item desconhecido do catálogo
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "nope", 1, None);
        assert_eq!(r.next, Need::Unresolvable);
    }

    #[test]
    fn qty_non_positive_is_done() {
        let k = chain(1, 1, 1);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 0, None);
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
        let r1 = resolve(&build(false), &skills1(), &o, "copper_dagger", 1, None);
        let r2 = resolve(&build(true), &skills1(), &o, "copper_dagger", 1, None);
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
        let r = resolve(&k, &skills_mining(10), &Owned { inventory: &[], bank: &[] }, "mithril_bar", 1, None);
        assert_eq!(r.next, Need::Blocked { skill: "mining".to_string(), level: 20, item: "mithril_ore".to_string(), qty: 3 }); // menor nível, não 30
        assert!(r.needs_skills.contains(&("mining".to_string(), 20)));
        assert!(r.effort.is_finite());
        assert_eq!(r.effort, 4.0); // 3 coletas (como se a lacuna fechasse) + 1 craft
    }

    #[test]
    fn no_source_at_any_level_is_unresolvable() {
        // Recurso existe mas sem tile conhecido → não há fonte em NENHUM nível.
        let k = Knowledge::build(vec![res_at("ghost_rocks", "ghost_ore", 20)], maps(), vec![],
            vec![raw("ghost_ore"), crafted("ghost_bar", "mining", 1, 1, &[("ghost_ore", 1)])]);
        let r = resolve(&k, &skills_mining(10), &Owned { inventory: &[], bank: &[] }, "ghost_bar", 1, None);
        assert_eq!(r.next, Need::Unresolvable);
        assert!(r.needs_skills.is_empty());
        assert!(r.effort.is_infinite());
    }

    #[test]
    fn blocked_gathering_gap_does_not_hide_earlier_gatherable_sibling() {
        let k = gathering_world();
        let s = skills_mining(10);
        let r = resolve(&k, &s, &Owned { inventory: &[], bank: &[] }, "alloy", 1, None);
        assert_eq!(r.next, gather("copper_ore", 2)); // irmão anterior coletável vem primeiro
        assert_eq!(r.needs_skills, vec![("mining".to_string(), 20)]);
        let i = inv(&[("copper_ore", 2)]);
        let r = resolve(&k, &s, &Owned { inventory: &i, bank: &[] }, "alloy", 1, None);
        assert_eq!(r.next, Need::Blocked { skill: "mining".to_string(), level: 20, item: "mithril_ore".to_string(), qty: 1 });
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
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "root", 1, None);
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
        let r = resolve(&k2, &skills1(), &Owned { inventory: &[], bank: &[] }, "root", 1, None);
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
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_bar", 1, None);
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
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "ring", 1, None);
        assert_eq!(r.next, craft("copper_bar", 1));
        assert_eq!(r.needs_skills, vec![("jewelrycrafting".to_string(), 5)]);
        let i = inv(&[("copper_bar", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "ring", 1, None);
        assert_eq!(r.next, Need::Blocked { skill: "jewelrycrafting".to_string(), level: 5, item: "gem".to_string(), qty: 1 });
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
            let r = resolve_batched(k, s, &Owned { inventory: &i, bank: &b }, item, qty, None);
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
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(r.next, craft("copper_bar", 1));
        // O modo normal continua coletando o total (comportamento da Task 2 intacto).
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(r.next, gather("copper_ore", 3));
    }

    #[test]
    fn batched_gathers_only_what_the_next_craft_needs() {
        let k = chain(1, 1, 1);
        let seq = run_batched(&k, &skills1(), &[], &[], "copper_dagger", 1);
        assert_eq!(seq, vec![gather("copper_ore", 3), craft("copper_bar", 1), gather("copper_ore", 3),
                             craft("copper_bar", 1), craft("copper_dagger", 1)]);
        // Mesmo esforço total que o modo normal (só a ordem muda).
        let a = resolve_batched(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1, None);
        let b = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(a.effort, b.effort);
    }

    #[test]
    fn batched_never_counts_virtual_surplus_as_in_hand() {
        // Barra rende 2: a sobra "a produzir" do 1º craft não pode habilitar um craft que
        // falharia ao vivo (478). Com 0 ore na mão, nada de Craft.
        let k = chain(1, 2, 1);
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &[], bank: &[] }, "copper_dagger", 2, None);
        assert_eq!(r.next, gather("copper_ore", 3));
    }

    #[test]
    fn batched_withdraws_only_one_craft_from_bank() {
        // 6 ore no banco, adaga = 2 barras × 3 ore: o lote saca só o próximo craft (3), não os 6 —
        // um saque grande enchia a mochila e travava o saque do ingrediente seguinte.
        let k = chain(1, 1, 1);
        let b = bank(&[("copper_ore", 6)]);
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1, None);
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_ore".to_string(), 3)] });
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1, None);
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
        let r = resolve_batched(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, None);
        assert_eq!(r.next, Need::Gather { resource: "coal_rocks".to_string(), item: "coal".to_string(), qty: 1 });
    }

    // --- Slice 4 (Task 3): o mercado como fonte — comprar × fabricar em cada nó ---

    use crate::world::market::{OfferSource, GOLD_RESERVE, DAILY_SPEND_CAP};
    use crate::world::models::{GeOrder, NpcItem};
    use std::collections::HashMap;

    const NPC_TILE: (i32, i32) = (9, 9);
    const GE_TILE: (i32, i32) = (8, 8);

    // Mercado só com NPCs (moeda ouro): `prices` = (item, preço de compra).
    fn npc_market(prices: &[(&str, i32)]) -> Market {
        let npcs: Vec<NpcItem> = prices.iter().map(|(c, p)| NpcItem {
            code: c.to_string(), npc: "merchant".into(), currency: "gold".into(), buy_price: Some(*p), sell_price: None,
        }).collect();
        let tiles = HashMap::from([("merchant".to_string(), NPC_TILE)]);
        Market::build(&[], &npcs, &HashMap::new(), "me", Some(GE_TILE), &tiles)
    }
    fn npc_offer(price: i32) -> BuyOffer {
        BuyOffer { source: OfferSource::Npc { npc: "merchant".into(), tile: NPC_TILE }, unit_price: price, tile: NPC_TILE }
    }
    fn ctx(m: &Market, gold: i32, spent_today: i32) -> MarketCtx<'_> { MarketCtx { market: m, gold, spent_today } }
    fn buy(item: &str, qty: i32, price: i32) -> Need {
        Need::Buy { item: item.to_string(), qty, offer: npc_offer(price) }
    }
    fn none_owned() -> Owned<'static> { Owned { inventory: &[], bank: &[] } }
    // Ouro de sobra e nada gasto: só o preço decide.
    const RICH: i32 = 100_000;

    #[test]
    fn buying_intermediate_beats_gathering_when_cheap() {
        // Minério 1-em-20 → barra = 60 coletas + 1 craft. 2 barras a 40 ouro = 80 ouro → 81 ações
        // contra 122 fabricando: compra. Os filhos (minério) não entram no esforço.
        let k = chain(20, 1, 1);
        let m = npc_market(&[("copper_bar", 40)]);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, buy("copper_bar", 2, 40));
        assert_eq!(r.effort, 81.0 + 1.0); // compra das barras + craft da adaga
        assert!(r.needs_skills.is_empty());
        // Em lote também (o L1 usa resolve_batched).
        let r = resolve_batched(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, buy("copper_bar", 2, 40));
        // Depois da compra: só o craft da adaga.
        let i = inv(&[("copper_bar", 2)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, Some(&ctx(&m, RICH, 80)));
        assert_eq!(r.next, craft("copper_dagger", 1));
        // O próprio item final também pode ser comprado (nó raiz).
        let m = npc_market(&[("copper_dagger", 10)]);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, buy("copper_dagger", 1, 10));
        assert_eq!(r.effort, 11.0);
    }

    #[test]
    fn buying_loses_when_expensive() {
        // copper_bar a 81 ouro (preço real do GE) = 82 ações contra 60 coletas + 1 craft = 61.
        let k = chain(20, 1, 1);
        let m = npc_market(&[("copper_bar", 81)]);
        let with = resolve(&k, &skills1(), &none_owned(), "copper_bar", 1, Some(&ctx(&m, RICH, 0)));
        let without = resolve(&k, &skills1(), &none_owned(), "copper_bar", 1, None);
        assert_eq!(with, without);
        assert_eq!(with.next, gather("copper_ore", 3));
        assert_eq!(with.effort, 61.0);
        // Empate → fabrica: barra a 60 ouro = 61 ações = 61 fabricando.
        let m = npc_market(&[("copper_bar", 60)]);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_bar", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, gather("copper_ore", 3));
    }

    #[test]
    fn buy_not_considered_below_gold_reserve() {
        // 2 barras a 40 = 80 ouro: com 300 + 79 de ouro a compra furaria a reserva → fabrica.
        let k = chain(20, 1, 1);
        let m = npc_market(&[("copper_bar", 40)]);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, GOLD_RESERVE + 79, 0)));
        assert_eq!(r.next, gather("copper_ore", 6));
        assert_eq!(r.effort, 120.0 + 3.0);
        // Exatamente na reserva depois da compra: pode.
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, GOLD_RESERVE + 80, 0)));
        assert_eq!(r.next, buy("copper_bar", 2, 40));
    }

    #[test]
    fn buy_respects_daily_cap() {
        let k = chain(20, 1, 1);
        let m = npc_market(&[("copper_bar", 40)]);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, RICH, DAILY_SPEND_CAP - 79)));
        assert_eq!(r.next, gather("copper_ore", 6));
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, RICH, DAILY_SPEND_CAP - 80)));
        assert_eq!(r.next, buy("copper_bar", 2, 40));
    }

    // kit = [bar_a 1, bar_b 1]; cada barra = 3 minérios 1-em-100 (300 coletas + 1 craft).
    fn kit_world() -> Knowledge {
        Knowledge::build(vec![res("copper_rocks", "copper_ore", 100)], maps(), vec![], vec![
            raw("copper_ore"),
            crafted("bar_a", "mining", 1, 1, &[("copper_ore", 3)]),
            crafted("bar_b", "mining", 1, 1, &[("copper_ore", 3)]),
            crafted("kit", "weaponcrafting", 1, 1, &[("bar_a", 1), ("bar_b", 1)]),
        ])
    }

    // Preço de barra derivado do teto diário (cabem 2 compras com folga, e 1 + p < 301 de fabricar):
    // os testes de orçamento não dependem do valor literal de DAILY_SPEND_CAP.
    fn bar_price() -> i32 { (DAILY_SPEND_CAP / 3).clamp(2, 250) }

    #[test]
    fn second_buy_respects_cumulative_budget() {
        let k = kit_world();
        let p = bar_price();
        let e = 1.0 + p as f64; // esforço de comprar 1 barra, contra 301 fabricando
        let m = npc_market(&[("bar_a", p), ("bar_b", p)]);
        // Folga para as duas.
        let r = resolve(&k, &skills1(), &none_owned(), "kit", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, buy("bar_a", 1, p));
        assert_eq!(r.effort, e + e + 1.0);
        // Teto diário: gasto tal que a 1ª compra cabe e a 2ª passa 1 do teto → bar_b é fabricada.
        let spent = DAILY_SPEND_CAP - 2 * p + 1;
        let r = resolve(&k, &skills1(), &none_owned(), "kit", 1, Some(&ctx(&m, RICH, spent)));
        assert_eq!(r.next, buy("bar_a", 1, p));
        assert_eq!(r.effort, e + 301.0 + 1.0);
        // Ouro: a 1ª compra cabe, a 2ª furaria a reserva por 1.
        let r = resolve(&k, &skills1(), &none_owned(), "kit", 1, Some(&ctx(&m, GOLD_RESERVE + 2 * p - 1, 0)));
        assert_eq!(r.next, buy("bar_a", 1, p));
        assert_eq!(r.effort, e + 301.0 + 1.0);
        // Depois da 1ª compra (o chamador atualiza ouro e gasto): bar_b fabricada.
        let i = inv(&[("bar_a", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "kit", 1, Some(&ctx(&m, RICH, spent + p)));
        assert_eq!(r.next, gather("copper_ore", 3));
    }

    #[test]
    fn buy_never_for_items_in_inventory_or_bank() {
        let k = chain(20, 1, 1);
        // Barra e minério baratíssimos (a adaga NÃO está à venda: aqui só importa a barra).
        let m = npc_market(&[("copper_bar", 1), ("copper_ore", 1)]);
        let mc = ctx(&m, RICH, 0);
        // Barras no banco: saca, não compra.
        let b = bank(&[("copper_bar", 2)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1, Some(&mc));
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_bar".to_string(), 2)] });
        assert_eq!(r.effort, 1.0);
        // Barras no inventário: fabrica.
        let i = inv(&[("copper_bar", 2)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, Some(&mc));
        assert_eq!(r.next, craft("copper_dagger", 1));
        // 1 barra no banco: saca essa primeiro; compra só a que falta (1, não 2).
        let b = bank(&[("copper_bar", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1, Some(&mc));
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_bar".to_string(), 1)] });
        let i = inv(&[("copper_bar", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, Some(&mc));
        assert_eq!(r.next, buy("copper_bar", 1, 1));
        // Produto final já possuído (inventário ou banco): nada a comprar, mesmo à venda barato.
        let m = npc_market(&[("copper_bar", 1), ("copper_dagger", 1), ("copper_ore", 1)]);
        let mc = ctx(&m, RICH, 0);
        let i = inv(&[("copper_dagger", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, Some(&mc));
        assert_eq!(r.next, Need::Done);
        let b = bank(&[("copper_dagger", 1)]);
        let r = resolve(&k, &skills1(), &Owned { inventory: &[], bank: &b }, "copper_dagger", 1, Some(&mc));
        assert_eq!(r.next, Need::Withdraw { items: vec![("copper_dagger".to_string(), 1)] });
        assert_eq!(r.effort, 0.0);
    }

    #[test]
    fn buy_offer_quantity_insufficient_falls_back_to_make() {
        // GE: duas ordens de 1 barra (contas distintas). 1 barra → compra; 2 barras → nenhuma
        // ordem sozinha cobre (v1 não soma ordens) → fabrica.
        let order = |id: &str, acc: &str| GeOrder { id: id.into(), type_: "sell".into(), account: Some(acc.into()),
            code: "copper_bar".into(), quantity: 1, price: 5, created_at: String::new() };
        let m = Market::build(&[order("o1", "a"), order("o2", "b")], &[], &HashMap::new(), "me", Some(GE_TILE), &HashMap::new());
        let k = chain(20, 1, 1);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_bar", 1, Some(&ctx(&m, RICH, 0)));
        assert!(matches!(&r.next, Need::Buy { item, qty: 1, offer } if item == "copper_bar"
            && offer.source == OfferSource::Ge { order_id: "o1".into(), available: 1 }), "{:?}", r.next);
        let r = resolve(&k, &skills1(), &none_owned(), "copper_dagger", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, gather("copper_ore", 6));
    }

    #[test]
    fn only_buyable_item_is_not_unresolvable() {
        let k = Knowledge::build(vec![], maps(), vec![], vec![
            raw("mystery_ore"), crafted("mystery_bar", "mining", 1, 1, &[("mystery_ore", 2)])]);
        let m = npc_market(&[("mystery_ore", 7)]);
        let r = resolve(&k, &skills1(), &none_owned(), "mystery_bar", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, buy("mystery_ore", 2, 7));
        assert_eq!(r.effort, 15.0 + 1.0);
        // Sem ouro para a compra: volta a ser inresolvível.
        let r = resolve(&k, &skills1(), &none_owned(), "mystery_bar", 1, Some(&ctx(&m, GOLD_RESERVE, 0)));
        assert_eq!(r.next, Need::Unresolvable);
        assert!(r.effort.is_infinite());
        // Lacuna de skill de coleta (mithril 1-em-10, mining 20): comprar o minério elimina a
        // lacuna e o Blocked quando é mais barato que coletar (30 coletas × 3 ouro + 1).
        let mut ms = maps();
        ms.push(tile(3, 3, "resource", "mithril_rocks"));
        let k = Knowledge::build(vec![Resource { level: 20, ..res("mithril_rocks", "mithril_ore", 10) }], ms, vec![],
            vec![raw("mithril_ore"), crafted("mithril_bar", "mining", 1, 1, &[("mithril_ore", 3)])]);
        let m = npc_market(&[("mithril_ore", 1)]);
        let r = resolve(&k, &skills_mining(10), &none_owned(), "mithril_bar", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, buy("mithril_ore", 3, 1));
        assert!(r.needs_skills.is_empty());
        assert_eq!(r.effort, 4.0 + 1.0);
        // Empate (esforço da lacuna calculado como se fechasse: 3 + 1 vs 1 + 3 ouro) → fabrica.
        let k = gathering_world();
        let r = resolve(&k, &skills_mining(10), &none_owned(), "mithril_bar", 1, Some(&ctx(&m, RICH, 0)));
        assert_eq!(r.next, Need::Blocked { skill: "mining".to_string(), level: 20, item: "mithril_ore".to_string(), qty: 3 });
    }

    #[test]
    fn buy_sequence_converges() {
        // Iterando (compra → inventário), a cadeia termina: compra das barras e craft da adaga.
        let k = chain(20, 1, 1);
        let m = npc_market(&[("copper_bar", 40)]);
        let mut inv_m: BTreeMap<String, i32> = BTreeMap::new();
        let mut bk: BTreeMap<String, i32> = BTreeMap::new();
        let mut seq = vec![];
        for _ in 0..10 {
            let i: Vec<InventorySlot> = inv_m.iter().filter(|(_, q)| **q > 0).enumerate()
                .map(|(n, (c, q))| InventorySlot { slot: n as i32 + 1, code: c.clone(), quantity: *q }).collect();
            let r = resolve_batched(&k, &skills1(), &Owned { inventory: &i, bank: &[] }, "copper_dagger", 1, Some(&ctx(&m, RICH, 0)));
            if r.next == Need::Done { break; }
            apply(&k, &r.next, &mut inv_m, &mut bk);
            seq.push(r.next);
        }
        assert_eq!(seq, vec![buy("copper_bar", 2, 40), craft("copper_dagger", 1)]);
    }

    // Fixtures da slice 3 (mundo, skills, estoque, item, qty) para comparar com/sem mercado.
    type Fixture = (Knowledge, Skills, Vec<InventorySlot>, Vec<ItemStack>, &'static str, i32);
    fn slice3_fixtures() -> Vec<Fixture> {
        let shared = Knowledge::build(vec![res("copper_rocks", "copper_ore", 1)], maps(), vec![], vec![
            raw("copper_ore"),
            crafted("shared", "mining", 1, 2, &[("copper_ore", 3)]),
            crafted("left", "weaponcrafting", 1, 1, &[("shared", 2)]),
            crafted("right", "weaponcrafting", 1, 1, &[("shared", 3)]),
            crafted("root", "weaponcrafting", 1, 1, &[("left", 1), ("right", 1)]),
        ]);
        let cyc = Knowledge::build(vec![], maps(), vec![], vec![
            crafted("a", "mining", 1, 1, &[("b", 1)]), crafted("b", "mining", 1, 1, &[("a", 1)])]);
        vec![
            (chain(1, 1, 1), skills1(), vec![], vec![], "copper_dagger", 1),
            (chain(2, 3, 1), skills1(), inv(&[("copper_ore", 2)]), bank(&[("copper_bar", 1)]), "copper_dagger", 2),
            (chain(1, 1, 5), skills1(), vec![], vec![], "copper_dagger", 1),
            (chain(1, 1, 1), skills1(), inv(&[("copper_ore", 3)]), bank(&[("copper_ore", 6)]), "copper_dagger", 1),
            (gathering_world(), skills_mining(10), vec![], vec![], "alloy", 1),
            (gathering_world(), skills_mining(10), vec![], vec![], "mithril_bar", 1),
            (shared, skills1(), vec![], vec![], "root", 1),
            (cyc, skills1(), vec![], vec![], "a", 1),
            (chain(1, 1, 1), skills1(), vec![], vec![], "nope", 1),
        ]
    }

    #[test]
    fn market_none_identical_to_slice3() {
        // Com None, com mercado vazio e com mercado sem ouro (abaixo da reserva) o resultado é
        // exatamente o da slice 3 — normal e em lote.
        let full = npc_market(&[("copper_bar", 1), ("copper_ore", 1), ("copper_dagger", 1), ("mithril_ore", 1),
                                ("shared", 1), ("a", 1), ("b", 1), ("root", 1), ("nope", 1)]);
        let empty = Market::default();
        for (k, s, i, b, item, qty) in slice3_fixtures() {
            let o = Owned { inventory: &i, bank: &b };
            for f in [resolve, resolve_batched] {
                let base = f(&k, &s, &o, item, qty, None);
                assert_eq!(f(&k, &s, &o, item, qty, Some(&ctx(&empty, RICH, 0))), base, "{item} (vazio)");
                assert_eq!(f(&k, &s, &o, item, qty, Some(&ctx(&full, GOLD_RESERVE, 0))), base, "{item} (sem ouro)");
                assert_eq!(f(&k, &s, &o, item, qty, Some(&ctx(&full, RICH, DAILY_SPEND_CAP))), base, "{item} (teto)");
            }
        }
    }

    #[test]
    fn buy_resolution_deterministic() {
        // Mesmo mercado montado de entradas em ordens opostas (dois NPCs empatados no preço,
        // ordens do GE embaralhadas): mesma Resolution, sempre o NPC de menor nome.
        let p = bar_price();
        let build = |rev: bool| {
            let mut npcs = vec![
                NpcItem { code: "bar_a".into(), npc: "zed".into(), currency: "gold".into(), buy_price: Some(p), sell_price: None },
                NpcItem { code: "bar_a".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: Some(p), sell_price: None },
                NpcItem { code: "bar_b".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: Some(p), sell_price: None },
            ];
            let mut orders: Vec<GeOrder> = ["g2", "g1", "g3"].iter().map(|id| GeOrder { id: id.to_string(), type_: "sell".into(),
                account: Some(format!("acc_{id}")), code: "bar_b".into(), quantity: 5, price: p - 1, created_at: String::new() }).collect();
            if rev { npcs.reverse(); orders.reverse(); }
            let tiles = HashMap::from([("merchant".to_string(), NPC_TILE), ("zed".to_string(), (1, 1))]);
            Market::build(&orders, &npcs, &HashMap::new(), "me", Some(GE_TILE), &tiles)
        };
        let k = kit_world();
        let (m1, m2) = (build(false), build(true));
        for _ in 0..3 {
            // Gasto tal que bar_a (p) cabe e bar_b (GE p − 1) passaria 1 do teto → fabricada.
            let spent = DAILY_SPEND_CAP - (2 * p - 1) + 1;
            let r1 = resolve(&k, &skills1(), &none_owned(), "kit", 1, Some(&ctx(&m1, RICH, spent)));
            let r2 = resolve(&k, &skills1(), &none_owned(), "kit", 1, Some(&ctx(&m2, RICH, spent)));
            assert_eq!(r1, r2);
            assert_eq!(r1.next, buy("bar_a", 1, p));
            assert_eq!(r1.effort, 1.0 + p as f64 + 301.0 + 1.0);
            let i = inv(&[("bar_a", 1)]);
            let o = Owned { inventory: &i, bank: &[] };
            let r1 = resolve(&k, &skills1(), &o, "kit", 1, Some(&ctx(&m1, RICH, 0)));
            let r2 = resolve(&k, &skills1(), &o, "kit", 1, Some(&ctx(&m2, RICH, 0)));
            assert_eq!(r1, r2);
            assert!(matches!(&r1.next, Need::Buy { offer, .. }
                if offer.source == OfferSource::Ge { order_id: "g1".into(), available: 5 }), "{:?}", r1.next);
        }
    }
}
