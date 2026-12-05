// L1: candidatos a partir da META DE CONQUISTA do personagem (slice 6, Task 4).
//
// O planejador da conta (planner::plan, 1x por período) dá a cada personagem uma `Goal`; aqui ela
// vira candidatos da L1, todos com ACHIEVEMENT_SCORE (0.585 — ver a ordem de scores em utility.rs):
//   Kill/Drop{m}        → lutar contra `m` (só se o gate de vitória segura passa com o gear ATUAL;
//                         senão o EquipLoadout, que mira `m` — o alvo potencial do tick é `m`);
//   Gather{r}           → coletar `r` (skill ≥ nível do recurso);
//   Craft{i}            → próximo passo da cadeia de `i` pelo resolvedor (coletar/fabricar/sacar/treinar),
//                         com o produto FORA do estoque (a conquista conta crafts, não posse);
//   LevelUp, LevelCharacter → lutar no monstro seguro de maior nível (XP);
//   GetGear{m}          → a meta de gear contra `m` (best_gear_goal_against): coletar, fabricar,
//                         sacar, treinar ou comprar a próxima peça; cumprido quando o que se possui
//                         já vence `m` (o EquipLoadout veste); sem peça que ajude → travada;
//   TrainSkill          → a atividade de best_training;
//   Use{i} / Recycle{i} → obter o item (cadeia) e então Step::Use / Step::Recycle;
//   NpcBuy / NpcSell    → comprar/vender no NPC (só ouro, só com mercado; mesmas guardas de gasto);
//   Tasks               → aceitar (monstros, qualquer papel) / lutar pela task / entregar.
// Personagem sem meta (ou sem dados de conquista): nada aqui é emitido — a L1 das slices 1–5 exata.
//
// "Travada" (goal_stuck): a meta não tem passo NEM com HP cheio e mochila vazia (e o equip não
// resolve). O live_loop conta ticks travados e pula a meta por uma janela (nunca gira em falso).
use std::collections::BTreeMap;

use crate::brain::loadout::{best_gear_goal_against, pool_beats, GearCtx, GearGoal, PotentialTarget};
use crate::brain::training::{best_training, TrainAction};
use crate::brain::utility::{
    active_task_monster, cap_to_room, chain_per_craft, gear_candidate, hunts_for, market_ctx, hp_frac, hp_urgent, item_task_candidates, lost_with_current_gear,
    nearest_tile, potential, qty_in, stage_keep, unbeatable_task_cancel, withdraw_needed, workshop_for, Candidate, WorldState, FIGHT_HP_FLOOR,
    GEAR_WITHDRAW_MAX_FULL,
};
use crate::models::{CombatStats, InventorySlot, ItemStack, TaskKind};
use crate::planner::cost::{Prereq, WorkKind};
use crate::planner::rank::Goal;
use crate::world::market::{may_spend, BuyOffer, SellRoute, DAILY_SPEND_CAP, GOLD_RESERVE};
use crate::world::resolver::{resolve_batched, HuntTable, Need, Owned};

/// Score de TODO candidato de meta de conquista (ver a ordem em utility.rs): acima da luta/coleta
/// da task (0.58) e da faixa de papéis (0.505–0.509), abaixo do pedido de um Fighter (0.586, review
/// final I4), da preempção de gear (≥ 0.5895), do
/// AcceptTask (0.6), do EquipLoadout (0.65) e das rampas urgentes de Rest/Deposit.
pub const ACHIEVEMENT_SCORE: f64 = 0.585;
/// Score de meta de conquista FIXADA pelo operador: acima de AcceptTask (≤ 0.60), preempção de
/// gear (≤ 0.5902), FulfillRequest de Fighter (0.586), Achieve normal (0.585) e faixa de papéis;
/// cede para EquipLoadout (0.65), entrega/conclusão de task (0.70–0.90) e Rest/Deposit urgentes (> 0.62).
pub const PINNED_ACHIEVEMENT_SCORE: f64 = 0.62;
/// Teto de unidades por ação (o jogo limita compra/venda/uso a 100 por chamada).
pub const ACH_BATCH: i32 = 100;
/// Unidades obtidas de uma vez para usar/vender (cadeia em lote pequeno: não entope a mochila).
pub const ACH_ACQUIRE_BATCH: i32 = 10;

/// A meta do personagem neste tick. `remaining` = restantes do objetivo no último ranking menos o
/// que este personagem já fez desde então (usos/reciclagens/compras/vendas contados no live_loop).
#[derive(Debug, Clone, Copy)]
pub struct GoalView<'a> {
    pub goal: &'a Goal,
    pub remaining: i32,
    pub pinned: bool,
}

/// Passo concreto a serviço da meta (o tile já resolvido do pos real).
#[derive(Debug, PartialEq, Clone)]
pub enum AchieveStep {
    Fight { monster: String, tile: (i32, i32) },
    Gather { resource: String, tile: (i32, i32) },
    Craft { item: String, tile: (i32, i32) },
    Withdraw(Vec<(String, i32)>),
    Stage(Vec<(String, i32)>),
    Train { skill: String, action: TrainAction },
    Use { item: String, qty: i32 },
    Recycle { item: String, qty: i32, tile: (i32, i32) },
    Buy { item: String, qty: i32, offer: BuyOffer },
    Sell { item: String, qty: i32, tile: (i32, i32) },
}

impl AchieveStep {
    /// Mesma régua de desempate dos candidatos equivalentes (utility::tiebreak_priority).
    pub fn tiebreak(&self) -> u8 {
        match self {
            AchieveStep::Stage(_) => 4,
            AchieveStep::Craft { .. } | AchieveStep::Withdraw(_) | AchieveStep::Use { .. }
            | AchieveStep::Recycle { .. } | AchieveStep::Buy { .. } => 3,
            AchieveStep::Fight { .. } | AchieveStep::Sell { .. } => 2,
            AchieveStep::Gather { .. } | AchieveStep::Train { .. } => 1,
        }
    }
    /// O passo põe algo na mochila (coleta/luta): sem vaga a API responde 497.
    pub fn needs_room(&self) -> bool {
        matches!(self, AchieveStep::Fight { .. } | AchieveStep::Gather { .. } | AchieveStep::Train { action: TrainAction::Gather { .. }, .. })
    }
    /// Unidades do objetivo que o passo cumpre ao dar certo (só os contados localmente).
    pub fn units(&self) -> i32 {
        match self {
            AchieveStep::Use { qty, .. } | AchieveStep::Recycle { qty, .. } | AchieveStep::Buy { qty, .. } | AchieveStep::Sell { qty, .. } => *qty,
            _ => 0,
        }
    }
}

// O que a meta pede a ESTE personagem, antes dos gates de HP/mochila.
enum Want<'a> {
    // None = o monstro seguro de maior nível (XP).
    Fight(Option<&'a str>),
    Gather(&'a str),
    Craft(&'a str),
    Train(&'a str, i32),
    Use(&'a str),
    Recycle(&'a str),
    Buy(&'a str),
    Sell(&'a str),
    Tasks,
    // Buscar o equipamento que vence este monstro.
    Gear(&'a str),
    // Pré-requisito já cumprido ou restantes locais zerados: nada a fazer, mas NÃO é travada (o
    // próximo plano tira a meta).
    Satisfied,
    // Sem tradução (Done, Unblock sem pré-requisito): travada.
    Nothing,
}

fn want<'a>(s: &WorldState<'a>) -> Option<Want<'a>> {
    let gv = s.achievement?;
    let g: &'a Goal = gv.goal;
    if let Some(p) = &g.prerequisite {
        return Some(match p {
            Prereq::LevelCharacter { level, .. } => if s.level >= *level { Want::Satisfied } else { Want::Fight(None) },
            Prereq::GetGear { monster, .. } => match s.knowledge.monster(monster) {
                None => Want::Nothing,
                Some(mob) if pool_beats(s.knowledge, &s.base, s.loadout, s.gear_pool, mob) => Want::Satisfied,
                Some(_) => Want::Gear(monster),
            },
            Prereq::TrainSkill { skill, level, .. } => {
                if s.skills.level(skill) >= *level { Want::Satisfied } else { Want::Train(skill, *level) }
            }
        });
    }
    if counted_kind(&g.kind) && gv.remaining <= 0 {
        return Some(Want::Satisfied);
    }
    Some(match &g.kind {
        WorkKind::Kill { monster } | WorkKind::Drop { monster, .. } => Want::Fight(Some(monster)),
        WorkKind::Gather { resource, .. } => Want::Gather(resource),
        WorkKind::Craft { item } => Want::Craft(item),
        WorkKind::LevelUp => Want::Fight(None),
        WorkKind::Use { item } => Want::Use(item),
        WorkKind::Recycle { item } => Want::Recycle(item),
        WorkKind::NpcBuy { item, .. } => Want::Buy(item),
        WorkKind::NpcSell { item, .. } => Want::Sell(item),
        WorkKind::Tasks => Want::Tasks,
        WorkKind::Done | WorkKind::Unblock => Want::Nothing,
    })
}

/// Monstro que o alvo POTENCIAL do tick (EquipLoadout, piso da meta de gear) deve preferir: o da
/// meta de luta (None = o de maior nível, para XP); senão o da task ativa — sem meta, o de sempre.
pub(crate) fn preferred_monster<'a>(s: &WorldState<'a>) -> Option<&'a str> {
    // Meta de gear (cumprida ou não): o alvo é o monstro dela, para o EquipLoadout vestir contra ele.
    if let Some(Prereq::GetGear { monster, .. }) = s.achievement.and_then(|g| g.goal.prerequisite.as_ref()) {
        return Some(monster);
    }
    match want(s) {
        Some(Want::Fight(m)) => m,
        _ => active_task_monster(s),
    }
}

/// Monstro da meta de luta (Kill/Drop), se for o caso — para o descanso-para-lutar.
pub(crate) fn goal_monster<'a>(s: &WorldState<'a>) -> Option<&'a str> {
    match want(s) { Some(Want::Fight(m)) => m, _ => None }
}

/// Monstro que a meta de gear da conquista está caçando (esteja o personagem pronto ou não).
pub(crate) fn hunting_monster(s: &WorldState, hunts: &HuntTable) -> Option<String> {
    let Some(Want::Gear(m)) = want(s) else { return None };
    match gear_step(s, m, hunts, true)? {
        AchieveStep::Fight { monster, .. } => Some(monster),
        _ => None,
    }
}

/// Candidatos da meta deste tick. `pt` = alvo potencial do tick (TickCache). `relaxed` = só para
/// goal_stuck: conta como passo possível o equip que destravaria a luta.
pub(crate) fn achieve_candidates(s: &WorldState, pt: Option<&PotentialTarget>, hunts: &HuntTable, relaxed: bool) -> Vec<Candidate> {
    let Some(w) = want(s) else { return Vec::new() };
    let wrap = |step: Option<AchieveStep>| step.map(|step| Candidate::Achieve { step }).into_iter().collect::<Vec<_>>();
    match w {
        Want::Satisfied | Want::Nothing => Vec::new(),
        Want::Fight(m) => wrap(fight_step(s, m, pt, relaxed)),
        Want::Gather(r) => wrap(gather_step(s, r)),
        Want::Craft(item) => wrap(chain_step(s, item, 1, true)),
        Want::Train(skill, level) => wrap(train_step(s, skill, level)),
        Want::Use(item) => wrap(use_step(s, item)),
        Want::Recycle(item) => wrap(recycle_step(s, item)),
        Want::Buy(item) => wrap(buy_step(s, item)),
        Want::Sell(item) => wrap(sell_step(s, item)),
        Want::Gear(m) => wrap(gear_step(s, m, hunts, relaxed)),
        Want::Tasks => tasks_candidates(s, pt, relaxed),
    }
}

/// Trabalho cujas unidades o live_loop conta localmente até a próxima leitura de progresso:
/// usar/reciclar/comprar/vender e kill (Task 6: vitória contra o monstro da meta). Drop não (é
/// aleatório) — o progresso da conta decide.
fn counted_kind(k: &WorkKind) -> bool {
    matches!(k, WorkKind::Use { .. } | WorkKind::Recycle { .. } | WorkKind::NpcBuy { .. } | WorkKind::NpcSell { .. } | WorkKind::Kill { .. })
}

/// Unidades que uma luta cumpre para a meta: 1 por vitória contra o monstro de uma meta de kill.
pub fn fight_units(g: &Goal, monster: &str, won: Option<bool>) -> i32 {
    match &g.kind {
        WorkKind::Kill { monster: m } if g.prerequisite.is_none() && m == monster && won == Some(true) => 1,
        _ => 0,
    }
}

/// Trabalho contado localmente zerado (não pré-requisito)? O live_loop pede uma leitura de
/// progresso já (Task 6): o plano seguinte, na geração nova, tira a meta cumprida.
pub fn counted_work_done(s: &WorldState) -> bool {
    s.achievement.is_some_and(|g| g.goal.prerequisite.is_none() && counted_kind(&g.goal.kind) && g.remaining <= 0)
}

/// A meta é um pré-requisito (nível/skill) cujo degrau já foi alcançado? O live_loop pede um
/// replanejamento (review final, M2): sem isso o personagem esperava até o próximo período de
/// progresso sem meta útil. Trabalho contado localmente zerado não conta (o progresso decide).
pub fn prerequisite_reached(s: &WorldState) -> bool {
    s.achievement.is_some_and(|g| g.goal.prerequisite.is_some()) && matches!(want(s), Some(Want::Satisfied))
}

/// A meta não tem passo possível nem com HP cheio e mochila vazia (e nenhum equip a destrava)?
/// Sem meta / cumprida → false. O live_loop pula a meta travada por uma janela.
// PERF: refaz o alvo potencial (best_loadout + Monte Carlo) num estado relaxado, 1x por tick com
// meta; CPU entre cooldowns (ADR-0004).
pub fn goal_stuck(s: &WorldState) -> bool {
    match want(s) {
        None | Some(Want::Satisfied) => false,
        Some(Want::Nothing) => true,
        Some(_) => {
            let r = WorldState { hp: s.max_hp, inv_count: 0, stats: CombatStats { hp: s.max_hp, ..s.stats }, ..*s };
            let pt = potential(&r);
            achieve_candidates(&r, pt.as_ref(), &hunts_for(&r), true).is_empty()
        }
    }
}

/// Códigos (e quanto de cada) que o Deposit poupa e a venda nunca vende enquanto a meta vive: a
/// cadeia de insumos do craft/treino, o item a usar/reciclar/vender (até os restantes) e a cadeia
/// dele. O PRODUTO de um craft é lixo (a conquista conta o craft): vai ao banco/venda normalmente.
pub fn achieve_keep(s: &WorldState) -> BTreeMap<String, i32> {
    let k = s.knowledge;
    let rem = s.achievement.map_or(1, |g| g.remaining).clamp(1, ACH_BATCH);
    match want(s) {
        // A peça e a cadeia dela ficam: é equipamento, não o produto descartável de uma conquista.
        Some(Want::Gear(m)) => achievement_gear_goal(s, m, &hunts_for(s)).map_or_else(BTreeMap::new, |goal| {
            let mut per = chain_per_craft(k, &goal.item);
            per.insert(goal.item, 1);
            per
        }),
        Some(Want::Craft(item)) => without(chain_per_craft(k, item), item),
        Some(Want::Use(item)) | Some(Want::Sell(item)) | Some(Want::Recycle(item)) => {
            let mut per = chain_per_craft(k, item);
            per.insert(item.to_string(), rem);
            per
        }
        Some(Want::Train(skill, level)) => {
            match best_training(k, &s.skills, &s.skill_xp, skill, level, s.inventory, s.bank_all, s.pos).map(|p| p.action) {
                Some(TrainAction::Craft { item, .. }) => without(chain_per_craft(k, &item), &item),
                _ => BTreeMap::new(),
            }
        }
        _ => BTreeMap::new(),
    }
}

fn without(mut per: BTreeMap<String, i32>, item: &str) -> BTreeMap<String, i32> {
    per.remove(item);
    per
}

// A próxima peça a conseguir contra o monstro da meta (a mesma escolha que o planejador precifica,
// mais o mercado deste tick).
// PERF: um best_gear_goal_against por chamada (milhares de estimate_fight); roda poucas vezes por
// tick e só com meta de gear.
pub(crate) fn achievement_gear_goal(s: &WorldState, monster: &str, hunts: &HuntTable) -> Option<GearGoal> {
    let mob = s.knowledge.monster(monster)?;
    let market = market_ctx(s);
    best_gear_goal_against(s.knowledge, &GearCtx {
        base: &s.base, current: s.loadout, pool: s.gear_pool, target: None, level: s.level, skills: &s.skills,
        skill_xp: &s.skill_xp, inventory: s.inventory, bank: s.bank_all, pos: s.pos, skip: s.skip_gear,
        market: market.as_ref(), hunts,
    }, mob)
}

// O passo da meta de gear, como passo de conquista (para valer o score e as falhas dela).
fn gear_step(s: &WorldState, monster: &str, hunts: &HuntTable, relaxed: bool) -> Option<AchieveStep> {
    let goal = achievement_gear_goal(s, monster, hunts)?;
    Some(match gear_candidate(s, &goal, hunts, relaxed)? {
        Candidate::GearHunt { monster, tile, .. } => AchieveStep::Fight { monster, tile },
        Candidate::GearCraft { code, tile } => AchieveStep::Craft { item: code, tile },
        Candidate::GearGather { code, tile } => AchieveStep::Gather { resource: code, tile },
        Candidate::GearWithdraw { items } => AchieveStep::Withdraw(items),
        Candidate::GearStage { keep } => AchieveStep::Stage(keep),
        Candidate::Train { skill, action } => AchieveStep::Train { skill, action },
        Candidate::BuyItem { item, qty, offer } => AchieveStep::Buy { item, qty, offer },
        _ => return None,
    })
}

fn remaining(s: &WorldState) -> i32 { s.achievement.map_or(0, |g| g.remaining) }

// Luta da meta. `m` Some → só esse monstro, com o gate de vitória segura (valor esperado + Monte
// Carlo) sobre os stats ATUAIS e sem os perdidos com este gear; None → o melhor vencível (maior
// nível = mais XP). HP abaixo do piso → nada (o Rest-para-lutar cuida). `relaxed`: HP já cheio no
// estado e o alvo potencial = o monstro conta (o EquipLoadout troca o gear antes).
fn fight_step(s: &WorldState, m: Option<&str>, pt: Option<&PotentialTarget>, relaxed: bool) -> Option<AchieveStep> {
    if hp_frac(s) < FIGHT_HP_FLOOR {
        return None;
    }
    let k = s.knowledge;
    let banned = lost_with_current_gear(s);
    let found = match m {
        Some(m) => k.fight_target_excluding(&s.stats, Some(m), s.pos, &banned).filter(|(c, _)| c == m),
        None => k.best_fightable_excluding(&s.stats, s.pos, &banned),
    };
    if let Some((monster, tile)) = found {
        return Some(AchieveStep::Fight { monster, tile });
    }
    pt.filter(|p| relaxed && m.is_none_or(|m| p.code == m))
        .map(|p| AchieveStep::Fight { monster: p.code.clone(), tile: p.tile })
}

fn gather_step(s: &WorldState, resource: &str) -> Option<AchieveStep> {
    let k = s.knowledge;
    let r = k.resource(resource)?;
    if r.level > s.skills.level(&r.skill) {
        return None;
    }
    nearest_tile(k.resource_tiles(resource), s.pos).map(|tile| AchieveStep::Gather { resource: resource.to_string(), tile })
}

// Inventário e banco sem `item` (o produto que a conquista quer FABRICAR não conta como estoque).
// PERF: clona inventário/banco (dezenas de slots) por chamada; 1x por tick com meta de craft.
fn stock_without(s: &WorldState, item: &str) -> (Vec<InventorySlot>, Vec<ItemStack>) {
    (s.inventory.iter().filter(|x| x.code != item).cloned().collect(), s.bank_all.iter().filter(|x| x.code != item).cloned().collect())
}

// Próximo passo da cadeia de `qty` × `item` (resolvedor em lote, SEM mercado: meta de conquista
// não gasta ouro na cadeia). `fresh` = o produto em estoque não conta (craft/reciclagem).
// PERF: 1 resolve_batched (O(nós × recursos)) + best_training só na lacuna; cold path.
fn chain_step(s: &WorldState, item: &str, qty: i32, fresh: bool) -> Option<AchieveStep> {
    let k = s.knowledge;
    let (inv, bank) = if fresh { stock_without(s, item) } else { (s.inventory.to_vec(), s.bank_all.to_vec()) };
    match resolve_batched(k, &s.skills, &Owned { inventory: &inv, bank: &bank }, item, qty.max(1), None).next {
        Need::Gather { resource, .. } => nearest_tile(k.resource_tiles(&resource), s.pos).map(|tile| AchieveStep::Gather { resource, tile }),
        Need::Craft { item, .. } => workshop_for(s, &item).map(|tile| AchieveStep::Craft { item, tile }),
        Need::Withdraw { items } => withdraw_or_stage(s, items, &chain_per_craft(k, item)),
        Need::Blocked { skill, level, .. } => train_step(s, &skill, level),
        Need::Buy { .. } | Need::Done | Need::Unresolvable | Need::Hunt { .. } => None,
    }
}

// Saque capado ao espaço até GEAR_WITHDRAW_MAX_FULL (nunca dispara o Deposit no tick seguinte);
// sem espaço → staging com o próximo craft de cada receita de `per` (mesma invariante do gear).
fn withdraw_or_stage(s: &WorldState, items: Vec<(String, i32)>, per: &BTreeMap<String, i32>) -> Option<AchieveStep> {
    s.knowledge.nearest_bank(s.pos)?;
    let items = cap_to_room(s, items);
    if !items.is_empty() {
        return Some(AchieveStep::Withdraw(items));
    }
    stage_keep(s, per).map(AchieveStep::Stage)
}

// Treino de `skill` rumo a `level`: a mesma tradução do Train da slice 3 (insumos do item de treino
// pelo resolvedor, produto fora do estoque).
fn train_step(s: &WorldState, skill: &str, level: i32) -> Option<AchieveStep> {
    let k = s.knowledge;
    let plan = best_training(k, &s.skills, &s.skill_xp, skill, level, s.inventory, s.bank_all, s.pos)?;
    let train = |action| Some(AchieveStep::Train { skill: skill.to_string(), action });
    let TrainAction::Craft { item, .. } = plan.action else { return train(plan.action) };
    let yield_ = k.recipe(&item)?.quantity;
    let (inv, bank) = stock_without(s, &item);
    match resolve_batched(k, &s.skills, &Owned { inventory: &inv, bank: &bank }, &item, yield_, None).next {
        Need::Gather { resource, .. } => nearest_tile(k.resource_tiles(&resource), s.pos)
            .and_then(|tile| train(TrainAction::Gather { resource, tile })),
        Need::Craft { item, .. } => workshop_for(s, &item).and_then(|tile| train(TrainAction::Craft { item, tile })),
        Need::Withdraw { items } => withdraw_or_stage(s, items, &without(chain_per_craft(k, &item), &item)),
        Need::Blocked { .. } | Need::Buy { .. } | Need::Done | Need::Unresolvable | Need::Hunt { .. } => None,
    }
}

// Usar: com o item na mão usa até os restantes (teto da API); senão obtém um lote pela cadeia.
fn use_step(s: &WorldState, item: &str) -> Option<AchieveStep> {
    let rem = remaining(s).min(ACH_BATCH);
    let have = qty_in(s.inventory, item);
    if have > 0 {
        return Some(AchieveStep::Use { item: item.to_string(), qty: have.min(rem) });
    }
    chain_step(s, item, rem.min(ACH_ACQUIRE_BATCH), false)
}

// Reciclar: o item na mão vai ao workshop da skill da receita; senão fabrica um NOVO (o estoque do
// banco nunca é reciclado: pode ser gear de alguém).
// TODO(v2): itens na mochila que o EquipLoadout/pool pretendem vestir também são recicláveis aqui;
// na prática a receita escolhida (a mais barata) não é gear útil, mas não há guarda explícita.
fn recycle_step(s: &WorldState, item: &str) -> Option<AchieveStep> {
    let have = qty_in(s.inventory, item);
    if have > 0 {
        let tile = workshop_for(s, item)?;
        return Some(AchieveStep::Recycle { item: item.to_string(), qty: have.min(remaining(s)).min(ACH_BATCH), tile });
    }
    chain_step(s, item, 1, true)
}

// Compra no NPC (ouro): as mesmas guardas de buy_candidate (HP urgente, compra anterior não
// entregue, espaço até 75%, reserva GOLD_RESERVE e teto DAILY_SPEND_CAP via may_spend, banco para
// sacar a falta). O live_loop ainda reserva o gasto na CONTA antes de executar. Moeda que não é
// ouro (tasks_coin...) não está no Market → sem candidato (meta travada; TODO v2).
fn buy_step(s: &WorldState, item: &str) -> Option<AchieveStep> {
    let offer = s.market?.npc_buy_offer(item)?;
    if hp_urgent(s) || offer.unit_price <= 0 || s.buy_blocked.iter().any(|b| b == item) {
        return None;
    }
    let free = (GEAR_WITHDRAW_MAX_FULL * s.inv_max as f64).floor() as i64 - s.inv_count as i64;
    let price = offer.unit_price as i64;
    let by_reserve = (s.gold as i64 - GOLD_RESERVE as i64) / price;
    let by_cap = (DAILY_SPEND_CAP as i64 - s.spent_today as i64) / price;
    let q = (remaining(s) as i64).min(free).min(by_reserve).min(by_cap).min(ACH_BATCH as i64);
    let q = i32::try_from(q).ok().filter(|q| *q >= 1)?;
    if withdraw_needed(s.hand_gold, offer.unit_price.saturating_mul(q)) > 0 && s.knowledge.nearest_bank(s.pos).is_none() {
        return None;
    }
    may_spend(s.gold, offer.unit_price, q, s.spent_today).then(|| AchieveStep::Buy { item: item.to_string(), qty: q, offer })
}

// Venda no NPC: com o item na mão vai ao NPC; senão obtém um lote (banco/cadeia).
fn sell_step(s: &WorldState, item: &str) -> Option<AchieveStep> {
    let quote = s.market?.npc_sell_quote(item)?;
    let SellRoute::Npc { tile, .. } = quote.route else { return None };
    let have = qty_in(s.inventory, item);
    if have > 0 {
        return Some(AchieveStep::Sell { item: item.to_string(), qty: have.min(remaining(s)).min(ACH_BATCH), tile });
    }
    chain_step(s, item, remaining(s).min(ACH_ACQUIRE_BATCH), false)
}

// Meta de tasks: sem task → aceitar uma de MONSTROS (qualquer papel: o planejador só a dá a quem
// vence algum monstro); task pronta → entregar; task de monstro em curso → lutar por ela (score da
// meta). Task de item: os candidatos de sempre (item_task_candidates) já cuidam.
fn tasks_candidates(s: &WorldState, pt: Option<&PotentialTarget>, relaxed: bool) -> Vec<Candidate> {
    let k = s.knowledge;
    match s.task {
        None => k.task_master_tile(TaskKind::Monsters, s.pos)
            .map(|tile| Candidate::AcceptTask { kind: TaskKind::Monsters, tile }).into_iter().collect(),
        Some(t) if t.is_done() => t.kind.and_then(|kind| k.task_master_tile(kind, s.pos).map(|tile| Candidate::CompleteTask { kind, tile }))
            .into_iter().collect(),
        // Impossível de vencer: o cancelamento (com moeda) é o passo — não é meta travada.
        Some(t) if t.kind == Some(TaskKind::Monsters) => fight_step(s, Some(t.code), pt, relaxed)
            .map(|step| Candidate::Achieve { step })
            .or_else(|| relaxed.then(|| unbeatable_task_cancel(s, pt)).flatten())
            .into_iter().collect(),
        Some(_) => if relaxed { item_task_candidates(s) } else { Vec::new() },
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::loadout::{GearPool, LoadoutPlan, Source};
    use crate::brain::profile::CharacterProfile;
    use crate::brain::step::Step;
    use crate::brain::training::TrainAction;
    use crate::brain::utility::*;
    use crate::gear::{GearStats, Loadout, Slot};
    use crate::models::{ActiveTask, CombatStats, InventorySlot, ItemStack, Skills, TaskKind};
    use crate::planner::cost::{Prereq, WorkKind};
    use crate::planner::rank::Goal;
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{CraftInfo, DropRate, Effect, Item, MapContent, MapInteractions, MapTile, Monster, RecipeItem, Resource};

    fn tile(x: i32, y: i32, t: &str, c: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() }
    }
    fn mon(code: &str, level: i32, hp: i32, atk: i32) -> Monster {
        Monster { critical_strike: 0, initiative: 0, effects: vec![], code: code.into(), name: code.into(), level, hp,
            attack_fire: 0, attack_earth: atk, attack_water: 0, attack_air: 0, res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![] }
    }
    fn item(code: &str, ty: &str, atk: i32, craft: Option<(&str, &str, i32)>) -> Item {
        Item { conditions: vec![], code: code.into(), name: code.into(), level: 1, type_: ty.into(), subtype: String::new(),
            effects: if atk > 0 { vec![Effect { code: "attack_earth".into(), value: atk }] } else { vec![] },
            craft: craft.map(|(skill, ing, q)| CraftInfo { skill: skill.into(), level: 1, quantity: 1, items: vec![RecipeItem { code: ing.into(), quantity: q }] }) }
    }
    // chicken (nv 1, perto), boar (nv 3, bate forte), wolf (nv 5); copper_rocks; workshops; banco (5,5);
    // tasks master de monstros (1,3).
    fn world() -> &'static Knowledge {
        Box::leak(Box::new(Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(4, 4, "monster", "boar"), tile(7, 7, "monster", "wolf"),
                 tile(2, 0, "resource", "copper_rocks"), tile(1, 0, "workshop", "mining"), tile(1, 1, "workshop", "cooking"),
                 tile(1, 2, "workshop", "weaponcrafting"), tile(5, 5, "bank", "bank"), tile(1, 3, "tasks_master", "monsters")],
            vec![mon("chicken", 1, 30, 5), mon("boar", 3, 60, 30), mon("wolf", 5, 100, 5)],
            vec![item("wooden_stick", "weapon", 4, None), item("sword", "weapon", 20, None),
                 item("copper_ore", "resource", 0, None), item("copper_bar", "resource", 0, Some(("mining", "copper_ore", 3))),
                 item("stew", "consumable", 0, Some(("cooking", "copper_ore", 2))),
                 item("copper_dagger", "weapon", 2, Some(("weaponcrafting", "copper_bar", 2)))],
        )))
    }
    fn leak<T>(t: T) -> &'static T { Box::leak(Box::new(t)) }
    fn worn(code: &str) -> &'static Loadout {
        let mut l = Loadout::default();
        l.set(Slot::Weapon, code.into());
        leak(l)
    }
    fn pool(entries: &[(&str, Source)]) -> &'static GearPool {
        leak(GearPool { items: entries.iter().map(|(c, s)| (c.to_string(), 1, *s)).collect() })
    }
    fn inv(slots: &[(&str, i32)]) -> &'static [InventorySlot] {
        leak(slots.iter().enumerate().map(|(i, (c, q))| InventorySlot { slot: i as i32, code: c.to_string(), quantity: *q }).collect::<Vec<_>>())
    }
    fn goal(kind: WorkKind, prerequisite: Option<Prereq>) -> &'static Goal {
        leak(Goal { achievement: "a1".into(), objective: 0, kind, prerequisite, value: 1.0, since: 0 })
    }
    fn kill(m: &str) -> WorkKind { WorkKind::Kill { monster: m.into() } }

    // Personagem com `weapon` vestida, HP cheio (stats = base + arma), mining 1, cooking 1, weaponcrafting 1.
    fn st(weapon: &str, gear: &'static GearPool, goal: Option<&'static Goal>, remaining: i32) -> WorldState<'static> {
        let k = world();
        let l = worn(weapon);
        let atk = k.item(weapon).map_or(0, |i| i.gear_stats().attack[1]);
        let skills = Skills { mining: 1, cooking: 1, weaponcrafting: 1, ..Default::default() };
        WorldState {
            hp: 100, max_hp: 100, level: 1, pos: (0, 0), inv_count: 0, inv_max: 100,
            stats: CombatStats { attack: [0, atk, 0, 0], res: [0; 4], hp: 100, max_hp: 100, ..Default::default() },
            knowledge: k, inventory: &[], bank_items: &[], bank_all: &[], task: None, profile: leak(CharacterProfile::new(vec![])), // sem tasks: o AcceptTask (0.6) não entra
            loadout: l, gear_pool: gear, base: GearStats { hp: 100, ..Default::default() }, skip_equip: &[], skip_gear: &[], lost_fights: &[],
            skill_xp: Default::default(), skills,
            market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0,
            bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[],
            achievement: goal.map(|g| GoalView { goal: g, remaining, pinned: false }), task_cancel_ok: false,
        }
    }
    fn sword_state(goal: Option<&'static Goal>) -> WorldState<'static> {
        st("sword", pool(&[("sword", Source::Worn)]), goal, 10)
    }
    fn achieve_of(s: &WorldState) -> Option<AchieveStep> {
        candidates(s).find_map(|c| match c { Candidate::Achieve { step } => Some(step), _ => None })
    }

    #[test]
    fn kill_goal_fights_that_monster_instead_of_the_best() {
        let s = sword_state(None);
        assert!(matches!(decide(&s), Some(Candidate::Fight { code, .. }) if code == "wolf"), "sem meta: o de maior nível");
        let s = sword_state(Some(goal(kill("chicken"), None)));
        let c = decide(&s).unwrap();
        assert_eq!(c, Candidate::Achieve { step: AchieveStep::Fight { monster: "chicken".into(), tile: (3, 0) } });
        assert!((score(&c, &s) - ACHIEVEMENT_SCORE).abs() < 1e-12);
        assert_eq!(next_step(&c, &s), Step::Move { x: 3, y: 0 });
        let mut there = sword_state(Some(goal(kill("chicken"), None)));
        there.pos = (3, 0);
        assert_eq!(next_step(&c, &there), Step::Fight);
        // Drop num monstro = lutar nele.
        let s = sword_state(Some(goal(WorkKind::Drop { item: "feather".into(), monster: "chicken".into() }, None)));
        assert!(matches!(achieve_of(&s), Some(AchieveStep::Fight { monster, .. }) if monster == "chicken"));
    }

    #[test]
    fn kill_goal_counted_locally_stops_at_zero_and_asks_for_progress() {
        // Task 6 (ao vivo): in_every_color concluída às 21:57:59 e os dois Fighters seguiram matando
        // blue_slime até a próxima leitura de progresso (~23 min). As vitórias contra o monstro da
        // meta são contadas localmente; zerado → Satisfied (nem passo, nem travada) e o live_loop
        // pede uma leitura de progresso já.
        let g = goal(kill("chicken"), None);
        let s = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 0);
        assert_eq!(achieve_of(&s), None);
        assert!(!goal_stuck(&s));
        assert!(counted_work_done(&s));
        assert!(!prerequisite_reached(&s));
        let s = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 1);
        assert!(matches!(achieve_of(&s), Some(AchieveStep::Fight { monster, .. }) if monster == "chicken"));
        assert!(!counted_work_done(&s));
        // Drop não é contado (o drop é aleatório): o progresso decide.
        let d = goal(WorkKind::Drop { item: "feather".into(), monster: "chicken".into() }, None);
        let s = st("sword", pool(&[("sword", Source::Worn)]), Some(d), 0);
        assert!(achieve_of(&s).is_some());
        assert!(!counted_work_done(&s));
        assert!(!counted_work_done(&sword_state(None)));
        // Unidades de uma luta: só a vitória conta, e só numa meta de kill daquele monstro.
        assert_eq!(fight_units(g, "chicken", Some(true)), 1);
        assert_eq!(fight_units(g, "chicken", Some(false)), 0);
        assert_eq!(fight_units(g, "wolf", Some(true)), 0);
        assert_eq!(fight_units(d, "chicken", Some(true)), 0);
    }

    #[test]
    fn kill_goal_with_unsafe_current_gear_equips_for_that_monster_first() {
        let g = goal(kill("boar"), None);
        let s = st("wooden_stick", pool(&[("wooden_stick", Source::Worn), ("sword", Source::Inventory)]), Some(g), 10);
        assert_eq!(achieve_of(&s), None, "o graveto não vence o boar: nada de luta insegura");
        assert!(!goal_stuck(&s), "o equip resolve: não é meta travada");
        match decide(&s) {
            Some(Candidate::EquipLoadout { plan, target }) => {
                assert_eq!(target, "boar", "o equip mira o monstro da meta, não o alvo genérico");
                assert_eq!(plan, LoadoutPlan { unequip: vec![], equip: vec![(Slot::Weapon, "sword".into(), 1)], withdraw: vec![] });
            }
            other => panic!("esperava EquipLoadout, veio {other:?}"),
        }
        let s = st("sword", pool(&[("sword", Source::Worn), ("wooden_stick", Source::Inventory)]), Some(g), 10);
        assert!(matches!(decide(&s), Some(Candidate::Achieve { step: AchieveStep::Fight { monster, .. } }) if monster == "boar"));
        // Ninguém do pool vence: a meta está travada (o live_loop pula por uma janela).
        let s = st("wooden_stick", pool(&[("wooden_stick", Source::Worn)]), Some(g), 10);
        assert!(goal_stuck(&s));
    }

    #[test]
    fn rest_to_fight_still_works_for_goal_fights() {
        // Acha um HP em que o chicken ainda é seguro mas o boar (a meta) não: descansa em vez de
        // lutar com o chicken.
        let g = goal(kill("boar"), None);
        let mut found = false;
        for hp in (50..=100).rev() {
            let mut s = sword_state(Some(g));
            s.hp = hp;
            s.stats.hp = hp;
            let cs: Vec<Candidate> = candidates(&s).collect();
            let goal_fight = cs.iter().any(|c| matches!(c, Candidate::Achieve { .. }));
            let weak_fight = cs.iter().any(|c| matches!(c, Candidate::Fight { .. }));
            if !goal_fight && weak_fight {
                assert_eq!(decide(&s), Some(Candidate::Rest), "HP {hp}");
                assert!(!goal_stuck(&s), "só falta HP: não é travada");
                found = true;
                break;
            }
        }
        assert!(found, "o mundo do teste deveria ter um HP intermediário");
    }

    #[test]
    fn gather_goal_gathers_that_resource() {
        let s = sword_state(Some(goal(WorkKind::Gather { item: "copper_ore".into(), resource: "copper_rocks".into() }, None)));
        let c = decide(&s).unwrap();
        assert_eq!(c, Candidate::Achieve { step: AchieveStep::Gather { resource: "copper_rocks".into(), tile: (2, 0) } });
        let mut there = sword_state(None);
        there.pos = (2, 0);
        assert_eq!(next_step(&c, &there), Step::Gather);
        // Skill abaixo do recurso: sem candidato, meta travada.
        let mut low = sword_state(Some(goal(WorkKind::Gather { item: "copper_ore".into(), resource: "copper_rocks".into() }, None)));
        low.skills.mining = 0;
        assert_eq!(achieve_of(&low), None);
        assert!(goal_stuck(&low));
    }

    #[test]
    fn craft_goal_follows_the_resolver_chain() {
        let g = goal(WorkKind::Craft { item: "copper_bar".into() }, None);
        let s = sword_state(Some(g));
        assert_eq!(achieve_of(&s), Some(AchieveStep::Gather { resource: "copper_rocks".into(), tile: (2, 0) }));
        let mut s = sword_state(Some(g));
        s.inventory = inv(&[("copper_ore", 3)]);
        s.inv_count = 3;
        assert_eq!(achieve_of(&s), Some(AchieveStep::Craft { item: "copper_bar".into(), tile: (1, 0) }));
        // O produto em estoque não conta (a conquista conta CRAFTS): continua produzindo.
        let mut s = sword_state(Some(g));
        s.bank_all = leak(vec![ItemStack { code: "copper_bar".into(), quantity: 9 }]);
        assert_eq!(achieve_of(&s), Some(AchieveStep::Gather { resource: "copper_rocks".into(), tile: (2, 0) }));
        // Insumo no banco: saca.
        let mut s = sword_state(Some(g));
        s.bank_all = leak(vec![ItemStack { code: "copper_ore".into(), quantity: 3 }]);
        assert_eq!(achieve_of(&s), Some(AchieveStep::Withdraw(vec![("copper_ore".into(), 3)])));
        assert_eq!(next_step(&Candidate::Achieve { step: AchieveStep::Withdraw(vec![("copper_ore".into(), 3)]) }, &s), Step::Move { x: 5, y: 5 });
    }

    #[test]
    fn level_prerequisite_fights_the_best_xp_monster() {
        let g = goal(WorkKind::Unblock, Some(Prereq::LevelCharacter { name: "hero".into(), level: 5 }));
        let s = sword_state(Some(g));
        assert!(matches!(achieve_of(&s), Some(AchieveStep::Fight { monster, .. }) if monster == "wolf"));
        assert!(matches!(decide(&s), Some(Candidate::Achieve { .. })));
        // LevelUp (combat_level) também luta pelo XP.
        assert!(matches!(achieve_of(&sword_state(Some(goal(WorkKind::LevelUp, None)))), Some(AchieveStep::Fight { monster, .. }) if monster == "wolf"));
        // GetGear de um monstro desconhecido não tem passo — travada (o live_loop a pula), e nunca
        // vira luta de XP (review final, I3).
        let gear = sword_state(Some(goal(WorkKind::Unblock, Some(Prereq::GetGear { name: "hero".into(), monster: "x".into() }))));
        assert_eq!(achieve_of(&gear), None);
        assert!(goal_stuck(&gear));
        // Já no nível: cumprido — sem candidato e sem contar como travada.
        let mut s = sword_state(Some(g));
        s.level = 5;
        assert_eq!(achieve_of(&s), None);
        assert!(!goal_stuck(&s));
    }

    // ---- gear: buscar o equipamento que vence o monstro da meta ----

    // Mundo com uma lâmina fabricável que vence o wolf (o graveto não vence).
    fn blade_world() -> &'static Knowledge {
        Box::leak(Box::new(Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(2, 0, "resource", "copper_rocks"),
                 tile(1, 2, "workshop", "weaponcrafting"), tile(5, 5, "bank", "bank")],
            vec![mon("chicken", 1, 30, 5), mon("wolf", 5, 100, 5)],
            vec![item("wooden_stick", "weapon", 4, None), item("copper_ore", "resource", 0, None),
                 item("iron_blade", "weapon", 20, Some(("weaponcrafting", "copper_ore", 3)))],
        )))
    }

    fn gear_goal_for(monster: &str) -> &'static Goal {
        goal(WorkKind::Unblock, Some(Prereq::GetGear { name: "hero".into(), monster: monster.into() }))
    }

    fn stick_hero(extra: &'static GearPool, inventory: &'static [InventorySlot]) -> WorldState<'static> {
        let mut s = st("wooden_stick", extra, Some(gear_goal_for("wolf")), 10);
        s.knowledge = blade_world();
        s.inventory = inventory;
        s.inv_count = inventory.iter().map(|x| x.quantity as u32).sum();
        s
    }

    #[test]
    fn a_gear_prerequisite_walks_the_chain_with_the_achievement_score() {
        let s = stick_hero(pool(&[("wooden_stick", Source::Worn)]), &[]);
        assert!(matches!(achieve_of(&s), Some(AchieveStep::Gather { ref resource, .. }) if resource == "copper_rocks"), "{:?}", achieve_of(&s));
        let c = Candidate::Achieve { step: achieve_of(&s).unwrap() };
        assert!((score(&c, &s) - ACHIEVEMENT_SCORE).abs() < 1e-12);
        assert!(!goal_stuck(&s));
        assert_eq!(preferred_monster(&s), Some("wolf"));
        // Com os insumos na mão: fabrica a peça.
        let s = stick_hero(pool(&[("wooden_stick", Source::Worn)]), inv(&[("copper_ore", 3)]));
        assert!(matches!(achieve_of(&s), Some(AchieveStep::Craft { ref item, tile: (1, 2) }) if item == "iron_blade"), "{:?}", achieve_of(&s));
        // A peça e os insumos não vão para o banco nem são vendidos enquanto a meta vive.
        let keep = achieve_keep(&s);
        assert!(keep.contains_key("iron_blade") && keep.contains_key("copper_ore"), "{keep:?}");
    }

    #[test]
    fn a_gear_prerequisite_is_satisfied_once_the_owned_pool_beats_the_monster() {
        // A lâmina no inventário (ou no banco, feita por outro): nada a fabricar; o EquipLoadout veste.
        for source in [Source::Inventory, Source::Bank] {
            let s = stick_hero(pool(&[("wooden_stick", Source::Worn), ("iron_blade", source)]), &[]);
            assert_eq!(achieve_of(&s), None, "{source:?}");
            assert!(!goal_stuck(&s));
            assert!(prerequisite_reached(&s), "o plano é refeito e vira luta");
            assert_eq!(preferred_monster(&s), Some("wolf"));
            assert!(matches!(decide(&s), Some(Candidate::EquipLoadout { .. })), "{:?}", decide(&s));
        }
    }

    // A peça pede um material que só cai do chicken: a conquista caça, e vestir-se para a caça
    // não conta como travada.
    #[test]
    fn a_gear_prerequisite_hunts_the_material_it_lacks() {
        let k: &'static Knowledge = Box::leak(Box::new(Knowledge::build(
            vec![], vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(1, 2, "workshop", "weaponcrafting"), tile(5, 5, "bank", "bank")],
            vec![{
                let mut c = mon("chicken", 1, 30, 5);
                c.drops = vec![DropRate { code: "feather".into(), rate: 1, min_quantity: 1, max_quantity: 1 }];
                c
            }, mon("wolf", 5, 100, 5)],
            vec![item("wooden_stick", "weapon", 4, None), item("feather", "resource", 0, None),
                 item("iron_blade", "weapon", 20, Some(("weaponcrafting", "feather", 3)))],
        )));
        let mut s = stick_hero(pool(&[("wooden_stick", Source::Worn)]), &[]);
        s.knowledge = k;
        assert!(matches!(achieve_of(&s), Some(AchieveStep::Fight { ref monster, tile: (3, 0) }) if monster == "chicken"), "{:?}", achieve_of(&s));
        assert!(!goal_stuck(&s));
        s.hp = 30;
        s.stats.hp = 30;
        assert_eq!(achieve_of(&s), None, "espera a vida");
        assert!(!goal_stuck(&s));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn chain_of_an_achievement_step_starts_at_the_achievement() {
        use crate::brain::trace::chain;
        let s = stick_hero(pool(&[("wooden_stick", Source::Worn)]), &[]);
        let c = chain(&s, &Candidate::Achieve { step: achieve_of(&s).unwrap() });
        let got: Vec<_> = c.iter().map(|n| (n.depth, n.kind.as_str(), n.label.as_str(), n.active)).collect();
        assert_eq!(got, vec![
            (0, "achievement", "a1", false),
            (1, "prereq_gear", "wolf", false),
            (2, "gear", "iron_blade", false),
            (3, "gather", "copper_ore (copper_rocks)", true),
        ]);
        // A conquista leva o valor (pontos/hora) com que foi escolhida; os outros nós não.
        assert_eq!(c[0].rate, Some(s.achievement.unwrap().goal.value));
        assert!(c[1..].iter().all(|n| n.rate.is_none()));
    }

    // A conquista conta CRAFTS: o estoque do produto não pode parecer progresso.
    #[test]
    fn chain_of_a_craft_goal_ignores_the_product_in_stock() {
        use crate::brain::trace::chain;
        let mut s = sword_state(Some(goal(WorkKind::Craft { item: "copper_bar".into() }, None)));
        s.bank_all = leak(vec![ItemStack { code: "copper_bar".into(), quantity: 50 }]);
        let c = chain(&s, &Candidate::Achieve { step: achieve_of(&s).unwrap() });
        assert_eq!((c[1].kind.as_str(), c[1].have, c[1].need), ("item", None, Some(10)), "{c:?}");
        assert_eq!((c[2].kind.as_str(), c[2].need.unwrap() > 0, c[2].active), ("gather", true, true), "{c:?}");
    }

    #[test]
    fn chain_nests_a_task_under_its_achievement_and_shows_the_level_fight() {
        use crate::brain::trace::chain;
        let mut s = sword_state(Some(goal(WorkKind::Tasks, None)));
        s.task = Some(crate::models::ActiveTask { code: "wolf", kind: None, progress: 1, total: 5 });
        let step = AchieveStep::Fight { monster: "wolf".into(), tile: (4, 0) };
        let c = chain(&s, &Candidate::Achieve { step: step.clone() });
        assert_eq!(c.iter().map(|n| (n.depth, n.kind.as_str())).collect::<Vec<_>>(), vec![(0, "achievement"), (1, "task")]);

        let lvl = goal(WorkKind::Unblock, Some(Prereq::LevelCharacter { name: "hero".into(), level: 5 }));
        let c = chain(&sword_state(Some(lvl)), &Candidate::Achieve { step });
        let got: Vec<_> = c.iter().map(|n| (n.depth, n.kind.as_str(), n.label.as_str(), n.active)).collect();
        assert_eq!(got[1..], [(1, "prereq_level", "5", false), (2, "fight", "wolf", true)]);
    }

    #[test]
    fn a_gear_prerequisite_nothing_can_reach_is_stuck() {
        let mut s = stick_hero(pool(&[("wooden_stick", Source::Worn)]), &[]);
        s.achievement = Some(GoalView { goal: gear_goal_for("x"), remaining: 10, pinned: false });
        assert_eq!(achieve_of(&s), None);
        assert!(goal_stuck(&s));
    }

    #[test]
    fn reached_prerequisite_is_detected_only_for_prerequisite_goals() {
        // Review final, M2: o degrau alcançado pede um replanejamento (o próximo degrau é atribuído já).
        let lvl = goal(WorkKind::Unblock, Some(Prereq::LevelCharacter { name: "hero".into(), level: 5 }));
        let mut s = sword_state(Some(lvl));
        assert!(!prerequisite_reached(&s), "ainda no nível 1");
        s.level = 5;
        assert!(prerequisite_reached(&s));
        let train = goal(WorkKind::Unblock, Some(Prereq::TrainSkill { name: "hero".into(), skill: "mining".into(), level: 3 }));
        let mut s = sword_state(Some(train));
        assert!(!prerequisite_reached(&s));
        s.skills.mining = 3;
        assert!(prerequisite_reached(&s));
        // Trabalho contado localmente zerado também é "Satisfied", mas não é pré-requisito: o progresso
        // da conta decide (sem replanejar sobre o mesmo snapshot).
        let mut s = sword_state(Some(goal(WorkKind::Use { item: "x".into() }, None)));
        s.achievement = Some(GoalView { goal: s.achievement.unwrap().goal, remaining: 0, pinned: false });
        assert!(!prerequisite_reached(&s));
        assert!(!prerequisite_reached(&sword_state(None)));
    }

    #[test]
    fn train_prerequisite_trains_the_skill() {
        let g = goal(WorkKind::Unblock, Some(Prereq::TrainSkill { name: "hero".into(), skill: "mining".into(), level: 3 }));
        let s = sword_state(Some(g));
        assert_eq!(achieve_of(&s), Some(AchieveStep::Train { skill: "mining".into(),
            action: TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) } }));
        let mut done = sword_state(Some(g));
        done.skills.mining = 3;
        assert_eq!(achieve_of(&done), None);
        assert!(!goal_stuck(&done));
    }

    #[test]
    fn use_goal_uses_held_consumable_and_acquires_it_otherwise() {
        let g = goal(WorkKind::Use { item: "stew".into() }, None);
        let mut s = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 10);
        s.inventory = inv(&[("stew", 3)]);
        s.inv_count = 3;
        let c = Candidate::Achieve { step: AchieveStep::Use { item: "stew".into(), qty: 3 } };
        assert_eq!(decide(&s), Some(c.clone()));
        assert_eq!(next_step(&c, &s), Step::Use { code: "stew".into(), quantity: 3 }, "usa onde está");
        let mut s2 = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 2);
        s2.inventory = inv(&[("stew", 3)]);
        assert_eq!(achieve_of(&s2), Some(AchieveStep::Use { item: "stew".into(), qty: 2 }), "nunca além dos restantes");
        let mut done = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 0);
        done.inventory = inv(&[("stew", 3)]);
        assert_eq!(achieve_of(&done), None);
        assert!(!goal_stuck(&done), "restantes locais zerados: espera o progresso novo");
        // Sem o consumível: fabrica pela cadeia.
        let mut s3 = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 10);
        s3.inventory = inv(&[("copper_ore", 2)]);
        assert_eq!(achieve_of(&s3), Some(AchieveStep::Craft { item: "stew".into(), tile: (1, 1) }));
    }

    #[test]
    fn recycle_goal_crafts_then_recycles() {
        let g = goal(WorkKind::Recycle { item: "copper_dagger".into() }, None);
        let mut s = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 10);
        s.inventory = inv(&[("copper_bar", 2)]);
        assert_eq!(achieve_of(&s), Some(AchieveStep::Craft { item: "copper_dagger".into(), tile: (1, 2) }));
        let mut s = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 10);
        s.inventory = inv(&[("copper_dagger", 1)]);
        let step = achieve_of(&s).unwrap();
        assert_eq!(step, AchieveStep::Recycle { item: "copper_dagger".into(), qty: 1, tile: (1, 2) });
        let c = Candidate::Achieve { step };
        assert_eq!(next_step(&c, &s), Step::Move { x: 1, y: 2 });
        s.pos = (1, 2);
        assert_eq!(next_step(&c, &s), Step::Recycle { code: "copper_dagger".into(), quantity: 1 });
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // o teste É sobre a ordem das constantes
    fn achievement_score_sits_between_task_fights_and_gear_preemption() {
        // Ordem documentada em utility.rs (ver o comentário da ordem de scores).
        assert!(ACHIEVEMENT_SCORE > TASK_FIGHT_SCORE && ACHIEVEMENT_SCORE > TASK_GATHER_SCORE);
        for role in [ROLE_GATHER_SCORE, ROLE_TRAIN_SCORE, FULFILL_SCORE, SELL_SCORE_ACTIVE, REST_TO_FIGHT_SCORE, TRAIN_SCORE, GEAR_WITHDRAW_SCORE] {
            assert!(ACHIEVEMENT_SCORE > role);
        }
        assert!(ACHIEVEMENT_SCORE < GEAR_PREEMPT_SCORE - 0.0005, "abaixo do menor desvio da preempção (Train 0.5895)");
        assert!(ACHIEVEMENT_SCORE < ACCEPT_TASK_SCORE - 0.001 * 2.0);
        assert!(ACHIEVEMENT_SCORE < EQUIP_LOADOUT_SCORE && ACHIEVEMENT_SCORE < CRAFT_SCORE);
        // A luta da meta vence a luta da task ativa (0.58).
        let mut s = sword_state(Some(goal(kill("chicken"), None)));
        s.task = Some(ActiveTask { code: "wolf", kind: Some(TaskKind::Monsters), progress: 0, total: 10 });
        assert!(matches!(decide(&s), Some(Candidate::Achieve { .. })));
        // Rest urgente continua vencendo.
        let mut s = sword_state(Some(goal(kill("chicken"), None)));
        s.hp = 20;
        s.stats.hp = 20;
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn keep_sets_protect_goal_materials_from_deposit_and_sale() {
        // Depósito: os insumos da cadeia da meta de craft ficam na mochila.
        let g = goal(WorkKind::Craft { item: "copper_dagger".into() }, None);
        let mut s = st("sword", pool(&[("sword", Source::Worn)]), Some(g), 10);
        s.inventory = inv(&[("copper_bar", 1), ("copper_ore", 2), ("feather", 40)]);
        s.inv_count = 43;
        s.pos = (5, 5);
        match next_step(&Candidate::Deposit, &s) {
            Step::DepositExcept { keep } => {
                assert!(keep.contains(&("copper_bar".to_string(), 1)), "{keep:?}");
                assert!(keep.contains(&("copper_ore".to_string(), 2)), "{keep:?}");
                assert!(!keep.iter().any(|(c, _)| c == "feather"));
            }
            other => panic!("esperava DepositExcept, veio {other:?}"),
        }
        let mut plain = st("sword", pool(&[("sword", Source::Worn)]), None, 10);
        plain.inventory = s.inventory;
        plain.pos = (5, 5);
        assert_eq!(next_step(&Candidate::Deposit, &plain), Step::Deposit, "sem meta: o depósito de sempre");
        // Venda: o consumível da meta de uso nunca vai para o NPC.
        let tiles = std::collections::HashMap::from([("merchant".to_string(), (2, 3))]);
        let npc = crate::world::models::NpcItem { code: "stew".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: None, sell_price: Some(30) };
        let m = leak(crate::world::market::Market::build(&[], &[npc], &std::collections::HashMap::new(), "me", None, &tiles));
        let sells = |s: &WorldState| candidates(s).any(|c| matches!(&c, Candidate::SellSurplus { plan, .. } if plan.item == "stew"));
        let mut control = st("sword", pool(&[("sword", Source::Worn)]), None, 10);
        control.inventory = inv(&[("stew", 5)]);
        control.market = Some(m);
        assert!(sells(&control), "controle: sem meta o excedente é vendido");
        let mut s = st("sword", pool(&[("sword", Source::Worn)]), Some(goal(WorkKind::Use { item: "stew".into() }, None)), 10);
        s.inventory = inv(&[("stew", 5)]);
        s.market = Some(m);
        assert!(!sells(&s), "material da meta não é vendido");
    }

    #[test]
    fn tasks_goal_accepts_and_completes_monster_tasks_for_any_role() {
        let g = goal(WorkKind::Tasks, None);
        let p = leak(CharacterProfile::for_role(crate::brain::profile::Role::Miner));
        let mut s = sword_state(Some(g));
        s.profile = p;
        assert!(candidates(&s).any(|c| c == Candidate::AcceptTask { kind: TaskKind::Monsters, tile: (1, 3) }));
        s.task = Some(ActiveTask { code: "chicken", kind: Some(TaskKind::Monsters), progress: 3, total: 10 });
        assert!(matches!(decide(&s), Some(Candidate::Achieve { step: AchieveStep::Fight { monster, .. } }) if monster == "chicken"));
        s.task = Some(ActiveTask { code: "chicken", kind: Some(TaskKind::Monsters), progress: 10, total: 10 });
        assert_eq!(decide(&s), Some(Candidate::CompleteTask { kind: TaskKind::Monsters, tile: (1, 3) }));
    }

    #[test]
    fn unbeatable_monster_task_is_cancelled_when_a_coin_is_available() {
        // Task de boar e nenhum gear do pool o vence: com 1 tasks_coin, cancelar no mestre de monstros.
        let task = Some(ActiveTask { code: "boar", kind: Some(TaskKind::Monsters), progress: 2, total: 10 });
        let base = |coins: i32, ok: bool, gear: &'static GearPool| {
            let mut s = st("wooden_stick", gear, None, 0);
            s.task = task;
            s.inventory = inv(&[("tasks_coin", coins)]);
            s.task_cancel_ok = ok;
            s
        };
        let stick = pool(&[("wooden_stick", Source::Worn)]);
        assert_eq!(decide(&base(1, true, stick)), Some(Candidate::CancelTask { tile: (1, 3) }));
        let cancels = |s: &WorldState| candidates(s).any(|c| matches!(c, Candidate::CancelTask { .. }));
        assert!(!cancels(&base(0, true, stick)), "sem moeda: nada a fazer (comportamento anterior)");
        assert!(!cancels(&base(1, false, stick)), "janela depois de um cancelamento: não queima moedas em laço");
        // Vencível com o gear possuído: não cancela (o EquipLoadout prepara a luta da task).
        let with_sword = pool(&[("wooden_stick", Source::Worn), ("sword", Source::Inventory)]);
        assert!(!cancels(&base(1, true, with_sword)));
        // Task concluída: entrega, não cancela.
        let mut done = base(1, true, stick);
        done.task = Some(ActiveTask { code: "boar", kind: Some(TaskKind::Monsters), progress: 10, total: 10 });
        assert!(!cancels(&done));
        // Meta de tasks com a task impossível e com moeda: não é travada (o cancelamento resolve).
        let mut g = base(1, true, stick);
        g.achievement = Some(GoalView { goal: goal(WorkKind::Tasks, None), remaining: 5, pinned: false });
        assert!(!goal_stuck(&g));
    }

    #[test]
    fn no_goal_means_no_achievement_candidates() {
        let s = sword_state(None);
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::Achieve { .. })));
        assert!(!goal_stuck(&s));
        assert!(achieve_keep(&s).is_empty());
    }
}
