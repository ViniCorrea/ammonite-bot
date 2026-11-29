// Calibração pelo progresso MEDIDO (slice 6, Task 5). Puro: sem I/O nem relógio.
//
// A cada leitura nova do progresso da conta, comparamos com a anterior: para cada (tipo, alvo) que
// alguém tinha como meta de TRABALHO,
//   medido   = segundos decorridos × personagens na moagem   (personagem-segundo)
//   estimado = unidades avançadas (0 conta) × segundos por unidade do modelo SEM multiplicador
// e a razão Σmedido / Σestimado por tipo entra numa média móvel exponencial (ALPHA), limitada a
// [MIN_MULTIPLIER, MAX_MULTIPLIER]. O resultado é a RateTable usada nas estimativas seguintes.
use std::collections::{BTreeMap, HashMap};

use crate::planner::cost::{Estimate, RateTable, WorkKind};
use crate::planner::rank::{progress_of, Goal, Ranked};
use crate::world::models::{AccountAchievement, Achievement};

/// Peso da amostra nova na média móvel.
pub const ALPHA: f64 = 0.3;
pub const MIN_MULTIPLIER: f64 = 0.25;
pub const MAX_MULTIPLIER: f64 = 4.0;
/// Janela mais curta que isso é ruído (poucas ações): ignorada.
pub const MIN_ELAPSED_SECONDS: f64 = 60.0;

/// O que valeu entre duas leituras do progresso.
pub struct Window<'a> {
    pub achievements: &'a [Achievement],
    pub before: &'a [AccountAchievement],
    pub after: &'a [AccountAchievement],
    /// Metas em vigor na janela (antes do replanejamento).
    pub goals: &'a HashMap<String, Goal>,
    /// Ranking que deu essas metas (restantes e segundos estimados).
    pub ranked: &'a [Ranked],
    /// Multiplicadores com que `ranked` foi calculado (são retirados da estimativa).
    pub used: &'a RateTable,
    pub elapsed_seconds: f64,
}

/// Mistura uma razão medido/estimado no multiplicador de `type_`. Razão inválida (≤ 0, NaN, ∞) é
/// ignorada; a amostra e o resultado ficam em [MIN, MAX].
pub fn blend(rates: &mut RateTable, type_: &str, ratio: f64) {
    if !ratio.is_finite() || ratio <= 0.0 {
        return;
    }
    let next = rates.multiplier(type_) * (1.0 - ALPHA) + ratio.clamp(MIN_MULTIPLIER, MAX_MULTIPLIER) * ALPHA;
    rates.set(type_, next.clamp(MIN_MULTIPLIER, MAX_MULTIPLIER));
}

/// Aplica uma janela de medição à tabela. Só mede objetivos com personagem com meta de TRABALHO
/// (pré-requisito não conta) — quem chama passa as metas que valeram a janela INTEIRA. Janela sem
/// avanço entra como lenta (no teto). Ignoradas: janela < MIN_ELAPSED_SECONDS, avanço negativo,
/// objetivo já cumprido, e janela sem avanço em que menos de 1 unidade era esperada.
/// Limite (v1): progresso de quem não tem a meta (task, papel) numa moagem medida ainda entra no
/// avanço e a faz parecer mais rápida; o clamp limita o estrago.
// PERF: O(metas × conquistas) com buscas lineares; ≤ 5 metas × ~90, 1x por período.
pub fn observe(rates: &mut RateTable, w: &Window) {
    if !w.elapsed_seconds.is_finite() || w.elapsed_seconds < MIN_ELAPSED_SECONDS {
        return;
    }
    // (tipo, alvo) → (personagens na moagem, uma meta representante). A mesma moagem em várias
    // conquistas avança todas: conta o avanço 1x. BTreeMap: ordem determinística.
    let mut grinds: BTreeMap<(&str, Option<&str>), (u32, &Goal)> = BTreeMap::new();
    let mut names: Vec<&String> = w.goals.keys().collect();
    names.sort();
    for name in names {
        let g = &w.goals[name];
        if g.prerequisite.is_some() || matches!(g.kind, WorkKind::Done | WorkKind::Unblock) {
            continue;
        }
        let Some(o) = w.achievements.iter().find(|a| a.code == g.achievement).and_then(|a| a.objectives.get(g.objective))
        else { continue };
        grinds.entry((o.type_.as_str(), o.target.as_deref())).or_insert((0, g)).0 += 1;
    }
    // tipo → (Σ personagem-segundos medidos, Σ segundos estimados para o que avançou).
    let mut by_type: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for ((type_, target), (workers, g)) in grinds {
        let done = |list: &[AccountAchievement]| list.iter().find(|a| a.code == g.achievement)
            .map(|a| progress_of(a, g.objective, type_, target));
        let total = w.achievements.iter().find(|a| a.code == g.achievement)
            .and_then(|a| a.objectives.get(g.objective)).map_or(0, |o| o.total);
        let (Some(before), Some(after)) = (done(w.before), done(w.after)) else { continue };
        let delta = after.saturating_sub(before);
        let Some(o) = w.ranked.iter().find(|r| r.code == g.achievement)
            .and_then(|r| r.objectives.iter().find(|o| o.index == g.objective))
        else { continue };
        let Estimate::Work { seconds, .. } = o.estimate else { continue };
        // Avanço negativo (leitura inconsistente) ou objetivo já cumprido antes da janela: nada.
        if delta < 0 || before >= total || o.remaining <= 0 || seconds <= 0.0 {
            continue;
        }
        let per_unit = seconds / w.used.multiplier(type_) / o.remaining as f64;
        let measured = w.elapsed_seconds * workers as f64;
        // Janela sem avanço conta como lenta — mas só se o modelo esperava ao menos 1 unidade
        // (drop raro sem nada em poucos minutos não diz nada).
        if delta == 0 && measured < per_unit * w.used.multiplier(type_) {
            continue;
        }
        let e = by_type.entry(type_).or_default();
        e.0 += measured;
        e.1 += delta as f64 * per_unit;
    }
    for (type_, (measured, estimated)) in by_type {
        // Nada avançou no tipo inteiro → o mais lento que a calibração admite.
        blend(rates, type_, if estimated > 0.0 { measured / estimated } else { MAX_MULTIPLIER });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::rank::RankedObjective;
    use crate::world::models::{AccountObjective, Objective};

    fn ach(code: &str, t: &str, target: &str) -> Achievement {
        Achievement { code: code.into(), name: code.into(), points: 1,
            objectives: vec![Objective { type_: t.into(), target: Some(target.into()), total: 1000 }] }
    }
    fn prog(code: &str, t: &str, target: &str, done: i32) -> AccountAchievement {
        AccountAchievement { code: code.into(), name: code.into(), points: 1, completed_at: None,
            objectives: vec![AccountObjective { type_: t.into(), target: Some(target.into()), progress: done, total: 1000 }] }
    }
    fn goal(code: &str) -> Goal {
        Goal { achievement: code.into(), objective: 0, kind: WorkKind::Gather { item: "ore".into(), resource: "rocks".into() },
            prerequisite: None, value: 1.0, since: 0 }
    }
    // 100 restantes estimados em 3000 s → 30 s por unidade.
    fn ranked(code: &str) -> Ranked {
        Ranked { code: code.into(), points: 1, value: 1.0, seconds: 3000.0, points_per_hour: 1.2, priced_points_per_hour: 1.2,
            objectives: vec![RankedObjective { index: 0, remaining: 100, total: 1000,
                estimate: Estimate::Work { seconds: 3000.0, executors: vec!["Ana".into()], kind: goal(code).kind } }],
            blocked: None }
    }
    // Uma janela de `elapsed` s em que o minério avançou `delta` com `who` na meta.
    fn run(rates: &mut RateTable, who: &[&str], delta: i32, elapsed: f64) {
        let used = rates.clone();
        let achs = [ach("ores", "gathering", "ore")];
        let (before, after) = ([prog("ores", "gathering", "ore", 100)], [prog("ores", "gathering", "ore", 100 + delta)]);
        let goals: HashMap<String, Goal> = who.iter().map(|w| (w.to_string(), goal("ores"))).collect();
        let mut r = ranked("ores");
        // O ranking foi calculado COM o multiplicador em vigor.
        if let Estimate::Work { seconds, .. } = &mut r.objectives[0].estimate { *seconds *= used.multiplier("gathering"); }
        observe(rates, &Window { achievements: &achs, before: &before, after: &after, goals: &goals,
            ranked: std::slice::from_ref(&r), used: &used, elapsed_seconds: elapsed });
    }

    #[test]
    fn measurement_is_blended_with_alpha() {
        let mut rates = RateTable::default();
        // 10 unidades em 600 s = 60 s/un contra 30 estimados → razão 2.
        run(&mut rates, &["Ana"], 10, 600.0);
        assert!((rates.multiplier("gathering") - 1.3).abs() < 1e-9, "{}", rates.multiplier("gathering"));
        // De novo: 1.3 × 0.7 + 2 × 0.3 (o multiplicador em vigor não compõe a razão).
        run(&mut rates, &["Ana"], 10, 600.0);
        assert!((rates.multiplier("gathering") - 1.51).abs() < 1e-9, "{}", rates.multiplier("gathering"));
        assert_eq!(rates.multiplier("combat_kill"), 1.0, "outros tipos intactos");
    }

    #[test]
    fn elapsed_is_counted_per_assigned_character() {
        let mut rates = RateTable::default();
        // Dois na moagem: 20 unidades em 600 s = 60 personagem-segundos por unidade → razão 2.
        run(&mut rates, &["Ana", "Bia"], 20, 600.0);
        assert!((rates.multiplier("gathering") - 1.3).abs() < 1e-9, "{}", rates.multiplier("gathering"));
    }

    #[test]
    fn multiplier_is_clamped_and_never_zero_negative_or_nan() {
        let mut rates = RateTable::default();
        for _ in 0..50 { run(&mut rates, &["Ana"], 1, 1e9); }
        assert!(rates.multiplier("gathering") <= MAX_MULTIPLIER && rates.multiplier("gathering") > 3.9);
        for _ in 0..50 { run(&mut rates, &["Ana"], 1_000_000, 60.0); }
        let m = rates.multiplier("gathering");
        assert!((MIN_MULTIPLIER..0.26).contains(&m), "{m}");
        for bad in [0.0, -3.0, f64::NAN, f64::INFINITY] {
            blend(&mut rates, "gathering", bad);
            assert_eq!(rates.multiplier("gathering"), m, "razão {bad} ignorada");
        }
        for e in [f64::NAN, f64::INFINITY] {
            run(&mut rates, &["Ana"], 10, e);
            assert_eq!(rates.multiplier("gathering"), m);
        }
    }

    #[test]
    fn ignores_unassigned_zero_negative_and_short_windows() {
        let mut rates = RateTable::default();
        run(&mut rates, &[], 10, 600.0);
        run(&mut rates, &["Ana"], -5, 600.0);
        run(&mut rates, &["Ana"], 10, 59.0);
        assert_eq!(rates, RateTable::default());
        // Meta de pré-requisito (treino/nível) não mede o objetivo.
        let achs = [ach("ores", "gathering", "ore")];
        let (before, after) = ([prog("ores", "gathering", "ore", 100)], [prog("ores", "gathering", "ore", 110)]);
        let mut g = goal("ores");
        g.prerequisite = Some(crate::planner::cost::Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 2 });
        let goals = HashMap::from([("Ana".to_string(), g)]);
        observe(&mut rates, &Window { achievements: &achs, before: &before, after: &after, goals: &goals,
            ranked: &[ranked("ores")], used: &RateTable::default(), elapsed_seconds: 600.0 });
        assert_eq!(rates, RateTable::default());
    }

    #[test]
    fn zero_progress_window_counts_as_slow() {
        let mut rates = RateTable::default();
        // 600 s a 30 s/un: esperadas 20 unidades, vieram 0 → amostra no teto.
        run(&mut rates, &["Ana"], 0, 600.0);
        assert!((rates.multiplier("gathering") - 1.9).abs() < 1e-9, "{}", rates.multiplier("gathering"));
    }

    #[test]
    fn zero_progress_with_less_than_one_expected_unit_says_nothing() {
        // Drop raro: 900 s por unidade; 600 s sem nada é o esperado.
        let achs = [ach("ores", "gathering", "ore")];
        let p = [prog("ores", "gathering", "ore", 100)];
        let goals = HashMap::from([("Ana".to_string(), goal("ores"))]);
        let mut r = ranked("ores");
        if let Estimate::Work { seconds, .. } = &mut r.objectives[0].estimate { *seconds = 90_000.0; }
        let mut rates = RateTable::default();
        observe(&mut rates, &Window { achievements: &achs, before: &p, after: &p, goals: &goals,
            ranked: std::slice::from_ref(&r), used: &RateTable::default(), elapsed_seconds: 600.0 });
        assert_eq!(rates, RateTable::default());
    }

    #[test]
    fn finished_objective_is_not_a_slow_window() {
        let achs = [ach("ores", "gathering", "ore")];
        let p = [prog("ores", "gathering", "ore", 1000)];
        let goals = HashMap::from([("Ana".to_string(), goal("ores"))]);
        let mut rates = RateTable::default();
        observe(&mut rates, &Window { achievements: &achs, before: &p, after: &p, goals: &goals,
            ranked: &[ranked("ores")], used: &RateTable::default(), elapsed_seconds: 600.0 });
        assert_eq!(rates, RateTable::default());
    }

    #[test]
    fn achievements_sharing_a_grind_are_measured_once() {
        let achs = [ach("ores", "gathering", "ore"), ach("ores2", "gathering", "ore")];
        let before = [prog("ores", "gathering", "ore", 100), prog("ores2", "gathering", "ore", 100)];
        let after = [prog("ores", "gathering", "ore", 120), prog("ores2", "gathering", "ore", 120)];
        // Cada um com a "sua" conquista: a mesma moagem, 2 personagens, 20 unidades contadas 1x.
        let goals = HashMap::from([("Ana".to_string(), goal("ores")), ("Bia".to_string(), goal("ores2"))]);
        let mut rates = RateTable::default();
        observe(&mut rates, &Window { achievements: &achs, before: &before, after: &after, goals: &goals,
            ranked: &[ranked("ores"), ranked("ores2")], used: &RateTable::default(), elapsed_seconds: 600.0 });
        assert!((rates.multiplier("gathering") - 1.3).abs() < 1e-9, "{}", rates.multiplier("gathering"));
    }
}
