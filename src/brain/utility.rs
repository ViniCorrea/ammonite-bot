use crate::brain::step::Step;
use crate::models::CombatStats;
use crate::world::knowledge::Knowledge;

pub struct WorldState<'a> {
    pub hp: i32,
    pub max_hp: i32,
    pub level: i32,
    pub pos: (i32, i32),
    pub inv_count: u32,
    pub inv_max: u32,
    pub stats: CombatStats, // stats de combate (a L1 os passa ao estimador via best_fightable)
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
    Fight { code: String, tile: (i32, i32) }, // String dona, como Gather
}

impl Candidate {
    // Helper para o tie-break: Rest (4) > Deposit (3) > Fight (2) > Gather (1).
    fn tiebreak_priority(&self) -> u8 {
        match self {
            Candidate::Rest => 4,
            Candidate::Deposit => 3,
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
// PERF: cada Candidate::Gather e Candidate::Fight move a String que best_gatherable/
// best_fightable já clonou — até 2 allocs pequenas por tick. Caminho I/O-bound pelo
// cooldown (project_cpu_budget_cooldown), então é irrelevante; um &str evitaria as
// allocs mas exigiria emprestar o code do Knowledge (mudança de assinatura, adiada).
pub fn candidates(s: &WorldState) -> impl Iterator<Item = Candidate> {
    let rest = Some(Candidate::Rest);
    let deposit = s.knowledge.nearest_bank(s.pos).map(|_| Candidate::Deposit);
    let gather = s.knowledge.best_gatherable(s.level, s.pos)
        .map(|(code, tile)| Candidate::Gather { code, tile });
    // Fight só se HP acima do gate E há monstro vencível conhecido.
    let fight = if hp_frac(s) >= FIGHT_HP_FLOOR {
        s.knowledge.best_fightable(&s.stats, s.pos).map(|(code, tile)| Candidate::Fight { code, tile })
    } else {
        None
    };

    rest.into_iter().chain(deposit).chain(gather).chain(fight)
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
    }
}

// Código idiomático: Utilização do Match ao invés de múltiplos 'if let'.
pub fn score(c: &Candidate, s: &WorldState) -> f64 {
    match c {
        Candidate::Gather { .. } => GATHER_SCORE,
        Candidate::Rest => ramp_below(hp_frac(s), REST_HP),
        Candidate::Deposit => ramp_above(fullness(s), DEPOSIT_FULL),
        Candidate::Fight { .. } => FIGHT_SCORE,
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
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1 }],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) } },
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) } },
                MapTile { x: 3, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "chicken".to_string() }) } },
            ],
            vec![crate::world::models::Monster {
                code: "chicken".to_string(), name: "Chicken".to_string(), level: 1, hp: 30,
                attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
                res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
                min_gold: 0, max_gold: 5, drops: vec![],
            }],
            vec![],
        )
    }

    fn state<'a>(k: &'a Knowledge, hp: i32, inv_count: u32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState { hp, max_hp: 100, level: 1, pos, inv_count, inv_max: 100, stats: CombatStats::default(), knowledge: k }
    }

    // Helper que arma o personagem com stats vencedores (50 fogo, 100 HP).
    fn armed_state<'a>(k: &'a Knowledge, hp: i32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState {
            hp, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: crate::models::CombatStats { attack: [50, 0, 0, 0], res: [0; 4], hp },
            knowledge: k,
        }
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
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, stats: CombatStats::default(), knowledge: &k };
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
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, stats: CombatStats::default(), knowledge: &k };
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
}