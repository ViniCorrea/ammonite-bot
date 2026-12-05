// Planejador de conquistas (slice 6). Funções puras: nada aqui faz I/O.
//
// - `cost`: preço (segundos) de cada objetivo de conquista e quem pode executá-lo.
pub mod cost;
// - `rank`: pontos por hora de cada conquista e a distribuição de metas entre os personagens.
pub mod rank;
// - `feedback`: calibra o custo pelo progresso medido entre duas leituras.
pub mod feedback;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::models::{Character, ItemStack};
use crate::planner::cost::{
    estimate_for_character, estimate_objective_cached, CharView, Estimate, Prereq, RateTable,
    TrainCache, WorkKind,
};
use crate::planner::rank::{assign_explained, rank, Choice, Goal, PrereqKey, Ranked, RankedObjective};
use crate::world::knowledge::Knowledge;
use crate::world::market::Market;
use crate::world::models::{AccountAchievement, Achievement, NpcItem};

/// Entradas de UM refresh do plano (Task 4): o que o AccountState tem no instante do claim.
pub struct PlanInputs<'a> {
    pub knowledge: &'a Knowledge,
    pub market: Option<&'a Market>,
    pub npc_items: &'a [NpcItem],
    /// Último snapshot publicado de cada personagem (quem ainda não publicou fica de fora).
    pub chars: &'a [Character],
    /// Banco da conta (um Arc para todas as CharView).
    pub bank: Arc<[ItemStack]>,
    pub achievements: &'a [Achievement],
    pub progress: &'a [AccountAchievement],
    /// Metas atuais (base da histerese de `assign`).
    pub current: &'a HashMap<String, Goal>,
    /// Metas que o personagem desistiu por uma janela (falha, travada, orçamento): fora das opções DELE.
    pub skips: &'a [(String, Goal)],
    /// Metas fixadas manualmente pelo operador: personagem → (conquista, objetivo).
    pub pins: &'a HashMap<String, (String, usize)>,
    /// Personagens pausados pelo operador: saem da distribuição (mantendo o pin em `Control`).
    pub paused: &'a HashSet<String>,
    pub now_tick: u64,
    pub rates: &'a RateTable,
}

/// Saída do refresh: o ranking inteiro (para `plan`/log e para restantes/segundos da meta), as metas
/// e o porquê de cada uma.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub ranked: Vec<Ranked>,
    pub goals: HashMap<String, Goal>,
    pub choices: HashMap<String, Choice>,
    /// Segundos estimados individualmente para cada personagem com pin ativo (usado em `goal_for`
    /// quando o ranking da frota tem estimativa de outro personagem ou sem preço).
    pub pin_seconds: HashMap<String, f64>,
    /// Pins ativos (personagem publicado e não pausado) que o plano NÃO conseguiu honrar, com o
    /// motivo legível. O pin continua guardado em `Control`; quem publica o plano marca o
    /// personagem como travado em vez de deixá-lo voltar ao automático calado.
    pub unresolved_pins: HashMap<String, String>,
}

/// Chave da meta no GoalBudget e nos logs: `ach:<conquista>:<objetivo>` (o prefixo nunca colide
/// com um código de item nem com `role-train:`). Pré-requisito: + o ALVO do passo
/// (`:lvl<n>`, `:<skill><n>`, `:gear:<monstro>`) — review final, M3: cada nível alcançado é uma
/// chave nova, então o orçamento (e a contagem local) renova a cada degrau em vez de o nível 7
/// herdar o gasto dos níveis 5 e 6. A histerese (same_goal) continua ignorando o nível.
pub fn goal_key(g: &Goal) -> String {
    match &g.prerequisite {
        None => format!("ach:{}:{}", g.achievement, g.objective),
        Some(Prereq::LevelCharacter { level, .. }) => format!("ach:{}:{}:lvl{}", g.achievement, g.objective, level),
        Some(Prereq::TrainSkill { skill, level, .. }) => format!("ach:{}:{}:{}{}", g.achievement, g.objective, skill, level),
        Some(Prereq::GetGear { monster, .. }) => format!("ach:{}:{}:gear:{}", g.achievement, g.objective, monster),
    }
}

/// Meta de um personagem como o live_loop a lê: a meta, os restantes do objetivo e os segundos
/// estimados no último ranking, a geração do PROGRESSO sobre a qual o plano foi feito (contadores
/// locais zeram quando ela muda; um replanejamento sobre o mesmo progresso os mantém), e se a meta
/// foi fixada manualmente pelo operador (`pinned`).
#[derive(Debug, Clone, PartialEq)]
pub struct AssignedGoal {
    pub goal: Goal,
    pub remaining: i32,
    pub seconds: f64,
    pub generation: u64,
    pub pinned: bool,
}

/// Mesma meta (identidade da histerese de rank::assign): trabalho → (conquista, objetivo);
/// pré-requisito → mesmo PrereqKey.
pub fn same_goal(a: &Goal, b: &Goal) -> bool {
    match (&a.prerequisite, &b.prerequisite) {
        (None, None) => a.achievement == b.achievement && a.objective == b.objective,
        (Some(p), Some(q)) => PrereqKey::of(p) == PrereqKey::of(q),
        _ => false,
    }
}

/// Uma linha curta da meta para o log.
pub fn describe_goal(g: &Goal) -> String {
    match &g.prerequisite {
        Some(p) => format!("{} #{} destravar {:?}", g.achievement, g.objective, p),
        None => format!("{} #{} {:?}", g.achievement, g.objective, g.kind),
    }
}

/// Linha compacta do refresh: as 3 melhores conquistas (pt/h), a meta de cada personagem de
/// `names` ("-" sem meta) e os multiplicadores já calibrados.
pub fn summary_line(plan: &Plan, names: &[&str], rates: &RateTable) -> String {
    // PERF: aloca algumas Strings 1x por refresh; cold path.
    let top: Vec<String> = plan.ranked.iter().filter(|r| r.points_per_hour > 0.0).take(3)
        .map(|r| format!("{} {:.2}pt/h", r.code, r.points_per_hour)).collect();
    let mut names = names.to_vec();
    names.sort_unstable();
    let goals: Vec<String> = names.iter().map(|n| match plan.goals.get(*n) {
        Some(g) => format!("{n}={}#{}{}", g.achievement, g.objective, if g.prerequisite.is_some() { "(destrava)" } else { "" }),
        None => format!("{n}=-"),
    }).collect();
    let mut line = format!("plano top3: {} | metas: {}", top.join(", "), goals.join(", "));
    let calib: Vec<String> = rates.entries().map(|(t, m)| format!("{t}={m:.2}")).collect();
    if !calib.is_empty() {
        line.push_str(&format!(" | calib {}", calib.join(" ")));
    }
    line
}

/// Objetivo ranqueado da meta (restantes e estimativa), se ainda existir no ranking.
pub fn objective_of<'a>(ranked: &'a [Ranked], g: &Goal) -> Option<&'a RankedObjective> {
    ranked.iter().find(|r| r.code == g.achievement)?.objectives.iter().find(|o| o.index == g.objective)
}

/// Segundos estimados da meta (trabalho do objetivo ou preço do pré-requisito); None sem preço.
pub fn goal_seconds(ranked: &[Ranked], g: &Goal) -> Option<f64> {
    match &objective_of(ranked, g)?.estimate {
        Estimate::Work { seconds, .. } => Some(*seconds),
        Estimate::Blocked { prerequisite_seconds, .. } => *prerequisite_seconds,
    }
}

/// Tira a meta `g` das opções de `who` num ranking (cópia usada só pela distribuição): trabalho →
/// `who` sai dos executores daquele objetivo; pré-requisito → os pré-requisitos com o mesmo
/// PrereqKey (dono = `who`) perdem o preço, então não viram opção. Pontos/hora já calculados não
/// mudam (os outros personagens veem o mesmo ranking).
pub fn exclude(ranked: &mut [Ranked], who: &str, g: &Goal) {
    match &g.prerequisite {
        None => {
            for r in ranked.iter_mut().filter(|r| r.code == g.achievement) {
                for o in r.objectives.iter_mut().filter(|o| o.index == g.objective) {
                    match &mut o.estimate {
                        Estimate::Work { executors, .. } => executors.retain(|e| e != who),
                        Estimate::Blocked { prerequisite: Some(p), prerequisite_seconds, .. }
                            if PrereqKey::of(p).owner() == who =>
                        {
                            *prerequisite_seconds = None;
                        }
                        _ => {}
                    }
                }
            }
        }
        Some(p) => {
            let key = PrereqKey::of(p);
            for o in ranked.iter_mut().flat_map(|r| r.objectives.iter_mut()) {
                if let Estimate::Blocked { prerequisite: Some(q), prerequisite_seconds, .. } = &mut o.estimate
                    && PrereqKey::of(q) == key {
                    *prerequisite_seconds = None;
                }
            }
        }
    }
}

// Constrói uma `Goal` a partir da estimativa individual de UM personagem. Aceita trabalho direto
// (`Estimate::Work`) e bloqueio suave com pré-requisito precificado (`Estimate::Blocked` com
// `prerequisite` + `prerequisite_seconds` finito); retorna `None` para concluído ou bloqueio duro.
fn goal_from_single_estimate(
    who: &str,
    ach: &Achievement,
    objective: usize,
    est: &Estimate,
    ranked_value: Option<f64>,
    now_tick: u64,
) -> Option<Goal> {
    match est {
        Estimate::Work { seconds, executors, kind }
            if *kind != WorkKind::Done
                && seconds.is_finite()
                && executors.iter().any(|e| e == who) =>
        {
            let value = ranked_value.unwrap_or_else(|| {
                ach.points.max(0) as f64 * 3600.0 / seconds.max(rank::MIN_SECONDS)
            });
            Some(Goal {
                achievement: ach.code.clone(),
                objective,
                kind: kind.clone(),
                prerequisite: None,
                value,
                since: now_tick,
            })
        }
        Estimate::Blocked {
            prerequisite: Some(p),
            prerequisite_seconds: Some(ps),
            locked_seconds,
            ..
        } if ps.is_finite() && PrereqKey::of(p).owner() == who => {
            let locked = locked_seconds.filter(|s| s.is_finite()).unwrap_or(0.0);
            let value = ranked_value.unwrap_or_else(|| {
                ach.points.max(0) as f64 * 3600.0 / (ps + locked).max(rank::MIN_SECONDS)
            });
            Some(Goal {
                achievement: ach.code.clone(),
                objective,
                kind: WorkKind::Unblock,
                prerequisite: Some(p.clone()),
                value,
                since: now_tick,
            })
        }
        _ => None,
    }
}

/// Valida uma solicitação de pin de `character` em `(achievement, objective)` avaliando
/// individualmente o personagem.
///
/// Recusa:
/// - `unknown_character`: personagem ausente em `i.chars`;
/// - `unknown_achievement`: conquista ausente em `i.achievements`;
/// - `unknown_objective`: índice fora dos limites de `ach.objectives`;
/// - `already_completed`: conquista concluída ou objetivo(s) com `remaining <= 0`;
/// - `hard_blocked` / `cannot_execute`: bloqueio sem pré-requisito precificado (com `BlockReason`).
///
/// Aceita objetivos executáveis agora OU bloqueados suavemente (pré-requisito precificado para
/// `character`), devolvendo o índice resolvido do objetivo e a `Goal` resultante.
pub fn validate_pin(
    i: &PlanInputs,
    character: &str,
    achievement: &str,
    objective: Option<usize>,
) -> Result<(usize, Goal), (String, String)> {
    let Some(ch) = i.chars.iter().find(|c| c.name == character) else {
        return Err((
            "unknown_character".to_string(),
            format!("personagem '{character}' desconhecido ou ainda não carregado"),
        ));
    };
    let Some(ach) = i.achievements.iter().find(|a| a.code == achievement) else {
        return Err((
            "unknown_achievement".to_string(),
            format!("conquista '{achievement}' não encontrada no catálogo"),
        ));
    };
    let prog = i.progress.iter().find(|p| p.code == achievement);
    if prog.is_some_and(|p| p.completed_at.is_some()) {
        return Err((
            "already_completed".to_string(),
            format!("conquista '{achievement}' já foi concluída"),
        ));
    }

    let remaining_of = |idx: usize| -> i32 {
        let o = &ach.objectives[idx];
        let done = prog.map_or(0, |p| rank::progress_of(p, idx, &o.type_, o.target.as_deref()));
        o.total.saturating_sub(done.max(0))
    };

    let char_view = CharView::from_character(i.knowledge, ch, i.bank.clone());
    let cache = TrainCache::default();

    let eval_idx = |idx: usize, rem: i32| -> Result<(f64, bool, Goal), (String, String)> {
        let est = estimate_for_character(
            i.knowledge,
            i.market,
            i.npc_items,
            &char_view,
            &ach.objectives[idx],
            rem,
            i.rates,
            &cache,
        );
        if let Some(goal) = goal_from_single_estimate(character, ach, idx, &est, None, i.now_tick) {
            let (secs, is_work) = match &est {
                Estimate::Work { seconds, .. } => (*seconds, true),
                Estimate::Blocked { prerequisite_seconds: Some(ps), .. } => (*ps, false),
                _ => (f64::INFINITY, false),
            };
            return Ok((secs, is_work, goal));
        }
        match est {
            Estimate::Work { kind: WorkKind::Done, .. } => Err((
                "already_completed".to_string(),
                format!("objetivo #{idx} de '{achievement}' já foi concluído"),
            )),
            Estimate::Work { .. } => Err((
                "cannot_execute".to_string(),
                format!("'{character}' não consegue executar '{achievement}' #{idx}"),
            )),
            Estimate::Blocked { reason, .. } => Err((
                "hard_blocked".to_string(),
                format!("'{achievement}' #{idx} bloqueado para '{character}': {reason:?}"),
            )),
        }
    };

    if let Some(idx) = objective {
        if idx >= ach.objectives.len() {
            return Err((
                "unknown_objective".to_string(),
                format!("objetivo #{idx} não existe em '{achievement}'"),
            ));
        }
        let rem = remaining_of(idx);
        if rem <= 0 {
            return Err((
                "already_completed".to_string(),
                format!("objetivo #{idx} de '{achievement}' já foi concluído"),
            ));
        }
        return eval_idx(idx, rem).map(|(_, _, goal)| (idx, goal));
    }

    // Sem índice explícito: escolhe o melhor objetivo incompleto executável (ou, se não houver,
    // o melhor desbloqueável com pré-requisito precificado) para este personagem.
    let mut best_work: Option<(f64, usize, Goal)> = None;
    let mut best_unblock: Option<(f64, usize, Goal)> = None;
    let mut first_err: Option<(String, String)> = None;
    let mut any_incomplete = false;

    for idx in 0..ach.objectives.len() {
        let rem = remaining_of(idx);
        if rem <= 0 {
            continue;
        }
        any_incomplete = true;
        match eval_idx(idx, rem) {
            Ok((secs, true, goal)) => {
                if best_work.as_ref().is_none_or(|(bs, _, _)| secs < *bs) {
                    best_work = Some((secs, idx, goal));
                }
            }
            Ok((secs, false, goal)) => {
                if best_unblock.as_ref().is_none_or(|(bs, _, _)| secs < *bs) {
                    best_unblock = Some((secs, idx, goal));
                }
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }

    if !any_incomplete {
        return Err((
            "already_completed".to_string(),
            format!("todos os objetivos de '{achievement}' já foram concluídos"),
        ));
    }
    if let Some((_, idx, goal)) = best_work.or(best_unblock) {
        Ok((idx, goal))
    } else {
        Err(first_err.unwrap_or_else(|| (
            "cannot_execute".to_string(),
            format!("'{character}' não consegue executar '{achievement}'"),
        )))
    }
}

/// Um refresh inteiro: CharView de cada personagem publicado → rank (estimate_objective por
/// objetivo restante) → avaliação individual de pins ativos → distribuição com pin-first, pausa e
/// histerese, sem as metas puladas de cada um.
/// Catálogo ou progresso vazios = sem dados: nenhum plano (nenhuma meta).
// PERF: domina o refresh: ~90 conquistas × objetivos × personagens estimativas (best_loadout +
// Monte Carlo nas de luta). Medido na Task 3 com dados reais: ~400–480 ms em debug (release ~10×
// menos), 1x por PLAN_REFRESH_TICKS ticks de conta e fora do lock. Limitado pelo tamanho do
// catálogo × 5 personagens (sem laço aberto). Se pesar: cache de kill_cost por (personagem,
// monstro) dentro do refresh (ver planner::cost).
pub fn plan(i: &PlanInputs) -> Plan {
    if i.achievements.is_empty() || i.progress.is_empty() || i.chars.is_empty() {
        return Plan::default();
    }
    let views: Vec<CharView> = i.chars.iter().map(|c| CharView::from_character(i.knowledge, c, i.bank.clone())).collect();
    let cache = TrainCache::default();
    let ranked = rank(i.achievements, i.progress, |a, idx, rem| {
        estimate_objective_cached(i.knowledge, i.market, i.npc_items, &views, &a.objectives[idx], rem, i.rates, &cache)
    });

    // Avalia cada pin ativo (de personagem não pausado) individualmente para que ele possa fixar
    // um objetivo mesmo quando outro personagem da frota foi mais barato em `ranked`.
    let mut pin_overrides: HashMap<String, Goal> = HashMap::new();
    let mut pin_seconds: HashMap<String, f64> = HashMap::new();
    // Motivo de cada pin ativo sem avaliação individual (vale só se o fallback pelo ranking também
    // falhar; ver o fim da função).
    let mut pin_failures: HashMap<String, String> = HashMap::new();
    for (who, (ach_code, obj_idx)) in i.pins {
        if i.paused.contains(who) {
            continue;
        }
        // Sem snapshot publicado ainda: transitório, não é falta de caminho.
        let Some(view) = views.iter().find(|v| v.name == *who) else { continue };
        let Some(ach) = i.achievements.iter().find(|a| a.code == *ach_code) else {
            pin_failures.insert(who.clone(), format!("{ach_code} #{obj_idx}: conquista fora do catálogo"));
            continue;
        };
        let Some(obj) = ach.objectives.get(*obj_idx) else {
            pin_failures.insert(who.clone(), format!("{ach_code} #{obj_idx}: objetivo não existe"));
            continue;
        };
        let prog = i.progress.iter().find(|p| p.code == *ach_code);
        // Concluído: o auto-clear de quem publica o plano remove o pin; não é travamento.
        if prog.is_some_and(|p| p.completed_at.is_some()) {
            continue;
        }
        let done = prog.map_or(0, |p| rank::progress_of(p, *obj_idx, &obj.type_, obj.target.as_deref()));
        let rem = obj.total.saturating_sub(done.max(0));
        if rem <= 0 {
            continue;
        }
        let est = estimate_for_character(i.knowledge, i.market, i.npc_items, view, obj, rem, i.rates, &cache);
        let ranked_val = ranked.iter().find(|r| r.code == *ach_code).map(|r| {
            if r.hard_blocked() {
                r.priced_points_per_hour * rank::HARD_PARTIAL_FACTOR
            } else {
                r.points_per_hour
            }
        });
        if let Some(goal) = goal_from_single_estimate(who, ach, *obj_idx, &est, ranked_val, i.now_tick) {
            let secs = match &est {
                Estimate::Work { seconds, .. } if seconds.is_finite() => Some(*seconds),
                Estimate::Blocked { prerequisite_seconds: Some(ps), .. } if ps.is_finite() => Some(*ps),
                _ => None,
            };
            if let Some(s) = secs {
                pin_seconds.insert(who.clone(), s);
            }
            pin_overrides.insert(who.clone(), goal);
        } else {
            let why = match &est {
                Estimate::Blocked { reason, .. } => format!("bloqueado para {who}: {reason:?}"),
                Estimate::Work { kind: WorkKind::Done, .. } => "objetivo já cumprido".to_string(),
                Estimate::Work { .. } => format!("{who} não consegue executar"),
            };
            pin_failures.insert(who.clone(), format!("{ach_code} #{obj_idx}: {why}"));
        }
    }

    let char_names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
    // PERF: clona o ranking (≤ ~90 entradas) só quando há metas puladas.
    let (goals, choices) = if i.skips.is_empty() {
        assign_explained(&ranked, &char_names, i.current, i.pins, i.paused, &pin_overrides, i.now_tick)
    } else {
        // Cada personagem com pulos vê o ranking sem as metas dele; os demais, o ranking puro. A
        // distribuição é feita uma vez com TODOS os pulos (cada pulo só mexe nas opções do dono).
        let mut filtered = ranked.clone();
        for (who, g) in i.skips { exclude(&mut filtered, who, g); }
        assign_explained(&filtered, &char_names, i.current, i.pins, i.paused, &pin_overrides, i.now_tick)
    };
    // Pin ativo que não virou `Decision::Pinned` (nem pela avaliação individual nem pelo fallback do
    // ranking) não tem caminho neste plano: devolve o motivo em vez de deixá-lo sumir calado.
    // PERF: ≤ 5 pins por plano; uma busca por pin em `views` (≤ 5 personagens).
    let unresolved_pins: HashMap<String, String> = i
        .pins
        .iter()
        .filter(|(who, _)| !i.paused.contains(*who) && views.iter().any(|v| v.name == **who))
        .filter(|(who, _)| choices.get(*who).is_none_or(|c| c.decision != rank::Decision::Pinned))
        .filter_map(|(who, (ach_code, obj_idx))| {
            // Concluído (ou objetivo zerado) sem motivo registrado: o auto-clear cuida dele.
            let reason = match pin_failures.remove(who) {
                Some(r) => r,
                None if !pin_done(i, ach_code, *obj_idx) => {
                    format!("{ach_code} #{obj_idx}: sem opção no ranking")
                }
                None => return None,
            };
            Some((who.clone(), reason))
        })
        .collect();
    Plan { ranked, goals, choices, pin_seconds, unresolved_pins }
}

// O pin (conquista, objetivo) já está cumprido no progresso? (concluída ou restantes <= 0.)
fn pin_done(i: &PlanInputs, ach_code: &str, obj_idx: usize) -> bool {
    let prog = i.progress.iter().find(|p| p.code == ach_code);
    if prog.is_some_and(|p| p.completed_at.is_some()) {
        return true;
    }
    let Some(obj) = i.achievements.iter().find(|a| a.code == ach_code).and_then(|a| a.objectives.get(obj_idx)) else {
        return false;
    };
    let done = prog.map_or(0, |p| rank::progress_of(p, obj_idx, &obj.type_, obj.target.as_deref()));
    obj.total.saturating_sub(done.max(0)) <= 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::cost::WorkKind;
    use crate::world::models::{AccountObjective, DropRate, MapContent, MapInteractions, MapTile, Monster, Objective, Resource};

    pub(crate) fn tile(x: i32, y: i32, t: &str, c: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() }
    }
    fn mon(code: &str, level: i32, hp: i32) -> Monster {
        Monster { critical_strike: 0, initiative: 0, effects: vec![], code: code.into(), name: code.into(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0, res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![] }
    }
    // chicken (nível 1) e copper_rocks; todos vencem o chicken com 60 de ataque.
    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(2, 0, "resource", "copper_rocks"), tile(5, 5, "bank", "bank")],
            vec![mon("chicken", 1, 30)],
            vec![],
        )
    }
    fn hero(name: &str) -> Character {
        let mut c = crate::client::character_at(0, 0);
        c.name = name.into();
        c.attack_earth = 60;
        c.mining_level = 1;
        c.account = "acc".into();
        c
    }
    fn ach(code: &str, points: i32, objs: Vec<Objective>) -> Achievement {
        Achievement { code: code.into(), name: code.into(), points, objectives: objs }
    }
    fn obj(t: &str, target: &str, total: i32) -> Objective { Objective { type_: t.into(), target: Some(target.into()), total } }
    fn prog(a: &Achievement, done: &[i32]) -> AccountAchievement {
        AccountAchievement { code: a.code.clone(), name: a.name.clone(), points: a.points, completed_at: None,
            objectives: a.objectives.iter().zip(done).map(|(o, p)| AccountObjective { type_: o.type_.clone(), target: o.target.clone(), progress: *p, total: o.total }).collect() }
    }

    fn inputs<'a>(k: &'a Knowledge, chars: &'a [Character], achs: &'a [Achievement], progress: &'a [AccountAchievement],
        current: &'a HashMap<String, Goal>, skips: &'a [(String, Goal)], rates: &'a RateTable) -> PlanInputs<'a> {
        static EMPTY_PINS: std::sync::OnceLock<HashMap<String, (String, usize)>> = std::sync::OnceLock::new();
        static EMPTY_PAUSED: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
        PlanInputs { knowledge: k, market: None, npc_items: &[], chars, bank: Arc::from(Vec::new()), achievements: achs,
            progress, current, skips, pins: EMPTY_PINS.get_or_init(HashMap::new),
            paused: EMPTY_PAUSED.get_or_init(HashSet::new), now_tick: 7, rates }
    }

    #[test]
    fn plan_assigns_a_goal_to_each_published_character() {
        let k = world();
        let chars = [hero("Ana"), hero("Bia")];
        let a = ach("chickens", 2, vec![obj("combat_kill", "chicken", 20)]);
        let p = prog(&a, &[5]);
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let out = plan(&inputs(&k, &chars, std::slice::from_ref(&a), std::slice::from_ref(&p), &cur, &[], &rates));
        for n in ["Ana", "Bia"] {
            let g = &out.goals[n];
            assert_eq!((g.achievement.as_str(), g.objective), ("chickens", 0));
            assert_eq!(g.kind, WorkKind::Kill { monster: "chicken".into() });
            assert_eq!(g.since, 7);
            assert_eq!(out.choices[n].value, g.value);
            assert_eq!(out.choices[n].sharers, 2);
        }
        assert_eq!(goal_key(&out.goals["Ana"]), "ach:chickens:0");
        assert_eq!(objective_of(&out.ranked, &out.goals["Ana"]).unwrap().remaining, 15);
        assert!(goal_seconds(&out.ranked, &out.goals["Ana"]).unwrap() > 0.0);
    }

    #[test]
    fn no_data_means_no_plan() {
        let k = world();
        let chars = [hero("Ana")];
        let a = ach("chickens", 2, vec![obj("combat_kill", "chicken", 20)]);
        let (cur, rates) = (HashMap::new(), RateTable::default());
        assert!(plan(&inputs(&k, &chars, &[], &[], &cur, &[], &rates)).goals.is_empty(), "catálogo vazio");
        assert!(plan(&inputs(&k, &chars, std::slice::from_ref(&a), &[], &cur, &[], &rates)).goals.is_empty(), "progresso vazio");
        assert!(plan(&inputs(&k, &[], std::slice::from_ref(&a), &[prog(&a, &[0])], &cur, &[], &rates)).goals.is_empty(), "ninguém publicou");
    }

    #[test]
    fn skipped_goal_leaves_only_that_characters_options() {
        let k = world();
        let chars = [hero("Ana"), hero("Bia")];
        let a = ach("chickens", 2, vec![obj("combat_kill", "chicken", 20)]);
        let b = ach("ores", 1, vec![obj("gathering", "copper_ore", 50)]);
        let achs = [a.clone(), b.clone()];
        let progress = [prog(&a, &[0]), prog(&b, &[0])];
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let first = plan(&inputs(&k, &chars, &achs, &progress, &cur, &[], &rates));
        let ana = first.goals["Ana"].clone();
        let skips = [("Ana".to_string(), ana.clone())];
        let again = plan(&inputs(&k, &chars, &achs, &progress, &first.goals, &skips, &rates));
        assert_ne!(goal_key(&again.goals["Ana"]), goal_key(&ana), "a meta pulada sai das opções de Ana");
        assert_eq!(goal_key(&again.goals["Bia"]), goal_key(&first.goals["Bia"]), "Bia não é afetada");
    }

    #[test]
    fn summary_line_shows_top3_goals_and_calibration() {
        let k = world();
        let chars = [hero("Ana"), hero("Bia")];
        let achs: Vec<Achievement> = ["a1", "a2", "a3", "a4"].iter().enumerate()
            .map(|(i, c)| ach(c, 4 - i as i32, vec![obj("combat_kill", "chicken", 20)])).collect();
        let progress: Vec<AccountAchievement> = achs.iter().map(|a| prog(a, &[0])).collect();
        let (cur, mut rates) = (HashMap::new(), RateTable::default());
        let mut out = plan(&inputs(&k, &chars, &achs, &progress, &cur, &[], &rates));
        out.goals.remove("Bia");
        let line = summary_line(&out, &["Bia", "Ana"], &rates);
        assert!(!line.contains('\n'), "{line}");
        for r in &out.ranked[..3] {
            assert!(line.contains(&format!("{} {:.2}pt/h", r.code, r.points_per_hour)), "{line}");
        }
        assert!(!line.contains(&out.ranked[3].code) || out.goals.values().any(|g| g.achievement == out.ranked[3].code), "{line}");
        assert!(line.contains(&format!("Ana={}#0", out.goals["Ana"].achievement)), "{line}");
        assert!(line.contains("Bia=-"), "{line}");
        assert!(!line.contains("calib"), "sem medição não há calib: {line}");
        rates.set("gathering", 1.3);
        assert!(summary_line(&out, &["Ana"], &rates).contains("calib gathering=1.30"));
    }

    #[test]
    fn prerequisite_goal_key_changes_with_the_target_level() {
        // Review final, M3: o orçamento é por chave; subir um nível/skill tem que renovar o orçamento
        // do pré-requisito (a chave inclui o alvo), senão os níveis seguintes herdam o gasto.
        let g = |p: cost::Prereq| Goal { achievement: "a".into(), objective: 1, kind: WorkKind::Unblock, prerequisite: Some(p), value: 0.0, since: 0 };
        let lvl = |l| g(cost::Prereq::LevelCharacter { name: "Ana".into(), level: l });
        let train = |l| g(cost::Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: l });
        assert_ne!(goal_key(&lvl(5)), goal_key(&lvl(6)));
        assert_ne!(goal_key(&train(5)), goal_key(&train(6)));
        assert_ne!(goal_key(&lvl(5)), goal_key(&train(5)));
        assert!(goal_key(&lvl(5)).starts_with("ach:a:1"), "{}", goal_key(&lvl(5)));
        // Mesma meta para a histerese (o nível exato fica de fora dela).
        assert!(same_goal(&lvl(5), &lvl(6)));
    }

    // Review final, I2: destravar por nível não pode valer muito mais que uma moagem real. Antes, o
    // preço era subir 1 nível e o trabalho travado um palpite ≤ esse preço → "subir ao 15" a 22,9
    // pt/h contra 1,18 das moagens reais. Mundo no shape real: o herói nível 1 vence o chicken
    // (nível 1) e não o wolf (nível 8); duas conquistas iguais de 100 kills, uma em cada.
    #[test]
    fn level_unblock_is_not_priced_far_above_a_real_grind() {
        let mut k = world();
        let wolf = Monster { attack_earth: 80, ..mon("wolf", 8, 600) };
        k = Knowledge::build(
            k.resources().cloned().collect(),
            vec![tile(3, 0, "monster", "chicken"), tile(4, 0, "monster", "wolf"), tile(2, 0, "resource", "copper_rocks"), tile(5, 5, "bank", "bank")],
            vec![mon("chicken", 1, 30), wolf],
            vec![],
        );
        let chars = [hero("Ana")];
        let chickens = ach("chickens", 5, vec![obj("combat_kill", "chicken", 100)]);
        let wolves = ach("wolves", 5, vec![obj("combat_kill", "wolf", 100)]);
        let achs = [chickens.clone(), wolves.clone()];
        let progress = [prog(&chickens, &[0]), prog(&wolves, &[0])];
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let out = plan(&inputs(&k, &chars, &achs, &progress, &cur, &[], &rates));
        let pph = |code: &str| out.ranked.iter().find(|r| r.code == code).unwrap().points_per_hour;
        let w = out.ranked.iter().find(|r| r.code == "wolves").unwrap();
        // O passo executado continua sendo +1 nível; o PREÇO é subir até o nível do monstro.
        match &w.objectives[0].estimate {
            Estimate::Blocked { prerequisite: Some(cost::Prereq::LevelCharacter { level, .. }), prerequisite_seconds: Some(s), locked_seconds, .. } => {
                assert_eq!(*level, 2, "passo = nível atual + 1");
                let views = [CharView::from_character(&k, &chars[0], Arc::from(Vec::new()))];
                let one_step = goal_seconds(&out.ranked, &Goal { achievement: "wolves".into(), objective: 0, kind: WorkKind::Unblock,
                    prerequisite: Some(cost::Prereq::LevelCharacter { name: "Ana".into(), level: 2 }), value: 0.0, since: 0 }).unwrap();
                assert_eq!(one_step, *s);
                let to_2 = cost::estimate_objective(&k, None, &[], &views, &Objective { type_: "combat_level".into(), target: None, total: 2 }, 1, &rates);
                let Estimate::Work { seconds: to_2, .. } = to_2 else { panic!("{to_2:?}") };
                assert!(*s > 3.0 * to_2, "preço até o nível 8 ({s}) ≫ subir só ao 2 ({to_2})");
                // Piso do trabalho travado: 100 kills × (17 s de luta + descanso + banco amortizado).
                assert!(locked_seconds.is_some_and(|l| l >= 100.0 * 17.0), "{locked_seconds:?}");
            }
            other => panic!("esperava bloqueio por nível com preço: {other:?}"),
        }
        assert!(pph("wolves") > 0.0, "ainda é uma opção com preço");
        assert!(pph("wolves") <= 3.0 * pph("chickens"), "wolves {} vs chickens {}", pph("wolves"), pph("chickens"));
        // A meta de destravar (grupo do pré-requisito) também não passa de ~3× a moagem real.
        let g = rank::assign(&out.ranked, &["Ana"], &HashMap::new(), 0);
        assert_eq!(g["Ana"].achievement, "chickens", "a moagem real vence o destravamento caro");
    }

    #[test]
    fn completed_objective_drops_the_goal() {
        let k = world();
        let chars = [hero("Ana")];
        let a = ach("chickens", 2, vec![obj("combat_kill", "chicken", 20)]);
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let first = plan(&inputs(&k, &chars, std::slice::from_ref(&a), &[prog(&a, &[5])], &cur, &[], &rates));
        assert!(first.goals.contains_key("Ana"));
        let after = plan(&inputs(&k, &chars, std::slice::from_ref(&a), &[prog(&a, &[20])], &first.goals, &[], &rates));
        assert!(after.goals.is_empty(), "objetivo cumprido: a meta some no refresh seguinte");
    }

    #[test]
    fn validate_pin_accepts_workable_and_soft_blocked_and_refuses_hard_blocked_or_invalid() {
        let wolf = Monster { attack_earth: 80, ..mon("wolf", 8, 600) };
        let k = Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(4, 0, "monster", "wolf"), tile(2, 0, "resource", "copper_rocks"), tile(5, 5, "bank", "bank")],
            vec![mon("chicken", 1, 30), wolf],
            vec![],
        );
        let chars = [hero("Ana")];
        let chickens = ach("chickens", 2, vec![obj("combat_kill", "chicken", 20)]);
        let wolves = ach("wolves", 5, vec![obj("combat_kill", "wolf", 50)]);
        let altar = ach("altar", 5, vec![obj("favor", "altar", 1)]);
        let done_ach = ach("done_ach", 2, vec![obj("combat_kill", "chicken", 10)]);
        let achs = [chickens.clone(), wolves.clone(), altar.clone(), done_ach.clone()];
        let progress = [
            prog(&chickens, &[0]),
            prog(&wolves, &[0]),
            prog(&altar, &[0]),
            AccountAchievement { completed_at: Some("2026-11-28T00:00:00Z".into()), ..prog(&done_ach, &[10]) },
        ];
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let pins = HashMap::new();
        let paused = std::collections::HashSet::new();
        let inp = PlanInputs {
            knowledge: &k, market: None, npc_items: &[], chars: &chars, bank: Arc::from(Vec::new()),
            achievements: &achs, progress: &progress, current: &cur, skips: &[],
            pins: &pins, paused: &paused, now_tick: 7, rates: &rates,
        };

        // Workable: aceito.
        let (idx, g) = validate_pin(&inp, "Ana", "chickens", Some(0)).unwrap();
        assert_eq!(idx, 0);
        assert_eq!(g.achievement, "chickens");
        assert_eq!(g.prerequisite, None);

        // Soft-blocked (monstro nível 8 para herói nível 1): aceito como Unblock, índice 0.
        let (idx, g) = validate_pin(&inp, "Ana", "wolves", None).unwrap();
        assert_eq!(idx, 0);
        assert_eq!(g.achievement, "wolves");
        assert_eq!(g.kind, WorkKind::Unblock);
        assert!(matches!(g.prerequisite, Some(cost::Prereq::LevelCharacter { ref name, .. }) if name == "Ana"));

        // Hard-blocked (Unsupported): recusado com BlockReason na mensagem.
        let (code, msg) = validate_pin(&inp, "Ana", "altar", Some(0)).unwrap_err();
        assert_eq!(code, "hard_blocked");
        assert!(msg.contains("Unsupported"), "{msg}");

        // Já concluída: recusado.
        let (code, _) = validate_pin(&inp, "Ana", "done_ach", Some(0)).unwrap_err();
        assert_eq!(code, "already_completed");

        // Desconhecidos: recusados.
        assert_eq!(validate_pin(&inp, "Ghost", "chickens", Some(0)).unwrap_err().0, "unknown_character");
        assert_eq!(validate_pin(&inp, "Ana", "missing", Some(0)).unwrap_err().0, "unknown_achievement");
    }

    #[test]
    fn single_character_pin_succeeds_even_when_another_character_was_cheaper_fleet_wide() {
        // combat_level é objetivo single-executor: Ana (nível 4) é mais barata na frota e aparece
        // sozinha no ranking, mas Bia (nível 1) ainda pode fixá-lo via avaliação individual.
        let k = world();
        let mut ana = hero("Ana");
        ana.level = 4;
        let mut bia = hero("Bia");
        bia.level = 1;
        let chars = [ana, bia];
        let lvl5 = ach("lvl5", 5, vec![Objective { type_: "combat_level".into(), target: None, total: 5 }]);
        let ores = ach("ores", 1, vec![obj("gathering", "copper_ore", 50)]);
        let achs = [lvl5.clone(), ores.clone()];
        let progress = [prog(&lvl5, &[4]), prog(&ores, &[0])];
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let pins: HashMap<String, (String, usize)> = [("Bia".to_string(), ("lvl5".to_string(), 0))].into();
        let paused = std::collections::HashSet::new();
        let inp = PlanInputs {
            knowledge: &k, market: None, npc_items: &[], chars: &chars, bank: Arc::from(Vec::new()),
            achievements: &achs, progress: &progress, current: &cur, skips: &[],
            pins: &pins, paused: &paused, now_tick: 7, rates: &rates,
        };
        assert!(validate_pin(&inp, "Bia", "lvl5", Some(0)).is_ok());
        let out = plan(&inp);
        assert_eq!(out.goals["Bia"].achievement, "lvl5");
        assert_eq!(out.choices["Bia"].decision, rank::Decision::Pinned);
        // Ana planeja em volta da vaga Single de lvl5 que Bia reservou.
        assert_eq!(out.goals["Ana"].achievement, "ores");
        assert!(out.unresolved_pins.is_empty(), "{:?}", out.unresolved_pins);
    }

    #[test]
    fn unresolvable_pin_is_reported_with_a_reason_and_paused_or_honoured_pins_are_not() {
        // "altar" (favor) é bloqueio duro: o pin guardado não vira meta; o plano devolve o motivo
        // em vez de ignorá-lo calado. Pin pausado e pin honrado não aparecem.
        let k = world();
        let chars = [hero("Ana"), hero("Bia"), hero("Cid")];
        let chickens = ach("chickens", 2, vec![obj("combat_kill", "chicken", 20)]);
        let altar = ach("altar", 5, vec![obj("favor", "altar", 1)]);
        let achs = [chickens.clone(), altar.clone()];
        let progress = [prog(&chickens, &[0]), prog(&altar, &[0])];
        let (cur, rates) = (HashMap::new(), RateTable::default());
        let pins: HashMap<String, (String, usize)> = [
            ("Ana".to_string(), ("altar".to_string(), 0)),
            ("Bia".to_string(), ("altar".to_string(), 0)),
            ("Cid".to_string(), ("chickens".to_string(), 0)),
        ].into();
        let paused: HashSet<String> = ["Bia".to_string()].into();
        let inp = PlanInputs {
            knowledge: &k, market: None, npc_items: &[], chars: &chars, bank: Arc::from(Vec::new()),
            achievements: &achs, progress: &progress, current: &cur, skips: &[],
            pins: &pins, paused: &paused, now_tick: 7, rates: &rates,
        };
        let out = plan(&inp);
        assert_eq!(out.unresolved_pins.len(), 1, "{:?}", out.unresolved_pins);
        let reason = &out.unresolved_pins["Ana"];
        assert!(reason.contains("altar #0"), "{reason}");
        assert!(reason.contains("Unsupported"), "{reason}");
        assert_ne!(out.choices.get("Ana").map(|c| c.decision), Some(rank::Decision::Pinned));
        assert_eq!(out.choices["Cid"].decision, rank::Decision::Pinned);
    }
}
