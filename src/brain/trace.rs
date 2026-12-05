//! O rastro de uma decisão para a tela de Decisões: as opções pontuadas e a cadeia de objetivos
//! que a ação escolhida serve. Só leitura: nada aqui muda o que o bot faz.

use protocol::{ChainNode, OptionView};

use crate::brain::achieve::{achievement_gear_goal, AchieveStep};
use crate::brain::training::TrainAction;
use crate::brain::utility::{current_gear_goal, hunts_for, Candidate, FulfillStep, RoleTrainStep, Traced, WorldState};
use crate::planner::cost::{Prereq, WorkKind};
use crate::telemetry::convert::decision_name;
use crate::world::resolver::{HuntTable, MAX_DEPTH};

// Em que a ação trabalha, para marcar o nó ativo: um item, um recurso ou um monstro.
#[derive(Default)]
struct Focus<'a> {
    item: Option<&'a str>,
    resource: Option<&'a str>,
    monster: Option<&'a str>,
    /// O que a ação está comprando (vence a origem normal do ingrediente).
    buy: Option<&'a str>,
}

fn names(list: &[(String, i32)]) -> String {
    list.iter().map(|(c, q)| format!("{q}× {c}")).collect::<Vec<_>>().join(", ")
}

// O alvo da opção, em códigos do jogo.
fn target(c: &Candidate) -> String {
    match c {
        Candidate::Gather { code, .. } | Candidate::Fight { code, .. } | Candidate::Craft { code, .. }
        | Candidate::TaskGather { code, .. } | Candidate::TaskCraft { code, .. } | Candidate::GearCraft { code, .. }
        | Candidate::GearGather { code, .. } => code.clone(),
        Candidate::GearHunt { monster, item, .. } => format!("{item} ({monster})"),
        Candidate::Withdraw { items } | Candidate::GearWithdraw { items } => names(items),
        Candidate::EquipLoadout { target, .. } => target.clone(),
        Candidate::TradeTask { code, quantity, .. } => format!("{quantity}× {code}"),
        Candidate::BuyItem { item, qty, .. } => format!("{qty}× {item}"),
        Candidate::Train { skill, .. } | Candidate::RoleTrain { skill, .. } => skill.clone(),
        Candidate::FulfillRequest { item, qty, .. } => format!("{qty}× {item}"),
        Candidate::Achieve { step } => match step {
            AchieveStep::Fight { monster, .. } => monster.clone(),
            AchieveStep::Gather { resource, .. } => resource.clone(),
            AchieveStep::Craft { item, .. } => item.clone(),
            AchieveStep::Withdraw(items) | AchieveStep::Stage(items) => names(items),
            AchieveStep::Train { skill, .. } => skill.clone(),
            AchieveStep::Use { item, qty } | AchieveStep::Recycle { item, qty, .. } | AchieveStep::Sell { item, qty, .. }
            | AchieveStep::Buy { item, qty, .. } => format!("{qty}× {item}"),
        },
        Candidate::Rest | Candidate::FoodRestock { .. } | Candidate::Deposit | Candidate::AcceptTask { .. } | Candidate::CompleteTask { .. }
        | Candidate::CancelTask { .. } | Candidate::GearStage { .. } | Candidate::SellSurplus { .. }
        | Candidate::CancelStaleOrder { .. } => String::new(),
    }
}

/// As opções pontuadas, na ordem de `Traced::scored`.
pub fn options(t: &Traced) -> Vec<OptionView> {
    t.scored
        .iter()
        .enumerate()
        .map(|(i, (score, c))| OptionView {
            kind: decision_name(c).to_string(),
            target: target(c),
            score: *score,
            chosen: i == 0 && t.chosen.as_ref() == Some(c),
        })
        .collect()
}

fn focus(c: &Candidate) -> Focus<'_> {
    let mut f = Focus::default();
    match c {
        Candidate::GearCraft { code, .. } | Candidate::TaskCraft { code, .. } => f.item = Some(code),
        Candidate::GearGather { code, .. } | Candidate::TaskGather { code, .. } => f.resource = Some(code),
        Candidate::GearHunt { item, .. } => f.item = Some(item),
        Candidate::BuyItem { item, .. } => f.buy = Some(item),
        Candidate::Train { action, .. } | Candidate::RoleTrain { step: RoleTrainStep::Act(action), .. } => match action {
            TrainAction::Craft { item, .. } => f.item = Some(item),
            TrainAction::Gather { resource, .. } => f.resource = Some(resource),
        },
        Candidate::FulfillRequest { step, .. } => match step {
            FulfillStep::Gather { resource, .. } => f.resource = Some(resource),
            FulfillStep::Craft { item, .. } => f.item = Some(item),
            _ => {}
        },
        Candidate::Achieve { step } => match step {
            AchieveStep::Gather { resource, .. } => f.resource = Some(resource),
            AchieveStep::Craft { item, .. } => f.item = Some(item),
            AchieveStep::Buy { item, .. } => f.buy = Some(item),
            AchieveStep::Fight { monster, .. } => f.monster = Some(monster),
            _ => {}
        },
        _ => {}
    }
    f
}

fn node(depth: u32, kind: &str, label: impl Into<String>) -> ChainNode {
    ChainNode { depth, kind: kind.to_string(), label: label.into(), ..Default::default() }
}

struct Walk<'a, 'b> {
    s: &'a WorldState<'a>,
    hunts: HuntTable,
    focus: Focus<'b>,
    out: Vec<ChainNode>,
}

impl Walk<'_, '_> {
    fn owned(&self, item: &str) -> i32 {
        let inventory: i32 = self.s.inventory.iter().filter(|x| x.code == item).map(|x| x.quantity).sum();
        inventory + self.s.bank_all.iter().filter(|x| x.code == item).map(|x| x.quantity).sum::<i32>()
    }

    // Os ingredientes de `crafts` receitas de `item`, em pré-ordem. Conta o estoque como ele é
    // (um ingrediente usado em dois ramos aparece nos dois): é um desenho, não o resolvedor.
    // PERF: uma passada pela árvore de receitas (dezenas de nós no pior caso, cada um varre os
    // recursos); só com a telemetria ligada.
    fn ingredients(&mut self, item: &str, need: i32, depth: u32) {
        let k = self.s.knowledge;
        let Some(recipe) = k.recipe(item) else { return };
        if depth as usize > MAX_DEPTH || recipe.quantity <= 0 {
            return;
        }
        let crafts = (need.max(0) + recipe.quantity - 1) / recipe.quantity;
        for ing in &recipe.items {
            let want = ing.quantity * crafts;
            let have = self.owned(&ing.code);
            let craftable = k.recipe(&ing.code).is_some();
            let resource = k.resources().filter(|r| r.drops.iter().any(|d| d.code == ing.code))
                .map(|r| r.code.as_str()).min();
            let hunt = self.hunts.get(&ing.code).map(|h| h.monster.as_str());
            // O recurso que a ação usa vence o primeiro em ordem alfabética (gemas saem de vários).
            let worked = self.focus.resource.filter(|f| {
                k.resources().any(|r| r.code == *f && r.drops.iter().any(|d| d.code == ing.code))
            });
            let resource = worked.or(resource);
            let buying = self.focus.buy == Some(ing.code.as_str());
            let (kind, label) = match (craftable, resource, hunt) {
                _ if buying => ("buy", ing.code.clone()),
                (true, _, _) => ("item", ing.code.clone()),
                (false, Some(r), _) => ("gather", format!("{} ({r})", ing.code)),
                (false, None, Some(m)) => ("hunt", format!("{} ({m})", ing.code)),
                (false, None, None) => ("missing", ing.code.clone()),
            };
            let active = buying
                || self.focus.item == Some(ing.code.as_str())
                || (kind == "gather" && worked.is_some())
                || (kind == "hunt" && self.focus.monster.is_some() && self.focus.monster == hunt);
            self.out.push(ChainNode { have: Some(have), need: Some(want), active, ..node(depth, kind, label) });
            if craftable && !buying && have < want {
                self.ingredients(&ing.code, want - have, depth + 1);
            }
        }
    }

    // Conquista de craft/reciclagem: conta CRAFTS, então o produto em estoque não é progresso —
    // o nó mostra só quanto falta.
    fn goal_crafts(&mut self, depth: u32, item: &str, remaining: i32) {
        let active = self.focus.item == Some(item) || self.focus.buy == Some(item);
        self.out.push(ChainNode { need: Some(remaining), active, ..node(depth, "item", item) });
        self.ingredients(item, remaining, depth + 1);
    }

    // Um item-objetivo e a cadeia dele.
    fn goal_item(&mut self, depth: u32, kind: &str, item: &str, qty: i32) {
        let have = self.owned(item);
        let active = self.focus.item == Some(item) || self.focus.buy == Some(item);
        self.out.push(ChainNode { have: Some(have), need: Some(qty), active, ..node(depth, kind, item) });
        self.ingredients(item, (qty - have).max(1), depth + 1);
    }
}

/// A cadeia que a ação escolhida serve, de cima para baixo. Vazia quando não há cadeia a desenhar
/// (descansar, depositar, vender...).
// PERF: refaz a tabela de caça e a meta de gear (simulações) que `decide` já calculou, mesmo para
// ações sem cadeia; passar o cache do tick evitaria. Irrelevante sob o cooldown.
pub fn chain(s: &WorldState, chosen: &Candidate) -> Vec<ChainNode> {
    let mut walk = Walk { s, hunts: hunts_for(s), focus: focus(chosen), out: Vec::new() };
    match chosen {
        Candidate::Achieve { step } => achievement(&mut walk, step),
        Candidate::GearCraft { .. } | Candidate::GearGather { .. } | Candidate::GearHunt { .. }
        | Candidate::GearWithdraw { .. } | Candidate::GearStage { .. } | Candidate::BuyItem { .. }
        | Candidate::Train { .. } => {
            if let Some(goal) = current_gear_goal(s) {
                walk.goal_item(0, "gear", &goal.item, 1);
                if let Candidate::Train { skill, .. } = chosen {
                    walk.out.push(ChainNode { active: true, ..node(1, "train", skill.clone()) });
                }
            }
        }
        Candidate::TaskGather { .. } | Candidate::TaskCraft { .. } | Candidate::TradeTask { .. }
        | Candidate::CompleteTask { .. } | Candidate::CancelTask { .. } => task(&mut walk, 0),
        Candidate::Fight { code, .. } if s.task.is_some_and(|t| t.code == code && !t.is_done()) => task(&mut walk, 0),
        Candidate::RoleTrain { skill, .. } => walk.out.push(ChainNode { active: true, ..node(0, "role", skill.clone()) }),
        Candidate::FulfillRequest { item, qty, .. } => walk.goal_item(0, "request", item, *qty),
        _ => {}
    }
    walk.out
}

fn task(walk: &mut Walk, depth: u32) {
    let Some(t) = walk.s.task else { return };
    walk.out.push(ChainNode { have: Some(t.progress), need: Some(t.total), active: true, ..node(depth, "task", t.code) });
    walk.ingredients(t.code, (t.total - t.progress).max(0), depth + 1);
}

fn achievement(walk: &mut Walk, step: &AchieveStep) {
    let s = walk.s;
    let Some(gv) = s.achievement else { return };
    let goal = gv.goal;
    let kind = if gv.pinned { "pinned" } else { "achievement" };
    walk.out.push(ChainNode { rate: Some(goal.value), ..node(0, kind, goal.achievement.clone()) });
    if let Some(p) = &goal.prerequisite {
        let (kind, label) = match p {
            Prereq::LevelCharacter { level, .. } => ("prereq_level", level.to_string()),
            Prereq::TrainSkill { skill, level, .. } => ("prereq_skill", format!("{skill} {level}")),
            Prereq::GetGear { monster, .. } => ("prereq_gear", monster.clone()),
        };
        walk.out.push(node(1, kind, label));
        if let Prereq::GetGear { monster, .. } = p
            && let Some(gear) = achievement_gear_goal(s, monster, &walk.hunts)
        {
            // Na caça o foco é o monstro: marca o ingrediente que ele dá.
            walk.goal_item(2, "gear", &gear.item, 1);
        } else if let AchieveStep::Train { skill, .. } = step {
            walk.out.push(ChainNode { active: true, ..node(2, "train", skill.clone()) });
        } else if let AchieveStep::Fight { monster, .. } = step {
            // Pré-requisito de nível (ou skill) servido por luta: mostra qual.
            walk.out.push(ChainNode { active: true, ..node(2, "fight", monster.clone()) });
        }
        return;
    }
    match &goal.kind {
        WorkKind::Craft { item } | WorkKind::Recycle { item } => walk.goal_crafts(1, item, gv.remaining.max(1)),
        WorkKind::Use { item } => walk.goal_item(1, "item", item, gv.remaining.max(1)),
        WorkKind::Kill { monster } | WorkKind::Drop { monster, .. } => {
            walk.out.push(ChainNode { active: true, ..node(1, "fight", monster.clone()) })
        }
        WorkKind::Gather { resource, .. } => walk.out.push(ChainNode { active: true, ..node(1, "gather", resource.clone()) }),
        WorkKind::NpcBuy { item, .. } => walk.out.push(ChainNode { active: true, ..node(1, "buy", item.clone()) }),
        WorkKind::NpcSell { item, .. } => walk.out.push(ChainNode { active: true, ..node(1, "sell", item.clone()) }),
        WorkKind::Tasks => task(walk, 1),
        WorkKind::LevelUp | WorkKind::Done | WorkKind::Unblock => {}
    }
}
