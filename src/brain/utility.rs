use crate::brain::step::Step;
use crate::world::knowledge::Knowledge;

pub struct WorldState<'a> {
    pub hp: i32,
    pub max_hp: i32,
    pub level: i32,
    pub pos: (i32, i32),
    pub inv_count: u32,
    pub inv_max: u32,
    pub knowledge: &'a Knowledge,
}

// O objetivo escolhido pela L1. Gather carrega o recurso JÁ resolvido (code+tile).
// `code` é uma String DONA: best_gatherable devolve um clone dono, não há nada com
// vida 'a pra emprestar (um &str aqui daria E0515 — dangling ref pro clone local).
#[derive(Debug, PartialEq, Clone)]
pub enum Candidate {
    Gather { code: String, tile: (i32, i32) },
    Rest,
    Deposit,
}

impl Candidate {
    // Helper para o tie-break: Rest (3) > Deposit (2) > Gather (1).
    fn tiebreak_priority(&self) -> u8 {
        match self {
            Candidate::Rest => 3,
            Candidate::Deposit => 2,
            Candidate::Gather { .. } => 1,
        }
    }
}

pub const GATHER_SCORE: f64 = 0.5;
pub const REST_HP: f64 = 0.35;
pub const DEPOSIT_FULL: f64 = 0.80;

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

// Gera o pool de candidatos deste tick como um Iterator (sem alocar um Vec).
// Rest sempre; Deposit só se há banco; Gather só se há recurso coletável.
// Ordem Rest → Deposit → Gather: o desempate do decide depende dela.
// PERF: cada Candidate::Gather move a String que best_gatherable já clonou — 1
// alloc pequena por tick. Caminho I/O-bound pelo cooldown (project_cpu_budget_
// cooldown), então é irrelevante; um &str evitaria a alloc mas exigiria mudar a
// assinatura de best_gatherable p/ emprestar do Knowledge (mudança maior, adiada).
pub fn candidates(s: &WorldState) -> impl Iterator<Item = Candidate> {
    let rest = Some(Candidate::Rest);
    let deposit = s.knowledge.nearest_bank(s.pos).map(|_| Candidate::Deposit);
    let gather = s.knowledge.best_gatherable(s.level, s.pos)
        .map(|(code, tile)| Candidate::Gather { code, tile });

    rest.into_iter().chain(deposit).chain(gather)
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
    }
}

// Código idiomático: Utilização do Match ao invés de múltiplos 'if let'.
pub fn score(c: &Candidate, s: &WorldState) -> f64 {
    match c {
        Candidate::Gather { .. } => GATHER_SCORE,
        Candidate::Rest => ramp_below(hp_frac(s), REST_HP),
        Candidate::Deposit => ramp_above(fullness(s), DEPOSIT_FULL),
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
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};

    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1 }],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) } },
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) } },
            ],
            vec![],
        )
    }

    fn state<'a>(k: &'a Knowledge, hp: i32, inv_count: u32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState { hp, max_hp: 100, level: 1, pos, inv_count, inv_max: 100, knowledge: k }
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
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, knowledge: &k };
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
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, knowledge: &k };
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
}