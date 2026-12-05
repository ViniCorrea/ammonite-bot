//! Conversões puras dos tipos do bot para os tipos do fio (`protocol`).
//!
//! Sem I/O nem estado. Todo `f64` que sai daqui é finito: o serde_json escreve NaN/∞ como
//! `null`, o que quebraria o contrato dos campos `number` na UI.

use std::collections::HashMap;

use protocol::{
    BankFlow, CharacterView, EquipView, GoalDecision, GoalSource, GoalView, GoalWhy, ObjectiveView,
    PlannerView, RankedView, RunnerUp, SkillView, StepInfo, StepKind,
};

use crate::brain::step::Step;
use crate::brain::utility::Candidate;
use crate::client::GameError;
use crate::gear::Slot;
use crate::models::{Character, Skills};
use crate::planner::cost::{Estimate, Prereq, WorkKind};
use crate::planner::rank::{Choice, Decision, Goal, Ranked, RankedObjective};

// NaN/∞ → 0.0 (campos obrigatórios do fio).
fn finite(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn non_negative(v: i32) -> u32 {
    u32::try_from(v).unwrap_or(0)
}

fn saturate(v: usize) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// Só o que vem do jogo; role, cooldown, supervisor, goal e step são de outros produtores.
// PERF: aloca ~8 Strings de skill + as de equipamento a cada tick. Os nomes são estáticos e
// poderiam ser `Cow<'static, str>` no protocolo, mas é irrelevante frente ao cooldown.
pub(crate) fn character_view(c: &Character) -> CharacterView {
    let skills = c.skills();
    // PERF: `loadout()` clona os 16 códigos; ler os campos *_slot direto evitaria as cópias,
    // ao custo de repetir aqui o mapa slot → campo.
    let loadout = c.loadout();
    CharacterView {
        name: c.name.clone(),
        loaded: true,
        level: c.level,
        hp: c.hp,
        max_hp: c.max_hp,
        x: c.x,
        y: c.y,
        gold: c.gold,
        inventory_used: i32::try_from(c.inv_count()).unwrap_or(i32::MAX),
        inventory_max: c.inventory_max_items,
        skills: Skills::KNOWN
            .iter()
            .map(|name| SkillView { name: name.to_string(), level: skills.level(name) })
            .collect(),
        equipment: Slot::ALL
            .iter()
            .filter(|slot| !loadout.get(**slot).is_empty())
            .map(|slot| EquipView { slot: slot.api_name().to_string(), code: loadout.get(*slot).to_string() })
            .collect(),
        // PERF: duas Strings por vista; o mesmo custo desprezível das de cima.
        skin: c.skin.clone(),
        layer: if c.layer.is_empty() { "overworld".to_string() } else { c.layer.clone() },
        ..Default::default()
    }
}

pub(crate) fn step_info(tick: usize, candidate: &Candidate, step: &Step) -> StepInfo {
    let (kind, label) = step_kind_label(step);
    let (item, flow) = step_scene(step);
    StepInfo { tick: saturate(tick), kind, label, decision: decision_name(candidate).to_string(), item, flow }
}

// Passo da luta de prova: não vem de um `Candidate` da L1.
pub(crate) fn proof_step_info(tick: usize, what: &str, step: &Step) -> StepInfo {
    let (kind, label) = step_kind_label(step);
    let (item, flow) = step_scene(step);
    StepInfo { tick: saturate(tick), kind, label, decision: what.to_string(), item, flow }
}

// "6× copper_ore, 2× egg".
// PERF: uma String por item e outra no `join`; `write!` num buffer único alocaria uma vez só.
fn item_list(items: &[(String, i32)]) -> String {
    items.iter().map(|(code, qty)| format!("{qty}× {code}")).collect::<Vec<_>>().join(", ")
}

// O que a cena do cartão precisa além do tipo: o item e o sentido no banco.
// Sem braço `_`, pelo mesmo motivo de `step_kind_label`.
// PERF: clona um código por passo; `&str` exigiria tempo de vida no protocolo.
fn step_scene(step: &Step) -> (Option<String>, Option<BankFlow>) {
    match step {
        Step::Craft { code }
        | Step::Equip { code, .. }
        | Step::Use { code, .. }
        | Step::Recycle { code, .. }
        | Step::TradeTask { code, .. }
        | Step::NpcBuy { code, .. }
        | Step::NpcSell { code, .. }
        | Step::GeCreateSell { code, .. } => (Some(code.clone()), None),
        Step::Withdraw { items } => (items.first().map(|(c, _)| c.clone()), Some(BankFlow::Withdraw)),
        Step::WithdrawGold { .. } => (None, Some(BankFlow::Withdraw)),
        // `keep` é o que FICA na mochila: não é o item depositado.
        Step::Deposit | Step::DepositExcept { .. } => (None, Some(BankFlow::Deposit)),
        Step::Move { .. }
        | Step::Gather
        | Step::Rest
        | Step::Fight
        | Step::Unequip { .. }
        | Step::AcceptTask
        | Step::CancelTask
        | Step::CompleteTask
        | Step::GeBuy { .. }
        | Step::GeCancel { .. } => (None, None),
    }
}

// Sem braço `_`: um Step novo obriga a decidir tipo e frase aqui.
// PERF: uma alocação por passo, mesmo nas frases fixas (`Cow<'static, str>` evitaria).
fn step_kind_label(step: &Step) -> (StepKind, String) {
    use StepKind as K;
    match step {
        Step::Move { x, y } => (K::Move, format!("Move to ({x}, {y})")),
        Step::Gather => (K::Gather, "Gather".into()),
        Step::Rest => (K::Rest, "Rest".into()),
        Step::Deposit => (K::Bank, "Deposit all".into()),
        Step::DepositExcept { keep } if keep.is_empty() => (K::Bank, "Deposit all".into()),
        Step::DepositExcept { keep } => (K::Bank, format!("Deposit all but {}", item_list(keep))),
        Step::Fight => (K::Fight, "Fight".into()),
        Step::Craft { code } => (K::Craft, format!("Craft {code}")),
        Step::Withdraw { items } => (K::Bank, format!("Withdraw {}", item_list(items))),
        Step::Equip { code, slot, quantity } if *quantity > 1 => {
            (K::Equip, format!("Equip {quantity}× {code} ({slot})"))
        }
        Step::Equip { code, slot, .. } => (K::Equip, format!("Equip {code} ({slot})")),
        Step::Unequip { slot, .. } => (K::Equip, format!("Unequip {slot}")),
        Step::AcceptTask => (K::Task, "Accept task".into()),
        Step::TradeTask { code, quantity } => (K::Task, format!("Trade {quantity}× {code}")),
        Step::CancelTask => (K::Task, "Cancel task".into()),
        Step::CompleteTask => (K::Task, "Complete task".into()),
        Step::GeBuy { id, quantity } => (K::Market, format!("Buy {quantity}× from GE order {id}")),
        Step::GeCreateSell { code, quantity, price } => {
            (K::Market, format!("Sell {quantity}× {code} on GE at {price}"))
        }
        Step::GeCancel { id } => (K::Market, format!("Cancel GE order {id}")),
        Step::NpcBuy { code, quantity } => (K::Market, format!("Buy {quantity}× {code} from NPC")),
        Step::NpcSell { code, quantity } => (K::Market, format!("Sell {quantity}× {code} to NPC")),
        Step::WithdrawGold { quantity } => (K::Bank, format!("Withdraw {quantity} gold")),
        Step::Use { code, quantity } => (K::Rest, format!("Use {quantity}× {code}")),
        Step::Recycle { code, quantity } => (K::Craft, format!("Recycle {quantity}× {code}")),
    }
}

// Nome da variante. Um `match` explícito em vez de cortar o `Debug`, que formataria (e
// alocaria) a variante inteira com os dados.
// PERF: devolve &'static str; só o chamador aloca.
pub(crate) fn decision_name(candidate: &Candidate) -> &'static str {
    match candidate {
        Candidate::Gather { .. } => "Gather",
        Candidate::Rest => "Rest",
        Candidate::FoodRestock { .. } => "FoodRestock",
        Candidate::Deposit => "Deposit",
        Candidate::Fight { .. } => "Fight",
        Candidate::Craft { .. } => "Craft",
        Candidate::Withdraw { .. } => "Withdraw",
        Candidate::AcceptTask { .. } => "AcceptTask",
        Candidate::CompleteTask { .. } => "CompleteTask",
        Candidate::EquipLoadout { .. } => "EquipLoadout",
        Candidate::TaskGather { .. } => "TaskGather",
        Candidate::TaskCraft { .. } => "TaskCraft",
        Candidate::TradeTask { .. } => "TradeTask",
        Candidate::CancelTask { .. } => "CancelTask",
        Candidate::GearCraft { .. } => "GearCraft",
        Candidate::GearGather { .. } => "GearGather",
        Candidate::GearHunt { .. } => "GearHunt",
        Candidate::GearWithdraw { .. } => "GearWithdraw",
        Candidate::Train { .. } => "Train",
        Candidate::GearStage { .. } => "GearStage",
        Candidate::BuyItem { .. } => "BuyItem",
        Candidate::SellSurplus { .. } => "SellSurplus",
        Candidate::CancelStaleOrder { .. } => "CancelStaleOrder",
        Candidate::RoleTrain { .. } => "RoleTrain",
        Candidate::FulfillRequest { .. } => "FulfillRequest",
        Candidate::Achieve { .. } => "Achieve",
    }
}

/// Código da API por trás do erro; `None` para falhas que não vêm do envelope de erro.
// Inverso de `client::error::map_error_code`.
// PERF: teste de discriminante; zero alocação.
pub(crate) fn error_code(e: &GameError) -> Option<u32> {
    match e {
        GameError::Network(_) | GameError::Parse(_) | GameError::CharacterMissingFromFight { .. } => None,
        GameError::OnCooldown { .. } => Some(499),
        GameError::CharacterNotFound => Some(498),
        GameError::AlreadyAtDestination => Some(490),
        GameError::InventoryFull => Some(497),
        GameError::RateLimited { .. } => Some(429),
        GameError::SkillLevelTooLow { .. } => Some(493),
        GameError::MissingItems { .. } => Some(478),
        GameError::BankFull { .. } => Some(462),
        GameError::NotOnTile { .. } => Some(598),
        GameError::InsufficientGold { .. } => Some(492),
        GameError::InsufficientBankGold { .. } => Some(460),
        GameError::BankTransactionInProgress { .. } => Some(461),
        GameError::NpcItemUnavailable { .. } => Some(441),
        GameError::GeOrderLimit { .. } => Some(433),
        GameError::GeNotEnoughInOrder { .. } => Some(434),
        GameError::GeSelfTrade { .. } => Some(435),
        GameError::GeOrderBusy { .. } => Some(436),
        GameError::GeItemNotTradeable { .. } => Some(437),
        GameError::GeNotOrderOwner { .. } => Some(438),
        GameError::Api { code, .. } => u32::try_from(*code).ok(),
    }
}

fn work_label(kind: &WorkKind) -> String {
    match kind {
        WorkKind::Kill { monster } => format!("Kill {monster}"),
        WorkKind::Drop { item, monster } => format!("Farm {item} from {monster}"),
        WorkKind::Gather { item, resource } => format!("Gather {item} at {resource}"),
        WorkKind::Craft { item } => format!("Craft {item}"),
        WorkKind::Tasks => "Do tasks".into(),
        WorkKind::LevelUp => "Level up".into(),
        WorkKind::NpcBuy { item, npc } => format!("Buy {item} from {npc}"),
        WorkKind::NpcSell { item, npc } => format!("Sell {item} to {npc}"),
        WorkKind::Use { item } => format!("Use {item}"),
        WorkKind::Recycle { item } => format!("Craft and recycle {item}"),
        WorkKind::Done => "Done".into(),
        WorkKind::Unblock => "Unblock".into(),
    }
}

fn prerequisite_label(p: &Prereq) -> String {
    match p {
        Prereq::LevelCharacter { name, level } => format!("{name} to level {level}"),
        Prereq::TrainSkill { name, skill, level } => format!("{name} {skill} to level {level}"),
        Prereq::GetGear { name, monster } => format!("Gear for {name} against {monster}"),
    }
}

fn prereq_char(p: &Prereq) -> &str {
    match p {
        Prereq::LevelCharacter { name, .. }
        | Prereq::TrainSkill { name, .. }
        | Prereq::GetGear { name, .. } => name,
    }
}

fn goal_why(choice: &Choice) -> GoalWhy {
    GoalWhy {
        points_per_hour: finite(choice.value),
        runner_up: choice.runner_up.as_ref().map(|(code, value)| RunnerUp {
            achievement: code.clone(),
            points_per_hour: finite(*value),
        }),
        decision: match choice.decision {
            Decision::Best => GoalDecision::Best,
            Decision::Kept => GoalDecision::Kept,
            Decision::Switched => GoalDecision::Switched,
            Decision::SlotsTaken => GoalDecision::SlotsTaken,
            Decision::Pinned => GoalDecision::Pinned,
        },
        sharers: saturate(choice.sharers),
    }
}

/// Sem estimativa finita, `eta_seconds` vai `None` (0 diria "pronto agora").
pub(crate) fn goal_view(
    g: &Goal,
    choice: Option<&Choice>,
    remaining: i32,
    total: i32,
    points: u32,
    eta_seconds: f64,
) -> GoalView {
    let source = if matches!(choice.map(|c| c.decision), Some(Decision::Pinned)) {
        GoalSource::Pinned
    } else {
        GoalSource::Auto
    };
    GoalView {
        achievement: g.achievement.clone(),
        objective: saturate(g.objective),
        work: work_label(&g.kind),
        prerequisite: g.prerequisite.as_ref().map(prerequisite_label),
        points,
        // `max(0)` no teto: `clamp` entra em pânico se max < min.
        done: total.saturating_sub(remaining).clamp(0, total.max(0)),
        total,
        eta_seconds: Some(eta_seconds).filter(|s| s.is_finite()),
        why: choice.map(goal_why),
        source,
    }
}

pub(crate) fn planner_view(
    ranked: &[Ranked],
    goals: &HashMap<String, Goal>,
    pins: &HashMap<String, (String, usize)>,
    plan_ms: u32,
    generation: u64,
    next_refresh_tick: u64,
) -> PlannerView {
    let ranked: Vec<RankedView> = ranked.iter().map(|r| ranked_view(r, goals, pins)).collect();
    // Uma parcela por conquista com alguém (não por personagem). As parcelas já vêm finitas de
    // `ranked_view`; o `finite` cobre o estouro da soma.
    let planned: f64 = ranked.iter().filter(|r| !r.assigned_to.is_empty()).map(|r| r.points_per_hour).sum();
    PlannerView {
        planned_points_per_hour: finite(planned),
        // Histórico entre planos: quem preenche é `Telemetry::planner`.
        trend: Vec::new(),
        ranked,
        plan_ms,
        generation: generation as f64,
        next_refresh_tick: next_refresh_tick as f64,
    }
}

fn objective_view(o: &RankedObjective) -> ObjectiveView {
    let (work, prerequisite, eta_seconds, executors, blocked) = match &o.estimate {
        Estimate::Work { seconds, executors, kind } => (
            work_label(kind),
            None,
            Some(*seconds).filter(|s| s.is_finite()),
            executors.clone(),
            None,
        ),
        Estimate::Blocked { reason, prerequisite, prerequisite_seconds, locked_seconds } => (
            String::new(),
            prerequisite.as_ref().map(prerequisite_label),
            prerequisite_seconds.zip(*locked_seconds).map(|(a, b)| a + b).filter(|s| s.is_finite()),
            prerequisite.as_ref().map(|p| vec![prereq_char(p).to_string()]).unwrap_or_default(),
            Some(format!("{reason:?}")),
        ),
    };
    ObjectiveView {
        index: saturate(o.index),
        remaining: o.remaining,
        total: o.total,
        work,
        prerequisite,
        eta_seconds,
        executors,
        blocked,
    }
}

fn ranked_view(r: &Ranked, goals: &HashMap<String, Goal>, pins: &HashMap<String, (String, usize)>) -> RankedView {
    // PERF: varre todas as metas e fixações para cada conquista, O(conquistas × personagens) ≈ 91 × 5.
    // Um índice conquista → nomes evitaria, mas só roda a cada replanejamento.
    let mut assigned_to: Vec<String> = goals
        .iter()
        .filter(|(_, g)| g.achievement == r.code)
        .map(|(name, _)| name.clone())
        .collect();
    // Ordem do HashMap é aleatória; ordenar evita eventos de "mudança" sem mudança.
    assigned_to.sort_unstable();
    let mut pinned_by: Vec<String> = pins
        .iter()
        .filter(|(_, (ach, _))| *ach == r.code)
        .map(|(name, _)| name.clone())
        .collect();
    pinned_by.sort_unstable();
    RankedView {
        code: r.code.clone(),
        points: non_negative(r.points),
        points_per_hour: finite(r.points_per_hour),
        eta_seconds: Some(r.seconds).filter(|s| s.is_finite()),
        assigned_to,
        pinned_by,
        blocked: r.blocked.map(|reason| format!("{reason:?}")),
        objectives: r.objectives.iter().map(objective_view).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::map_error_code;
    use crate::models::InventorySlot;
    use crate::planner::cost::{BlockReason, Estimate, Prereq, WorkKind};
    use crate::planner::rank::{Decision, RankedObjective};

    fn goal(achievement: &str) -> Goal {
        Goal {
            achievement: achievement.into(),
            objective: 1,
            kind: WorkKind::Kill { monster: "chicken".into() },
            prerequisite: None,
            value: 2.0,
            since: 0,
        }
    }

    fn ranked(code: &str, seconds: f64, blocked: Option<BlockReason>) -> Ranked {
        Ranked {
            code: code.into(),
            points: 5,
            value: 5.0,
            seconds,
            points_per_hour: 2.5,
            priced_points_per_hour: 2.5,
            objectives: vec![RankedObjective {
                index: 1,
                estimate: Estimate::Work { seconds: 1.0, executors: vec![], kind: WorkKind::Tasks },
                remaining: 7,
                total: 10,
            }],
            blocked,
        }
    }

    #[test]
    fn character_view_counts_inventory_and_lists_worn_equipment() {
        let c = Character {
            name: "Ana".into(), level: 4, hp: 80, max_hp: 120, x: 2, y: -1, gold: 33,
            inventory: vec![
                InventorySlot { slot: 1, code: "copper_ore".into(), quantity: 6 },
                InventorySlot { slot: 2, code: "".into(), quantity: 0 },
                InventorySlot { slot: 3, code: "egg".into(), quantity: 2 },
            ],
            inventory_max_items: 100,
            mining_level: 7,
            weapon_slot: "copper_dagger".into(),
            utility1_slot: "small_health_potion".into(),
            ..Default::default()
        };
        let v = character_view(&c);
        assert_eq!((v.name.as_str(), v.level, v.hp, v.max_hp, v.x, v.y, v.gold), ("Ana", 4, 80, 120, 2, -1, 33));
        assert!(v.loaded);
        assert_eq!((v.inventory_used, v.inventory_max), (8, 100));
        assert_eq!(v.skills.len(), 8);
        assert_eq!(v.skills[0], SkillView { name: "mining".into(), level: 7 });
        assert_eq!(v.equipment, vec![
            EquipView { slot: "weapon".into(), code: "copper_dagger".into() },
            EquipView { slot: "utility1".into(), code: "small_health_potion".into() },
        ]);
        assert_eq!((v.role.as_str(), v.cooldown, v.goal, v.step), ("", None, None, None));
        assert_eq!(v.supervisor, Default::default());
    }

    #[test]
    fn step_info_carries_item_and_bank_flow() {
        let of = |s: Step| { let i = step_info(1, &Candidate::Rest, &s); (i.item, i.flow) };
        let some = |c: &str| Some(c.to_string());
        let (dep, wit) = (Some(BankFlow::Deposit), Some(BankFlow::Withdraw));
        assert_eq!(of(Step::Craft { code: "copper_bar".into() }), (some("copper_bar"), None));
        assert_eq!(of(Step::Withdraw { items: vec![("copper_ore".into(), 6), ("egg".into(), 1)] }), (some("copper_ore"), wit));
        assert_eq!(of(Step::WithdrawGold { quantity: 5 }), (None, wit));
        assert_eq!(of(Step::Deposit), (None, dep));
        assert_eq!(of(Step::DepositExcept { keep: vec![("egg".into(), 1)] }), (None, dep));
        assert_eq!(of(Step::Equip { code: "copper_dagger".into(), slot: "weapon".into(), quantity: 1 }), (some("copper_dagger"), None));
        assert_eq!(of(Step::Use { code: "apple".into(), quantity: 2 }), (some("apple"), None));
        assert_eq!(of(Step::Recycle { code: "copper_dagger".into(), quantity: 1 }), (some("copper_dagger"), None));
        assert_eq!(of(Step::TradeTask { code: "egg".into(), quantity: 1 }), (some("egg"), None));
        assert_eq!(of(Step::NpcBuy { code: "egg".into(), quantity: 1 }), (some("egg"), None));
        assert_eq!(of(Step::NpcSell { code: "egg".into(), quantity: 1 }), (some("egg"), None));
        assert_eq!(of(Step::GeCreateSell { code: "egg".into(), quantity: 1, price: 2 }), (some("egg"), None));
        assert_eq!(of(Step::GeBuy { id: "x".into(), quantity: 1 }), (None, None));
        assert_eq!(of(Step::Unequip { slot: "weapon".into(), quantity: 1 }), (None, None));
        assert_eq!(of(Step::Fight), (None, None));
        let proof = proof_step_info(1, "prova", &Step::Craft { code: "copper_bar".into() });
        assert_eq!(proof.item, some("copper_bar"));
    }

    #[test]
    fn character_view_carries_skin_and_layer() {
        let c = Character { skin: "men1".into(), layer: "underground".into(), ..Default::default() };
        let v = character_view(&c);
        assert_eq!((v.skin.as_str(), v.layer.as_str(), v.tile), ("men1", "underground", None));
        assert_eq!(character_view(&Character::default()).layer, "overworld");
    }

    #[test]
    fn step_info_maps_kind_label_and_decision() {
        let s = step_info(9, &Candidate::Deposit, &Step::Move { x: 4, y: 1 });
        assert_eq!(s, StepInfo { tick: 9, kind: StepKind::Move, label: "Move to (4, 1)".into(), decision: "Deposit".into(), item: None, flow: None });

        let s = step_info(1, &Candidate::Rest, &Step::Craft { code: "copper_bar".into() });
        assert_eq!((s.kind, s.label.as_str(), s.decision.as_str()), (StepKind::Craft, "Craft copper_bar", "Rest"));
        let s = step_info(1, &Candidate::Rest, &Step::Withdraw { items: vec![("copper_ore".into(), 6)] });
        assert_eq!((s.kind, s.label.as_str()), (StepKind::Bank, "Withdraw 6× copper_ore"));
        let s = step_info(1, &Candidate::Rest, &Step::Use { code: "apple".into(), quantity: 2 });
        assert_eq!((s.kind, s.label.as_str()), (StepKind::Rest, "Use 2× apple"));
        let s = step_info(1, &Candidate::Rest, &Step::NpcSell { code: "egg".into(), quantity: 3 });
        assert_eq!((s.kind, s.label.as_str()), (StepKind::Market, "Sell 3× egg to NPC"));
    }

    #[test]
    fn goal_view_clamps_done() {
        let g = goal("hunter");
        assert_eq!(goal_view(&g, None, 70, 50, 5, 10.0).done, 0);
        assert_eq!(goal_view(&g, None, -5, 50, 5, 10.0).done, 50);
        let v = goal_view(&g, None, 20, 50, 5, 10.0);
        assert_eq!((v.achievement.as_str(), v.objective, v.points, v.done, v.total), ("hunter", 1, 5, 30, 50));
        assert_eq!((v.work.as_str(), v.prerequisite, v.eta_seconds, v.why), ("Kill chicken", None, Some(10.0), None));
    }

    #[test]
    fn goal_view_explains_choice_and_prerequisite() {
        let mut g = goal("hunter");
        g.kind = WorkKind::Unblock;
        g.prerequisite = Some(Prereq::LevelCharacter { name: "Ana".into(), level: 15 });
        let choice = Choice { value: 2.0, runner_up: Some(("miner".into(), 1.5)), decision: Decision::Kept, sharers: 2 };
        let v = goal_view(&g, Some(&choice), 1, 2, 5, 10.0);
        assert_eq!(v.prerequisite.as_deref(), Some("Ana to level 15"));
        assert_eq!(v.why, Some(GoalWhy {
            points_per_hour: 2.0,
            runner_up: Some(RunnerUp { achievement: "miner".into(), points_per_hour: 1.5 }),
            decision: GoalDecision::Kept,
            sharers: 2,
        }));
        assert_eq!(v.source, GoalSource::Auto);

        let pinned_choice = Choice { value: 2.0, runner_up: None, decision: Decision::Pinned, sharers: 1 };
        let vp = goal_view(&g, Some(&pinned_choice), 1, 2, 5, 10.0);
        assert_eq!(vp.source, GoalSource::Pinned);
        assert_eq!(vp.why.unwrap().decision, GoalDecision::Pinned);
    }

    #[test]
    fn non_finite_numbers_never_reach_the_wire() {
        for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            let choice = Choice { value: bad, runner_up: Some(("miner".into(), bad)), decision: Decision::Best, sharers: 1 };
            let v = goal_view(&goal("hunter"), Some(&choice), 1, 2, 5, bad);
            assert_eq!(v.eta_seconds, None, "sem estimativa finita não há ETA");
            let why = v.why.unwrap();
            assert_eq!(why.points_per_hour, 0.0);
            assert_eq!(why.runner_up.unwrap().points_per_hour, 0.0);

            let mut r = ranked("a", bad, None);
            r.points_per_hour = bad;
            let p = planner_view(&[r], &HashMap::new(), &HashMap::new(), 1, 1, 1);
            assert_eq!((p.ranked[0].eta_seconds, p.ranked[0].points_per_hour), (None, 0.0));
        }
    }

    #[test]
    fn planner_view_hides_infinite_eta_and_lists_assignees() {
        let goals: HashMap<String, Goal> =
            [("Bia", "a"), ("Ana", "a"), ("Caio", "other")].map(|(n, a)| (n.to_string(), goal(a))).into();
        let list = [ranked("a", 120.0, None), ranked("b", f64::INFINITY, Some(BlockReason::NoSource))];
        let p = planner_view(&list, &goals, &HashMap::new(), 12, 3, 150);
        assert_eq!((p.plan_ms, p.generation, p.next_refresh_tick), (12, 3.0, 150.0));
        let a = &p.ranked[0];
        assert_eq!((a.code.as_str(), a.points, a.points_per_hour, a.eta_seconds), ("a", 5, 2.5, Some(120.0)));
        assert_eq!(a.assigned_to, vec!["Ana".to_string(), "Bia".to_string()]);
        assert!(a.pinned_by.is_empty());
        assert_eq!(
            (a.blocked.as_deref(), a.objectives.clone()),
            (
                None,
                vec![ObjectiveView {
                    index: 1,
                    remaining: 7,
                    total: 10,
                    work: "Do tasks".into(),
                    prerequisite: None,
                    eta_seconds: Some(1.0),
                    executors: vec![],
                    blocked: None,
                }]
            )
        );
        let b = &p.ranked[1];
        assert_eq!((b.eta_seconds, b.blocked.as_deref()), (None, Some("NoSource")));
        assert!(b.assigned_to.is_empty());
    }

    #[test]
    fn planned_points_per_hour_counts_each_assigned_achievement_once() {
        let goals: HashMap<String, Goal> =
            [("Ana", "a"), ("Bia", "a"), ("Caio", "c")].map(|(n, g)| (n.to_string(), goal(g))).into();
        let mut list = [ranked("a", 1.0, None), ranked("b", 1.0, None), ranked("c", 1.0, None)];
        (list[0].points_per_hour, list[1].points_per_hour, list[2].points_per_hour) = (2.5, 100.0, 4.0);
        let p = planner_view(&list, &goals, &HashMap::new(), 1, 1, 1);
        assert_eq!(p.planned_points_per_hour, 6.5);
        assert!(p.trend.is_empty(), "a tendência é da telemetria");

        list[2].points_per_hour = f64::INFINITY;
        assert_eq!(planner_view(&list, &goals, &HashMap::new(), 1, 1, 1).planned_points_per_hour, 2.5);
    }

    #[test]
    fn ranked_view_populates_enriched_objectives_and_pinned_by() {
        let work_obj = RankedObjective {
            index: 0,
            estimate: Estimate::Work {
                seconds: 420.0,
                executors: vec!["Ana".into(), "Bia".into()],
                kind: WorkKind::Kill { monster: "chicken".into() },
            },
            remaining: 12,
            total: 50,
        };
        let blocked_obj = RankedObjective {
            index: 1,
            estimate: Estimate::Blocked {
                reason: BlockReason::SkillTooLow,
                prerequisite: Some(Prereq::TrainSkill {
                    name: "Bia".into(),
                    skill: "mining".into(),
                    level: 15,
                }),
                prerequisite_seconds: Some(300.0),
                locked_seconds: Some(120.0),
            },
            remaining: 40,
            total: 100,
        };
        let inf_obj = RankedObjective {
            index: 2,
            estimate: Estimate::Work {
                seconds: f64::INFINITY,
                executors: vec!["Cid".into()],
                kind: WorkKind::Tasks,
            },
            remaining: 5,
            total: 5,
        };
        let blocked_no_prereq = RankedObjective {
            index: 3,
            estimate: Estimate::Blocked {
                reason: BlockReason::NoSource,
                prerequisite: None,
                prerequisite_seconds: Some(100.0),
                locked_seconds: None,
            },
            remaining: 3,
            total: 3,
        };
        let r = Ranked {
            code: "mixed".into(),
            points: 5,
            value: 5.0,
            seconds: 840.0,
            points_per_hour: 2.5,
            priced_points_per_hour: 2.5,
            objectives: vec![work_obj, blocked_obj, inf_obj, blocked_no_prereq],
            blocked: Some(BlockReason::SkillTooLow),
        };
        let pins: HashMap<String, (String, usize)> = [
            ("Cid".to_string(), ("mixed".to_string(), 0)),
            ("Ana".to_string(), ("mixed".to_string(), 1)),
            ("Eva".to_string(), ("other".to_string(), 0)),
        ]
        .into();

        let p = planner_view(&[r], &HashMap::new(), &pins, 5, 2, 100);
        let rv = &p.ranked[0];
        assert_eq!(rv.pinned_by, vec!["Ana".to_string(), "Cid".to_string()]);
        assert_eq!(rv.objectives.len(), 4);
        assert_eq!(
            rv.objectives[0],
            ObjectiveView {
                index: 0,
                remaining: 12,
                total: 50,
                work: "Kill chicken".into(),
                prerequisite: None,
                eta_seconds: Some(420.0),
                executors: vec!["Ana".into(), "Bia".into()],
                blocked: None,
            }
        );
        assert_eq!(
            rv.objectives[1],
            ObjectiveView {
                index: 1,
                remaining: 40,
                total: 100,
                work: String::new(),
                prerequisite: Some("Bia mining to level 15".into()),
                eta_seconds: Some(420.0),
                executors: vec!["Bia".into()],
                blocked: Some("SkillTooLow".into()),
            }
        );
        assert_eq!(rv.objectives[2].eta_seconds, None);
        assert_eq!(
            rv.objectives[3],
            ObjectiveView {
                index: 3,
                remaining: 3,
                total: 3,
                work: String::new(),
                prerequisite: None,
                eta_seconds: None,
                executors: vec![],
                blocked: Some("NoSource".into()),
            }
        );
    }

    #[test]
    fn cooldown_error_maps_to_499() {
        assert_eq!(error_code(&GameError::OnCooldown { message: "x".into() }), Some(499));
        assert_eq!(error_code(&GameError::CharacterMissingFromFight { name: "x".into() }), None);
        // Ida e volta: todo código mapeado pelo cliente volta ao mesmo número.
        for code in [404, 429, 433, 434, 435, 436, 437, 438, 441, 460, 461, 462, 478, 490, 492, 493, 497, 498, 499, 598] {
            assert_eq!(error_code(&map_error_code(code, String::new())), Some(code as u32), "{code}");
        }
    }

    #[test]
    fn character_without_cooldown_expiration_still_deserializes() {
        let json = r#"{"name":"Ana","level":1,"hp":1,"max_hp":1,"x":0,"y":0}"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.cooldown_expiration, "");
        let json = r#"{"name":"Ana","level":1,"hp":1,"max_hp":1,"x":0,"y":0,"cooldown_expiration":"2026-01-01T00:00:00Z"}"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.cooldown_expiration, "2026-01-01T00:00:00Z");
    }
}
