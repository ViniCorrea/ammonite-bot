use crate::brain::step::Step;
use crate::brain::profile::CharacterProfile;
use crate::models::{ActiveTask, CombatStats, InventorySlot, ItemStack, Skills, TaskKind, TASKS_COIN};
use crate::world::knowledge::Knowledge;
use crate::world::models::CraftInfo;

pub struct WorldState<'a> {
    pub hp: i32,
    pub max_hp: i32,
    pub level: i32,
    pub pos: (i32, i32),
    pub inv_count: u32,
    pub inv_max: u32,
    pub stats: CombatStats, // stats de combate (a L1 os passa ao estimador via best_fightable)
    pub knowledge: &'a Knowledge,
    pub inventory: &'a [InventorySlot],
    pub bank_items: &'a [ItemStack],
    pub task: Option<ActiveTask<'a>>, // task ativa do personagem (None = sem task)
    pub profile: &'a CharacterProfile, // especialidade: quais tipos de task aceitar
    pub equipped_weapon: &'a str,      // code da arma equipada ("" = nenhuma)
    pub skip_equip: &'a [String],      // equips que a API já recusou nesta sessão (não repetir)
    pub skills: Skills,                // níveis por skill (viabilidade de tasks de item)
}

// O objetivo escolhido pela L1. Gather carrega o recurso JÁ resolvido (code+tile).
// `code` é uma String DONA: best_gatherable devolve um clone dono, não há nada com
// vida 'a pra emprestar (um &str aqui daria E0515 — dangling ref pro clone local).
#[derive(Debug, PartialEq, Clone)]
pub enum Candidate {
    Gather { code: String, tile: (i32, i32) },
    Rest,
    Deposit,
    Fight { code: String, tile: (i32, i32) }, // String dona, como Gather
    Craft { code: String, tile: (i32, i32) },
    Withdraw { items: Vec<(String, i32)> },
    // Tasks Master: carregam o mestre JÁ resolvido (tipo + tile), como Gather/Craft.
    AcceptTask { kind: TaskKind, tile: (i32, i32) },
    CompleteTask { kind: TaskKind, tile: (i32, i32) },
    // Equipa uma arma do inventário melhor que a atual (sem deslocamento: equip é remoto).
    Equip { code: String },
    // Tasks de item (spec 2026-11-15-tasks-item): produzir, entregar e cancelar.
    // TaskGather/TaskCraft são Gather/Craft a serviço da task (score próprio).
    TaskGather { code: String, tile: (i32, i32) }, // code = RECURSO a coletar
    TaskCraft { code: String, tile: (i32, i32) },  // code = ITEM a fabricar
    TradeTask { code: String, quantity: i32, tile: (i32, i32) },
    CancelTask { tile: (i32, i32) },
}

impl Candidate {
    // Rest (5) > Deposit (4) > Craft/Withdraw (3) > Fight (2) > Gather (1).
    fn tiebreak_priority(&self) -> u8 {
        match self {
            Candidate::Rest => 5,
            Candidate::Deposit => 4,
            Candidate::CompleteTask { .. } => 4,
            Candidate::Equip { .. } => 4,
            Candidate::TradeTask { .. } => 4,
            Candidate::CancelTask { .. } => 4,
            Candidate::TaskCraft { .. } => 3,
            Candidate::TaskGather { .. } => 1,
            Candidate::AcceptTask { .. } => 4,
            Candidate::Craft { .. } => 3,
            Candidate::Withdraw { .. } => 3,
            Candidate::Fight { .. } => 2,
            Candidate::Gather { .. } => 1,
        }
    }
}

pub const GATHER_SCORE: f64 = 0.5;
pub const REST_HP: f64 = 0.35;
pub const DEPOSIT_FULL: f64 = 0.80;
pub const FIGHT_SCORE: f64 = 0.5;      // baseline, análogo a GATHER_SCORE (knob de tuning)
// Gate de segurança: nunca INICIAMOS luta abaixo desta fração de HP. Acima da margem
// do estimador (que já usa HP atual), é uma folga extra. Knob — histerese é follow-up.
pub const FIGHT_HP_FLOOR: f64 = 0.5;
// "Descansar para poder lutar": se há luta vencível a HP cheio mas o gate de HP a bloqueia
// agora, Rest vale isto — acima de Fight/Gather (0.5), abaixo de Craft/Withdraw (0.6) e de
// um Deposit urgente. Sem isso o bot coletava com 35–50% de HP até regenerar sozinho.
pub const REST_TO_FIGHT_SCORE: f64 = 0.55;
// Alvo de craft hardcoded desta fatia — sem seleção dinâmica de alvo (adiado).
pub const CRAFT_TARGET: &str = "copper_dagger";
pub const CRAFT_SCORE: f64 = 0.6;
pub const WITHDRAW_SCORE: f64 = 0.6;
// Tasks (spec 2026-11-15): entregar > aceitar > lutar-pela-task > luta/coleta comuns.
// Rest urgente e Deposit com inventário cheio continuam vencendo (scores até 1.0).
pub const COMPLETE_TASK_SCORE: f64 = 0.7;
// Equipar arma melhor: barato (3s) e melhora todo o combate seguinte → acima de Craft/Accept.
pub const EQUIP_SCORE: f64 = 0.65;
// Tasks de item: entregar > craftar > cancelar... Altos de propósito: o `deposit` varre o
// inventário inteiro e levaria os materiais da task embora. Rest crítico (até 1.0) ainda vence.
pub const TRADE_TASK_SCORE: f64 = 0.9;
pub const TASK_CRAFT_SCORE: f64 = 0.85;
pub const CANCEL_TASK_SCORE: f64 = 0.8;
pub const TASK_GATHER_SCORE: f64 = 0.58;
// Entrega parcial quando o inventário passa desta fração (libera espaço).
pub const TRADE_FULLNESS: f64 = 0.5;
pub const WEAPON_SLOT: &str = "weapon";
pub const ACCEPT_TASK_SCORE: f64 = 0.6;
pub const TASK_FIGHT_SCORE: f64 = 0.58;

pub fn ramp_below(x: f64, t: f64) -> f64 {
    0.5 + 0.5 * ((t - x) / t).clamp(-1.0, 1.0)
}

pub fn ramp_above(x: f64, t: f64) -> f64 {
    0.5 + 0.5 * ((x - t) / (1.0 - t)).clamp(-1.0, 1.0)
}

pub fn hp_frac(s: &WorldState) -> f64 {
    if s.max_hp <= 0 { 1.0 } else { s.hp as f64 / s.max_hp as f64 }
}

pub fn fullness(s: &WorldState) -> f64 {
    if s.inv_max == 0 { 0.0 } else { s.inv_count as f64 / s.inv_max as f64 }
}

// Pura: quanto falta de cada material da receita, dado o inventário atual.
// Só entram materiais com deficit > 0 (o que já basta não aparece na lista).
pub fn recipe_deficit(recipe: &CraftInfo, inventory: &[InventorySlot]) -> Vec<(String, i32)> {
    recipe.items.iter()
        .filter_map(|req| {
            let have = inventory.iter().find(|s| s.code == req.code).map_or(0, |s| s.quantity);
            let missing = req.quantity - have;
            (missing > 0).then(|| (req.code.clone(), missing))
        })
        .collect()
}

// Gera o pool de candidatos deste tick como um Iterator (sem alocar um Vec).
// Rest sempre; Deposit só se há banco; Gather só se há recurso coletável.
// Ordem Rest → Deposit → Gather: o desempate do decide depende dela.
// PERF: cada Candidate::Gather e Candidate::Fight move a String que best_gatherable/
// best_fightable já clonou — até 2 allocs pequenas por tick. Caminho I/O-bound pelo
// cooldown (project_cpu_budget_cooldown), então é irrelevante; um &str evitaria as
// allocs mas exigiria emprestar o code do Knowledge (mudança de assinatura, adiada).
// Helper de distância (mesma lógica de nearest_bank/best_gatherable em knowledge.rs).
fn nearest_tile(tiles: &[(i32, i32)], pos: (i32, i32)) -> Option<(i32, i32)> {
    tiles.iter().copied()
        .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64)
}

// Fight viável a HP cheio, mas bloqueado pelo estado atual (piso de HP ou margem do estimador).
// PERF: roda best_fightable 2x por tick; custo desprezível frente ao cooldown (ver ADR-0004).
fn fight_blocked_by_hp(s: &WorldState) -> bool {
    let full = CombatStats { hp: s.max_hp, ..s.stats };
    let task_monster = active_task_monster(s);
    let viable_when_full = s.knowledge.fight_target(&full, task_monster, s.pos).is_some();
    let viable_now = hp_frac(s) >= FIGHT_HP_FLOOR
        && s.knowledge.fight_target(&s.stats, task_monster, s.pos).is_some();
    viable_when_full && !viable_now && s.hp < s.max_hp
}

// Monstro da task ativa (tipo monsters, ainda não concluída), se houver.
fn active_task_monster<'a>(s: &WorldState<'a>) -> Option<&'a str> {
    s.task.filter(|t| t.kind == Some(TaskKind::Monsters) && !t.is_done()).map(|t| t.code)
}

fn qty_in(inventory: &[InventorySlot], code: &str) -> i32 {
    inventory.iter().filter(|s| s.code == code).map(|s| s.quantity).sum()
}

fn coins(s: &WorldState) -> i32 { qty_in(s.inventory, TASKS_COIN) }

// Task de ITEM ativa e ainda incompleta, se houver.
fn active_item_task<'a>(s: &WorldState<'a>) -> Option<ActiveTask<'a>> {
    s.task.filter(|t| t.kind == Some(TaskKind::Items) && !t.is_done())
}

// Candidatos que cumprem a task de item ativa: entregar / fabricar / coletar, ou cancelar se
// inviável (e só com coin). Reativo e de 1 nível, como o Craft existente; sem L2.
// PERF: algumas buscas O(recursos) por tick; cold path, cooldown domina (ADR-0004).
fn item_task_candidates(s: &WorldState) -> Vec<Candidate> {
    let Some(t) = active_item_task(s) else { return Vec::new() };
    let k = s.knowledge;
    let master = k.task_master_tile(TaskKind::Items, s.pos);
    if !k.item_task_feasible(t.code, &s.skills) {
        return match (coins(s) >= 1, master) {
            (true, Some(tile)) => vec![Candidate::CancelTask { tile }],
            _ => Vec::new(), // sem coin/mestre: não dá para cancelar; a L1 segue com o resto
        };
    }
    let mut out = Vec::new();
    let need = (t.total - t.progress).max(0);
    let have = qty_in(s.inventory, t.code);
    if have > 0 && (have >= need || fullness(s) >= TRADE_FULLNESS) {
        if let Some(tile) = master {
            out.push(Candidate::TradeTask { code: t.code.to_string(), quantity: have.min(need), tile });
        }
    }
    if have < need {
        match k.recipe(t.code) {
            Some(r) => {
                if r.items.iter().all(|i| qty_in(s.inventory, &i.code) >= i.quantity) {
                    if let Some(tile) = nearest_tile(k.workshop_tiles(&r.skill), s.pos) {
                        out.push(Candidate::TaskCraft { code: t.code.to_string(), tile });
                    }
                } else if let Some(missing) = r.items.iter().find(|i| qty_in(s.inventory, &i.code) < i.quantity) {
                    if let Some((code, tile)) = k.raw_source(&missing.code, &s.skills, s.pos) {
                        out.push(Candidate::TaskGather { code, tile });
                    }
                }
            }
            None => {
                if let Some((code, tile)) = k.raw_source(t.code, &s.skills, s.pos) {
                    out.push(Candidate::TaskGather { code, tile });
                }
            }
        }
    }
    out
}

// SEAM da opção C: hoje constante (menos um desempate pela ordem do perfil); no produto
// final vira custo/benefício (tempo esperado, recompensa, distância do mestre).
pub fn accept_task_score(kind: TaskKind, s: &WorldState) -> f64 {
    let idx = s.profile.task_kinds().iter().position(|k| *k == kind).unwrap_or(0);
    ACCEPT_TASK_SCORE - 0.001 * idx as f64
}

pub fn candidates(s: &WorldState) -> impl Iterator<Item = Candidate> {
    let rest = Some(Candidate::Rest);
    let deposit = s.knowledge.nearest_bank(s.pos).map(|_| Candidate::Deposit);
    let gather = s.knowledge.best_gatherable(s.level, s.pos)
        .map(|(code, tile)| Candidate::Gather { code, tile });
    // Fight só se HP acima do gate E há monstro vencível conhecido.
    let fight = if hp_frac(s) >= FIGHT_HP_FLOOR {
        s.knowledge.fight_target(&s.stats, active_task_monster(s), s.pos).map(|(code, tile)| Candidate::Fight { code, tile })
    } else {
        None
    };

    let recipe = s.knowledge.recipe(CRAFT_TARGET);
    let deficit = recipe.map(|r| recipe_deficit(r, s.inventory)).unwrap_or_default();

    let craft = recipe
        .filter(|r| r.level <= s.level && deficit.is_empty())
        .and_then(|r| nearest_tile(s.knowledge.workshop_tiles(&r.skill), s.pos))
        .map(|tile| Candidate::Craft { code: CRAFT_TARGET.to_string(), tile });

    let withdraw = (!deficit.is_empty()
        && deficit.iter().all(|(code, missing)| {
            s.bank_items.iter().find(|b| &b.code == code).map_or(0, |b| b.quantity) >= *missing
        })
        && s.knowledge.nearest_bank(s.pos).is_some())
        .then(|| Candidate::Withdraw { items: deficit.clone() });

    // Sem task ativa: um AcceptTask por tipo do perfil (executável e com mestre conhecido).
    let accepts: Vec<Candidate> = if s.task.is_none() {
        s.profile.task_kinds().iter().copied()
            // Item só com reserva de 1 coin (para poder cancelar uma task inviável); monsters sempre.
            .filter(|k| *k != TaskKind::Items || coins(s) >= 1)
            .filter_map(|k| s.knowledge.task_master_tile(k, s.pos).map(|tile| Candidate::AcceptTask { kind: k, tile }))
            .collect()
    } else { Vec::new() };
    // Task concluída de um tipo do perfil: entregar no mestre correspondente.
    let complete = s.task.filter(|t| t.is_done())
        .and_then(|t| t.kind)
        .filter(|k| s.profile.accepts(*k))
        .and_then(|k| s.knowledge.task_master_tile(k, s.pos).map(|tile| Candidate::CompleteTask { kind: k, tile }));

    let equip = s.knowledge.best_weapon(s.inventory, s.equipped_weapon, s.level, s.skip_equip)
        .map(|code| Candidate::Equip { code });

    rest.into_iter().chain(deposit).chain(gather).chain(fight).chain(craft).chain(withdraw)
        .chain(accepts).chain(complete).chain(equip).chain(item_task_candidates(s))
}

pub fn next_step(c: &Candidate, s: &WorldState) -> Step {
    match c {
        Candidate::Gather { tile, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Rest => Step::Rest,
        Candidate::Deposit => {
            // Só chega aqui se candidates() viu um banco → nearest_bank é Some.
            // expect documenta a invariante: se quebrar, é bug de chamada (não input),
            // e queremos o panic barulhento em dev, não um Deposit virando Rest (que
            // livelockaria — descansar não baixa o inventário).
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(Deposit) sem banco: candidates() não deveria ter emitido Deposit");
            if s.pos == bank { Step::Deposit } else { Step::Move { x: bank.0, y: bank.1 } }
        }
        Candidate::Fight { tile, .. } => {
            if s.pos == *tile { Step::Fight } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Craft { code, tile } => {
            if s.pos == *tile { Step::Craft { code: code.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Equip { code } => Step::Equip { code: code.clone(), slot: WEAPON_SLOT.to_string(), quantity: 1 },
        Candidate::TaskGather { tile, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::TaskCraft { code, tile } => {
            if s.pos == *tile { Step::Craft { code: code.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::TradeTask { code, quantity, tile } => {
            if s.pos == *tile { Step::TradeTask { code: code.clone(), quantity: *quantity } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::CancelTask { tile } => {
            if s.pos == *tile { Step::CancelTask } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::AcceptTask { tile, .. } => {
            if s.pos == *tile { Step::AcceptTask } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::CompleteTask { tile, .. } => {
            if s.pos == *tile { Step::CompleteTask } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Withdraw { items } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(Withdraw) sem banco: candidates() não deveria ter emitido Withdraw");
            if s.pos == bank { Step::Withdraw { items: items.clone() } } else { Step::Move { x: bank.0, y: bank.1 } }
        }
    }
}

// Código idiomático: Utilização do Match ao invés de múltiplos 'if let'.
pub fn score(c: &Candidate, s: &WorldState) -> f64 {
    match c {
        Candidate::Gather { .. } => GATHER_SCORE,
        Candidate::Rest => {
            let urgency = ramp_below(hp_frac(s), REST_HP);
            if fight_blocked_by_hp(s) { urgency.max(REST_TO_FIGHT_SCORE) } else { urgency }
        }
        Candidate::Deposit => ramp_above(fullness(s), DEPOSIT_FULL),
        Candidate::Fight { code, .. } => {
            // Luta que avança a task ativa vale mais que uma luta comum.
            if active_task_monster(s) == Some(code.as_str()) { TASK_FIGHT_SCORE } else { FIGHT_SCORE }
        }
        Candidate::Craft { .. } => CRAFT_SCORE,
        Candidate::Withdraw { .. } => WITHDRAW_SCORE,
        Candidate::AcceptTask { kind, .. } => accept_task_score(*kind, s),
        Candidate::CompleteTask { .. } => COMPLETE_TASK_SCORE,
        Candidate::Equip { .. } => EQUIP_SCORE,
        Candidate::TaskGather { .. } => TASK_GATHER_SCORE,
        Candidate::TaskCraft { .. } => TASK_CRAFT_SCORE,
        Candidate::TradeTask { .. } => TRADE_TASK_SCORE,
        Candidate::CancelTask { .. } => CANCEL_TASK_SCORE,
    }
}

// Código idiomático: Remoção de laços manuais e controle de estado mutável (for mut...).
pub fn decide(s: &WorldState) -> Option<Candidate> {
    candidates(s)
        .map(|candidate| {
            let s_score = score(&candidate, s);
            (s_score, candidate)
        })
        .filter(|(s_score, _)| *s_score > 0.0) // descarta scores nulos ou negativos
        .max_by(|(score_a, cand_a), (score_b, cand_b)| {
            // total_cmp compara f64 perfeitamente sem risco de quebrar com NaN
            score_a.total_cmp(score_b)
                // then_with aplica o desempate automático se os scores forem exatamente iguais
                .then_with(|| cand_a.tiebreak_priority().cmp(&cand_b.tiebreak_priority()))
        })
        .map(|(_, candidate)| candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CombatStats;
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};

    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] }],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) } },
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) } },
                MapTile { x: 3, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "chicken".to_string() }) } },
            ],
            vec![crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
                code: "chicken".to_string(), name: "Chicken".to_string(), level: 1, hp: 30,
                attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
                res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
                min_gold: 0, max_gold: 5, drops: vec![],
            }],
            vec![],
        )
    }

    // Perfil padrão (monsters) com vida 'static: vaza 1 alocação por chamada — só em teste.
    fn prof() -> &'static CharacterProfile { Box::leak(Box::new(CharacterProfile::default())) }

    fn state<'a>(k: &'a Knowledge, hp: i32, inv_count: u32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState { hp, max_hp: 100, level: 1, pos, inv_count, inv_max: 100, stats: CombatStats::default(), knowledge: k, inventory: &[], bank_items: &[], task: None, profile: prof(), equipped_weapon: "", skip_equip: &[], skills: Default::default() }
    }

    // Helper que arma o personagem com stats vencedores (50 fogo, 100 HP).
    fn armed_state<'a>(k: &'a Knowledge, hp: i32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState {
            hp, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: crate::models::CombatStats { attack: [50, 0, 0, 0], res: [0; 4], hp, ..Default::default() },
            knowledge: k, inventory: &[], bank_items: &[], task: None, profile: prof(), equipped_weapon: "", skip_equip: &[], skills: Default::default(),
        }
    }

    fn craft_world() -> Knowledge {
        let item = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "weaponcrafting".to_string(), level: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_bar".to_string(), quantity: 6 }],
                quantity: 1,
            }),
        };
        Knowledge::build(
            vec![],
            vec![
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) } },
                MapTile { x: 7, y: 7, interactions: MapInteractions { content: Some(MapContent { type_: "workshop".to_string(), code: "weaponcrafting".to_string() }) } },
            ],
            vec![],
            vec![item],
        )
    }

    fn inv(slots: &[(&str, i32)]) -> Vec<crate::models::InventorySlot> {
        slots.iter().enumerate().map(|(i, (code, qty))| crate::models::InventorySlot {
            slot: i as i32, code: code.to_string(), quantity: *qty,
        }).collect()
    }

    fn state_with_inv<'a>(
        k: &'a Knowledge, pos: (i32, i32),
        inventory: &'a [crate::models::InventorySlot], bank_items: &'a [crate::models::ItemStack],
    ) -> WorldState<'a> {
        WorldState {
            hp: 100, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: CombatStats::default(), knowledge: k, inventory, bank_items, task: None, profile: prof(), equipped_weapon: "", skip_equip: &[], skills: Default::default(),
        }
    }

    #[test]
    fn recipe_deficit_empty_when_inventory_covers_recipe() {
        let k = craft_world();
        let recipe = k.recipe("copper_dagger").unwrap();
        let inventory = inv(&[("copper_bar", 6)]);
        assert_eq!(recipe_deficit(recipe, &inventory), vec![]);
    }

    #[test]
    fn recipe_deficit_lists_missing_quantity_when_partially_covered() {
        let k = craft_world();
        let recipe = k.recipe("copper_dagger").unwrap();
        let inventory = inv(&[("copper_bar", 2)]);
        assert_eq!(recipe_deficit(recipe, &inventory), vec![("copper_bar".to_string(), 4)]);
    }

    #[test]
    fn recipe_deficit_is_full_recipe_when_inventory_empty() {
        let k = craft_world();
        let recipe = k.recipe("copper_dagger").unwrap();
        assert_eq!(recipe_deficit(recipe, &[]), vec![("copper_bar".to_string(), 6)]);
    }

    #[test]
    fn score_gather_is_constant_baseline() {
        let k = world();
        let s = state(&k, 100, 0, (0, 0));
        let g = Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) };
        assert!((score(&g, &s) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn score_rest_crosses_baseline_at_35_percent_hp() {
        let k = world();
        assert!((score(&Candidate::Rest, &state(&k, 35, 0, (0, 0))) - 0.5).abs() < 1e-9);
        assert!(score(&Candidate::Rest, &state(&k, 20, 0, (0, 0))) > 0.5);
        assert!(score(&Candidate::Rest, &state(&k, 90, 0, (0, 0))) < 0.5);
    }

    #[test]
    fn score_deposit_crosses_baseline_at_80_percent_full() {
        let k = world();
        assert!((score(&Candidate::Deposit, &state(&k, 100, 80, (0, 0))) - 0.5).abs() < 1e-9);
        assert!(score(&Candidate::Deposit, &state(&k, 100, 95, (0, 0))) > 0.5);
        assert!(score(&Candidate::Deposit, &state(&k, 100, 10, (0, 0))) < 0.5);
    }

    #[test]
    fn decide_gathers_when_healthy_and_empty() {
        let k = world();
        let s = state(&k, 90, 10, (0, 0)); 
        assert_eq!(decide(&s), Some(Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) }));
    }

    #[test]
    fn decide_rests_when_hp_below_threshold() {
        let k = world();
        let s = state(&k, 20, 10, (0, 0)); 
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_deposits_when_full() {
        let k = world();
        let s = state(&k, 90, 90, (0, 0)); 
        assert_eq!(decide(&s), Some(Candidate::Deposit));
    }

    #[test]
    fn decide_picks_more_extreme_when_both_urgent() {
        let k = world();
        let s = state(&k, 20, 95, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Deposit));
    }

    #[test]
    fn decide_tiebreak_prefers_rest_over_deposit_over_gather() {
        let k = world();
        let s = state(&k, 35, 80, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_none_when_idle() {
        let k = world();
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, stats: CombatStats::default(), knowledge: &k, inventory: &[], bank_items: &[], task: None, profile: prof(), equipped_weapon: "", skip_equip: &[], skills: Default::default() };
        assert_eq!(decide(&s), None);
    }

    #[test]
    fn candidates_includes_gather_when_reachable() {
        let k = world();
        let s = state(&k, 100, 0, (0, 0));
        let cs: Vec<_> = candidates(&s).collect(); // Coleta necessária agora pois usamos Iterators
        assert!(cs.iter().any(|c| matches!(c, Candidate::Gather { .. })));
        assert!(cs.contains(&Candidate::Rest));
        assert!(cs.contains(&Candidate::Deposit)); 
    }

    #[test]
    fn candidates_omits_gather_when_level_too_low() {
        let k = world();
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, stats: CombatStats::default(), knowledge: &k, inventory: &[], bank_items: &[], task: None, profile: prof(), equipped_weapon: "", skip_equip: &[], skills: Default::default() };
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Gather { .. })));
    }

    #[test]
    fn next_step_gather_moves_then_gathers() {
        let k = world();
        let g = Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) };
        assert_eq!(next_step(&g, &state(&k, 100, 0, (0, 0))), Step::Move { x: 2, y: 0 });
        assert_eq!(next_step(&g, &state(&k, 100, 0, (2, 0))), Step::Gather);
    }

    #[test]
    fn next_step_rest_is_rest() {
        let k = world();
        assert_eq!(next_step(&Candidate::Rest, &state(&k, 50, 0, (0, 0))), Step::Rest);
    }

    #[test]
    fn next_step_deposit_moves_to_bank_then_deposits() {
        let k = world();
        assert_eq!(next_step(&Candidate::Deposit, &state(&k, 100, 90, (0, 0))), Step::Move { x: 5, y: 5 });
        assert_eq!(next_step(&Candidate::Deposit, &state(&k, 100, 90, (5, 5))), Step::Deposit);
    }

    #[test]
    fn candidates_includes_fight_when_armed_and_healthy() {
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn candidates_omits_fight_when_hp_below_floor() {
        // HP 40% < FIGHT_HP_FLOOR (50%): o gate de segurança remove Fight do pool,
        // mesmo com stats vencedores e monstro conhecido.
        let k = world();
        let s = armed_state(&k, 40, (0, 0));
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn decide_rests_to_fight_when_fight_is_blocked_only_by_hp() {
        // HP 40% (acima de REST_HP=35%, abaixo do piso de luta): antes coletava; agora descansa.
        let k = world();
        let s = armed_state(&k, 40, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn no_rest_to_fight_when_there_is_nothing_to_fight() {
        // Sem stats vencedores a luta nunca é viável: HP 40% não força Rest, coleta como antes.
        let k = world();
        let s = state(&k, 40, 10, (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Gather { .. })));
    }

    #[test]
    fn no_rest_to_fight_at_full_hp() {
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Fight { .. })));
    }

    #[test]
    fn candidates_omits_fight_without_winning_stats() {
        // stats default (0) → best_fightable é None → sem Fight, mesmo com HP cheio.
        let k = world();
        let s = state(&k, 100, 0, (0, 0)); // state() usa CombatStats::default()
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn score_fight_is_baseline() {
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        let f = Candidate::Fight { code: "chicken".to_string(), tile: (3, 0) };
        assert!((score(&f, &s) - FIGHT_SCORE).abs() < 1e-9);
    }

    #[test]
    fn next_step_fight_moves_then_fights() {
        let k = world();
        let f = Candidate::Fight { code: "chicken".to_string(), tile: (3, 0) };
        assert_eq!(next_step(&f, &armed_state(&k, 100, (0, 0))), Step::Move { x: 3, y: 0 });
        assert_eq!(next_step(&f, &armed_state(&k, 100, (3, 0))), Step::Fight);
    }

    #[test]
    fn decide_rests_below_rest_threshold_even_with_fight_available() {
        // HP 20% < REST_HP (35%): Rest pontua > baseline e vence Fight/Gather.
        // Prova o "life-first": a recuperação emerge da própria argmax.
        let k = world();
        let s = armed_state(&k, 20, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_prefers_fight_over_gather_on_exact_tie() {
        // FIGHT_SCORE == GATHER_SCORE == 0.5; o desempate (Fight=2 > Gather=1) escolhe Fight.
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Fight { .. })));
    }

    #[test]
    fn candidates_includes_craft_when_materials_in_hand_and_workshop_known() {
        let k = craft_world();
        let inventory = inv(&[("copper_bar", 6)]);
        let s = state_with_inv(&k, (0, 0), &inventory, &[]);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.iter().any(|c| matches!(c, Candidate::Craft { code, .. } if code == "copper_dagger")));
    }

    #[test]
    fn candidates_omits_craft_when_materials_missing() {
        let k = craft_world();
        let s = state_with_inv(&k, (0, 0), &[], &[]);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Craft { .. })));
    }

    #[test]
    fn candidates_omits_craft_when_workshop_unknown() {
        let item = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "weaponcrafting".to_string(), level: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_bar".to_string(), quantity: 6 }],
                quantity: 1,
            }),
        };
        let k = Knowledge::build(vec![], vec![], vec![], vec![item]); // sem tile de workshop
        let inventory = inv(&[("copper_bar", 6)]);
        let s = state_with_inv(&k, (0, 0), &inventory, &[]);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Craft { .. })));
    }

    #[test]
    fn candidates_includes_withdraw_when_bank_covers_deficit() {
        let k = craft_world();
        let bank_items = vec![crate::models::ItemStack { code: "copper_bar".to_string(), quantity: 10 }];
        let s = state_with_inv(&k, (0, 0), &[], &bank_items);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.iter().any(|c| matches!(c, Candidate::Withdraw { items } if items == &vec![("copper_bar".to_string(), 6)])));
    }

    #[test]
    fn candidates_omits_withdraw_when_bank_insufficient() {
        let k = craft_world();
        let bank_items = vec![crate::models::ItemStack { code: "copper_bar".to_string(), quantity: 2 }];
        let s = state_with_inv(&k, (0, 0), &[], &bank_items);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Withdraw { .. })));
    }

    #[test]
    fn next_step_craft_moves_then_crafts() {
        let k = craft_world();
        let c = Candidate::Craft { code: "copper_dagger".to_string(), tile: (7, 7) };
        let inventory = inv(&[("copper_bar", 6)]);
        assert_eq!(next_step(&c, &state_with_inv(&k, (0, 0), &inventory, &[])), Step::Move { x: 7, y: 7 });
        assert_eq!(next_step(&c, &state_with_inv(&k, (7, 7), &inventory, &[])), Step::Craft { code: "copper_dagger".to_string() });
    }

    #[test]
    fn next_step_withdraw_moves_then_withdraws() {
        let k = craft_world();
        let items = vec![("copper_bar".to_string(), 6)];
        let c = Candidate::Withdraw { items: items.clone() };
        assert_eq!(next_step(&c, &state_with_inv(&k, (0, 0), &[], &[])), Step::Move { x: 5, y: 5 });
        assert_eq!(next_step(&c, &state_with_inv(&k, (5, 5), &[], &[])), Step::Withdraw { items });
    }

    #[test]
    fn score_craft_and_withdraw_are_fixed_baseline() {
        let k = craft_world();
        let s = state_with_inv(&k, (0, 0), &[], &[]);
        let craft = Candidate::Craft { code: "copper_dagger".to_string(), tile: (7, 7) };
        let withdraw = Candidate::Withdraw { items: vec![("copper_bar".to_string(), 6)] };
        assert!((score(&craft, &s) - CRAFT_SCORE).abs() < 1e-9);
        assert!((score(&withdraw, &s) - WITHDRAW_SCORE).abs() < 1e-9);
    }

    #[test]
    fn decide_prefers_craft_over_gather_rest_deposit_fight() {
        // CRAFT_SCORE (0.6) > GATHER_SCORE/FIGHT_SCORE (0.5) e > Rest/Deposit
        // filtrados a 0 neste estado — craft_world() não tem recurso/monstro
        // indexado, então só Craft sobra com score > 0.
        let k = craft_world();
        let inventory = inv(&[("copper_bar", 6)]);
        let s = state_with_inv(&k, (7, 7), &inventory, &[]);
        assert_eq!(decide(&s), Some(Candidate::Craft { code: "copper_dagger".to_string(), tile: (7, 7) }));
    }

    // --- Tasks (spec 2026-11-15) ---
    fn task_world() -> Knowledge {
        let mut k_tiles = vec![
            MapTile { x: 1, y: 2, interactions: MapInteractions { content: Some(MapContent { type_: "tasks_master".to_string(), code: "monsters".to_string() }) } },
            MapTile { x: 0, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "chicken".to_string() }) } },
            MapTile { x: 7, y: 7, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "wolf".to_string() }) } },
        ];
        k_tiles.push(MapTile { x: 4, y: 13, interactions: MapInteractions { content: Some(MapContent { type_: "tasks_master".to_string(), code: "items".to_string() }) } });
        let mon = |code: &str, level: i32| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: code.to_string(), name: code.to_string(), level, hp: 30,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        };
        Knowledge::build(vec![], k_tiles, vec![mon("chicken", 1), mon("wolf", 5)], vec![])
    }

    fn task_state<'a>(k: &'a Knowledge, hp: i32, pos: (i32, i32), task: Option<ActiveTask<'a>>, profile: &'a CharacterProfile) -> WorldState<'a> {
        WorldState {
            hp, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: crate::models::CombatStats { attack: [50, 0, 0, 0], res: [0; 4], hp, ..Default::default() },
            knowledge: k, inventory: &[], bank_items: &[], task, profile, equipped_weapon: "", skip_equip: &[], skills: Default::default(),
        }
    }

    fn at<'a>(code: &'a str, progress: i32, total: i32) -> Option<ActiveTask<'a>> {
        Some(ActiveTask { code, kind: Some(TaskKind::Monsters), progress, total })
    }

    fn weapon_item(code: &str, attack: i32) -> crate::world::models::Item {
        crate::world::models::Item { conditions: vec![], 
            effects: vec![crate::world::models::Effect { code: "attack_air".into(), value: attack }],
            code: code.into(), name: code.into(), level: 1, type_: "weapon".into(), subtype: String::new(), craft: None,
        }
    }

    #[test]
    fn equips_better_weapon_from_inventory_and_not_when_equipped() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![weapon_item("wooden_stick", 4), weapon_item("copper_dagger", 6)]);
        let p = CharacterProfile::default();
        let inv = inv(&[("copper_dagger", 1)]);
        let mut s = task_state(&k, 100, (0, 0), None, &p);
        s.inventory = &inv;
        s.equipped_weapon = "wooden_stick";
        assert_eq!(decide(&s), Some(Candidate::Equip { code: "copper_dagger".into() }));
        assert_eq!(next_step(&Candidate::Equip { code: "copper_dagger".into() }, &s),
                   Step::Equip { code: "copper_dagger".into(), slot: "weapon".into(), quantity: 1 });
        s.equipped_weapon = "copper_dagger"; // já equipada → nada a fazer
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::Equip { .. })));
    }

    #[test]
    fn skipped_equip_is_not_offered_and_urgent_rest_still_wins() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![weapon_item("copper_dagger", 6)]);
        let p = CharacterProfile::default();
        let inv = inv(&[("copper_dagger", 1)]);
        let skip = vec!["copper_dagger".to_string()];
        let mut s = task_state(&k, 100, (0, 0), None, &p);
        s.inventory = &inv;
        s.skip_equip = &skip;
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::Equip { .. })));
        s.skip_equip = &[];
        s.hp = 5; // vida crítica: Rest vence o equip
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn accepts_task_only_when_none_active() {
        let k = task_world();
        let p = CharacterProfile::default();
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), None, &p)).collect();
        assert!(cs.contains(&Candidate::AcceptTask { kind: TaskKind::Monsters, tile: (1, 2) }));
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), at("chicken", 3, 10), &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::AcceptTask { .. })));
    }

    #[test]
    fn completes_task_only_when_done() {
        let k = task_world();
        let p = CharacterProfile::default();
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), at("chicken", 10, 10), &p)).collect();
        assert!(cs.contains(&Candidate::CompleteTask { kind: TaskKind::Monsters, tile: (1, 2) }));
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), at("chicken", 9, 10), &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::CompleteTask { .. })));
    }

    #[test]
    fn items_only_profile_yields_no_task_candidates_and_bot_still_fights() {
        let k = task_world();
        let p = CharacterProfile::new(vec![TaskKind::Items]);
        let s = task_state(&k, 100, (0, 0), None, &p);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::AcceptTask { .. } | Candidate::CompleteTask { .. })));
        assert!(matches!(decide(&s), Some(Candidate::Fight { .. })));
    }

    #[test]
    fn decide_accepts_task_before_fighting_and_completes_before_accepting() {
        let k = task_world();
        let p = CharacterProfile::default();
        assert!(matches!(decide(&task_state(&k, 100, (0, 0), None, &p)), Some(Candidate::AcceptTask { .. })));
        assert!(matches!(decide(&task_state(&k, 100, (0, 0), at("chicken", 10, 10), &p)), Some(Candidate::CompleteTask { .. })));
    }

    #[test]
    fn fight_targets_task_monster_with_task_score() {
        let k = task_world();
        let p = CharacterProfile::default();
        let s = task_state(&k, 100, (0, 0), at("chicken", 1, 10), &p);
        // sem task o melhor seria o wolf (nível 5); com task, mira o chicken e vale 0.58.
        let c = decide(&s).unwrap();
        assert_eq!(c, Candidate::Fight { code: "chicken".to_string(), tile: (0, 1) });
        assert!((score(&c, &s) - TASK_FIGHT_SCORE).abs() < 1e-9);
    }

    #[test]
    fn unwinnable_task_monster_is_not_forced() {
        let k = task_world();
        let p = CharacterProfile::default();
        let mut s = task_state(&k, 100, (0, 0), at("chicken", 1, 10), &p);
        s.stats = crate::models::CombatStats::default(); // não vence nada
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn urgent_rest_beats_complete_task() {
        let k = task_world();
        let p = CharacterProfile::default();
        let s = task_state(&k, 5, (0, 0), at("chicken", 10, 10), &p);
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn next_step_moves_to_master_then_accepts_and_completes() {
        let k = task_world();
        let p = CharacterProfile::default();
        let a = Candidate::AcceptTask { kind: TaskKind::Monsters, tile: (1, 2) };
        assert_eq!(next_step(&a, &task_state(&k, 100, (0, 0), None, &p)), Step::Move { x: 1, y: 2 });
        assert_eq!(next_step(&a, &task_state(&k, 100, (1, 2), None, &p)), Step::AcceptTask);
        let c = Candidate::CompleteTask { kind: TaskKind::Monsters, tile: (1, 2) };
        assert_eq!(next_step(&c, &task_state(&k, 100, (1, 2), at("chicken", 10, 10), &p)), Step::CompleteTask);
    }

    #[test]
    fn rests_to_fight_the_task_monster_when_hp_blocks_it() {
        let k = task_world();
        let p = CharacterProfile::default();
        let s = task_state(&k, 40, (0, 0), at("chicken", 1, 10), &p);
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    // --- Tasks de item (spec 2026-11-15-tasks-item) ---
    fn item_world() -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Item, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) } };
        let node = |code: &str, skill: &str, drop: &str| Resource { code: code.into(), skill: skill.into(), level: 1,
            drops: vec![DropRate { code: drop.into(), rate: 1, min_quantity: 1, max_quantity: 1 }] };
        let recipe = |code: &str, skill: &str, level: i32, ing: &str, q: i32| Item { conditions: vec![], 
            effects: vec![], code: code.into(), name: code.into(), level, type_: "resource".into(), subtype: String::new(),
            craft: Some(CraftInfo { skill: skill.into(), level, quantity: 1, items: vec![RecipeItem { code: ing.into(), quantity: q }] }),
        };
        Knowledge::build(
            vec![node("copper_rocks", "mining", "copper_ore"), node("sunflower_field", "alchemy", "sunflower")],
            vec![tile(2, 0, "resource", "copper_rocks"), tile(3, 3, "resource", "sunflower_field"), tile(7, 7, "workshop", "mining"),
                 tile(9, 9, "workshop", "alchemy"), tile(4, 13, "tasks_master", "items"), tile(5, 5, "bank", "bank")],
            vec![],
            vec![recipe("copper_bar", "mining", 1, "copper_ore", 10), recipe("potion", "alchemy", 5, "sunflower", 3)],
        )
    }

    fn items_state<'a>(k: &'a Knowledge, inv: &'a [crate::models::InventorySlot], pos: (i32, i32), task: Option<ActiveTask<'a>>, profile: &'a CharacterProfile) -> WorldState<'a> {
        WorldState {
            hp: 100, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100, stats: CombatStats::default(),
            knowledge: k, inventory: inv, bank_items: &[], task, profile, equipped_weapon: "", skip_equip: &[],
            skills: Skills { mining: 1, alchemy: 1, ..Default::default() },
        }
    }
    fn items_task<'a>(code: &'a str, progress: i32, total: i32) -> Option<ActiveTask<'a>> {
        Some(ActiveTask { code, kind: Some(TaskKind::Items), progress, total })
    }
    fn items_profile() -> CharacterProfile { CharacterProfile::new(vec![TaskKind::Items, TaskKind::Monsters]) }

    #[test]
    fn accepts_item_task_only_with_a_coin_in_reserve() {
        let k = item_world();
        let p = items_profile();
        let none: Vec<crate::models::InventorySlot> = vec![];
        let with_coin = inv(&[("tasks_coin", 1)]);
        let no_coin = candidates(&items_state(&k, &none, (0, 0), None, &p)).any(|c| matches!(c, Candidate::AcceptTask { kind: TaskKind::Items, .. }));
        let coin = candidates(&items_state(&k, &with_coin, (0, 0), None, &p)).any(|c| matches!(c, Candidate::AcceptTask { kind: TaskKind::Items, .. }));
        assert!(!no_coin && coin);
    }

    #[test]
    fn cancels_infeasible_item_task_only_with_coin() {
        let k = item_world();
        let p = items_profile();
        let t = items_task("potion", 0, 10); // alchemy 5 > 1: inviável
        let with_coin = inv(&[("tasks_coin", 1)]);
        let none: Vec<crate::models::InventorySlot> = vec![];
        assert_eq!(decide(&items_state(&k, &with_coin, (4, 13), t, &p)), Some(Candidate::CancelTask { tile: (4, 13) }));
        assert_eq!(next_step(&Candidate::CancelTask { tile: (4, 13) }, &items_state(&k, &with_coin, (4, 13), t, &p)), Step::CancelTask);
        let cs: Vec<_> = candidates(&items_state(&k, &none, (4, 13), t, &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::CancelTask { .. } | Candidate::TaskGather { .. } | Candidate::TaskCraft { .. })));
    }

    #[test]
    fn raw_task_gathers_then_trades_when_complete_or_half_full() {
        let k = item_world();
        let p = items_profile();
        let none: Vec<crate::models::InventorySlot> = vec![];
        // sem o item: coleta o recurso que o dropa
        let s = items_state(&k, &none, (0, 0), items_task("copper_ore", 0, 100), &p);
        assert_eq!(decide(&s), Some(Candidate::TaskGather { code: "copper_rocks".into(), tile: (2, 0) }));
        // tem 20 de 100 e inventário vazio (inv_count 0): ainda coleta, não entrega
        let some = inv(&[("copper_ore", 20)]);
        assert!(matches!(decide(&items_state(&k, &some, (0, 0), items_task("copper_ore", 0, 100), &p)), Some(Candidate::TaskGather { .. })));
        // tem tudo o que falta: entrega exatamente `need`
        let all = inv(&[("copper_ore", 100)]);
        assert_eq!(decide(&items_state(&k, &all, (0, 0), items_task("copper_ore", 0, 100), &p)),
                   Some(Candidate::TradeTask { code: "copper_ore".into(), quantity: 100, tile: (4, 13) }));
        // sobra: nunca entrega mais que `need` (evita o 475)
        let extra = inv(&[("copper_ore", 120)]);
        assert!(matches!(decide(&items_state(&k, &extra, (0, 0), items_task("copper_ore", 90, 100), &p)),
                         Some(Candidate::TradeTask { quantity: 10, .. })));
    }

    #[test]
    fn trades_partially_when_inventory_is_half_full() {
        let k = item_world();
        let p = items_profile();
        let some = inv(&[("copper_ore", 20)]);
        let mut s = items_state(&k, &some, (0, 0), items_task("copper_ore", 0, 100), &p);
        s.inv_count = 60; // fullness 0.6 ≥ TRADE_FULLNESS
        assert!(matches!(decide(&s), Some(Candidate::TradeTask { quantity: 20, .. })));
    }

    #[test]
    fn crafted_task_gathers_ingredient_then_crafts_when_recipe_covered() {
        let k = item_world();
        let p = items_profile();
        let few = inv(&[("copper_ore", 4)]);
        assert_eq!(decide(&items_state(&k, &few, (0, 0), items_task("copper_bar", 0, 10), &p)),
                   Some(Candidate::TaskGather { code: "copper_rocks".into(), tile: (2, 0) }));
        let enough = inv(&[("copper_ore", 10)]);
        let s = items_state(&k, &enough, (0, 0), items_task("copper_bar", 0, 10), &p);
        assert_eq!(decide(&s), Some(Candidate::TaskCraft { code: "copper_bar".into(), tile: (7, 7) }));
        assert_eq!(next_step(&Candidate::TaskCraft { code: "copper_bar".into(), tile: (7, 7) }, &items_state(&k, &enough, (7, 7), items_task("copper_bar", 0, 10), &p)),
                   Step::Craft { code: "copper_bar".into() });
    }

    #[test]
    fn complete_task_works_for_items_and_urgent_rest_beats_trade() {
        let k = item_world();
        let p = items_profile();
        let none: Vec<crate::models::InventorySlot> = vec![];
        let done = items_state(&k, &none, (0, 0), items_task("copper_bar", 10, 10), &p);
        assert_eq!(decide(&done), Some(Candidate::CompleteTask { kind: TaskKind::Items, tile: (4, 13) }));
        let all = inv(&[("copper_ore", 100)]);
        let mut hurt = items_state(&k, &all, (0, 0), items_task("copper_ore", 0, 100), &p);
        hurt.hp = 3;
        assert_eq!(decide(&hurt), Some(Candidate::Rest));
    }

    #[test]
    fn monsters_only_profile_ignores_item_tasks_in_candidates_but_cancel_still_needs_items_master() {
        let k = item_world();
        let p = CharacterProfile::default();
        let none: Vec<crate::models::InventorySlot> = vec![];
        let cs: Vec<_> = candidates(&items_state(&k, &none, (0, 0), None, &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::AcceptTask { kind: TaskKind::Items, .. })));
    }
}
