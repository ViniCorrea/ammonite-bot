use crate::brain::step::Step;
use crate::world::knowledge::Knowledge;

// Visão enxuta que os scorers leem — derivada de Character + Knowledge no laço do
// REPL. Puro dado: score/decide são testáveis sem mock nem rede. O lifetime 'a
// amarra o WorldState ao Knowledge emprestado (não copiamos o mundo por tick).
pub struct WorldState<'a> {
    pub hp: i32,
    pub max_hp: i32,
    pub level: i32,
    pub pos: (i32, i32),
    pub inv_count: u32,
    pub inv_max: u32,
    pub knowledge: &'a Knowledge,
}

// O objetivo escolhido pela L1. Gather carrega o recurso JÁ resolvido (code+tile)
// — a seleção "qual recurso" acontece em candidates(), não no score.
#[derive(Debug, PartialEq)]
pub enum Candidate {
    Gather { code: String, tile: (i32, i32) },
    Rest,
    Deposit,
}

// Limiares independentes (ver spec §2). Cada um é uma constante nomeada, ajustável
// sozinha. PERF: const f64 — vive no binário, zero custo em runtime.
pub const GATHER_SCORE: f64 = 0.5;
pub const REST_HP: f64 = 0.35;
pub const DEPOSIT_FULL: f64 = 0.80;

// Rampa que SOBE quando x fica abaixo do limiar t; = 0.5 exatamente em x=t; 1.0 em
// x=0. clamp mantém o resultado em [0,1]. (Ver spec §2 — desacopla os limiares.)
pub fn ramp_below(x: f64, t: f64) -> f64 {
    0.5 + 0.5 * ((t - x) / t).clamp(-1.0, 1.0)
}
// Rampa que SOBE quando x fica acima do limiar t; = 0.5 em x=t; 1.0 em x=1.
pub fn ramp_above(x: f64, t: f64) -> f64 {
    0.5 + 0.5 * ((x - t) / (1.0 - t)).clamp(-1.0, 1.0)
}

// Divisões guardadas: inteiro/zero PANICA em Rust (≠ C/JS inf/NaN, ≠ Python
// ZeroDivisionError). O cast p/ f64 + guarda evita o panic E um NaN que quebraria
// o argmax do decide.
pub fn hp_frac(s: &WorldState) -> f64 {
    if s.max_hp <= 0 { 1.0 } else { s.hp as f64 / s.max_hp as f64 }
}
pub fn fullness(s: &WorldState) -> f64 {
    if s.inv_max == 0 { 0.0 } else { s.inv_count as f64 / s.inv_max as f64 }
}

// Gera o pool de candidatos deste tick. Rest está SEMPRE presente. Deposit entra
// só se há banco conhecido (senão não há como realizá-lo). Gather entra só se há
// recurso coletável agora — a seleção de "qual recurso" (maior tier, mais perto)
// vive aqui (best_gatherable), deixando o score do Gather um baseline constante.
//
// PERF: aloca um Vec de <=3 elementos por tick — cold path (bot I/O-bound pelo
// cooldown). Em C# seria uma List<Candidate>; em Python uma list; em JS um array.
pub fn candidates(s: &WorldState) -> Vec<Candidate> {
    let mut out = vec![Candidate::Rest];
    if s.knowledge.nearest_bank(s.pos).is_some() {
        out.push(Candidate::Deposit);
    }
    if let Some((code, tile)) = s.knowledge.best_gatherable(s.level, s.pos) {
        out.push(Candidate::Gather { code, tile });
    }
    out
}

// Realização greedy de 1 passo: traduz o Candidate escolhido no próximo Step
// concreto. Não usa o A* (isso é L2); é "ande até o tile, ou aja".
//
// PERF: só comparações de tupla e um lookup de banco (O(bancos)); cold path.
pub fn next_step(c: &Candidate, s: &WorldState) -> Step {
    match c {
        Candidate::Gather { tile, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Rest => Step::Rest,
        Candidate::Deposit => {
            // Só chega aqui se candidates() viu um banco → nearest_bank é Some.
            // expect documenta a invariante (se quebrar, é bug de chamada, não input).
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(Deposit) sem banco: candidates() não deveria ter emitido Deposit");
            if s.pos == bank { Step::Deposit } else { Step::Move { x: bank.0, y: bank.1 } }
        }
    }
}

// ⬇️ HANDS-ON (usuário): score + decide. Assinaturas abaixo; corpos são o exercício.
// Formulas na Step 6 do plano. NÃO preencher por Claude.
pub fn score(c: &Candidate, s: &WorldState) -> f64 {
    todo!("HANDS-ON: implementar conforme spec §2 (ver plano Task 5 Step 6)")
}

pub fn decide(s: &WorldState) -> Option<Candidate> {
    todo!("HANDS-ON: argmax sobre candidates() por score, empate Rest>Deposit>Gather, None se melhor score <= 0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};

    // Mundo de teste: um recurso nível 1 em (2,0), um banco em (5,5).
    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1 }],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) } },
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) } },
            ],
        )
    }

    // Constrói um WorldState com hp_frac e fullness pedidos (max_hp=100, inv_max=100).
    fn state<'a>(k: &'a Knowledge, hp: i32, inv_count: u32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState { hp, max_hp: 100, level: 1, pos, inv_count, inv_max: 100, knowledge: k }
    }

    // ---- score (HANDS-ON: o usuário implementa até estes passarem) ----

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
        // hp_frac 0.35 → exatamente 0.5 (empata com Gather)
        assert!((score(&Candidate::Rest, &state(&k, 35, 0, (0, 0))) - 0.5).abs() < 1e-9);
        // hp_frac 0.20 → acima de 0.5 (Rest urgente)
        assert!(score(&Candidate::Rest, &state(&k, 20, 0, (0, 0))) > 0.5);
        // hp_frac 0.90 → abaixo de 0.5
        assert!(score(&Candidate::Rest, &state(&k, 90, 0, (0, 0))) < 0.5);
    }

    #[test]
    fn score_deposit_crosses_baseline_at_80_percent_full() {
        let k = world();
        assert!((score(&Candidate::Deposit, &state(&k, 100, 80, (0, 0))) - 0.5).abs() < 1e-9);
        assert!(score(&Candidate::Deposit, &state(&k, 100, 95, (0, 0))) > 0.5);
        assert!(score(&Candidate::Deposit, &state(&k, 100, 10, (0, 0))) < 0.5);
    }

    // ---- decide (HANDS-ON) ----

    #[test]
    fn decide_gathers_when_healthy_and_empty() {
        let k = world();
        let s = state(&k, 90, 10, (0, 0)); // hp ok, inv baixo → Gather (0.5) vence
        assert_eq!(decide(&s), Some(Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) }));
    }

    #[test]
    fn decide_rests_when_hp_below_threshold() {
        let k = world();
        let s = state(&k, 20, 10, (0, 0)); // hp 20% → Rest (0.71) > Gather (0.5)
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_deposits_when_full() {
        let k = world();
        let s = state(&k, 90, 90, (0, 0)); // inv 90% → Deposit (0.75) > Gather (0.5)
        assert_eq!(decide(&s), Some(Candidate::Deposit));
    }

    #[test]
    fn decide_picks_more_extreme_when_both_urgent() {
        let k = world();
        // hp 20% (Rest 0.71) vs inv 95% (Deposit 0.94) → Deposit é mais extremo.
        let s = state(&k, 20, 95, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Deposit));
    }

    #[test]
    fn decide_tiebreak_prefers_rest_over_deposit_over_gather() {
        let k = world();
        // hp 20% e inv exatamente no mesmo "além do limiar" que Rest: força empate.
        // hp_frac 0.20 → Rest ramp_below = 0.5+0.5*((0.35-0.20)/0.35)=0.714...
        // fullness que dá Deposit 0.714: ramp_above=0.5+0.5*((f-0.8)/0.2)=0.714 → f=0.8857
        // Em vez de casar floats, testamos o empate puro em 0.5: hp 35% + inv 80% +
        // Gather 0.5 → três empatados em 0.5 → tiebreak escolhe Rest.
        let s = state(&k, 35, 80, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_none_when_idle() {
        // Sem recurso coletável (level 0 não alcança o copper nv1), hp cheio, inv vazio,
        // longe do banco. Rest=0, Deposit=0 (fullness 0), Gather ausente → None.
        let k = world();
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, knowledge: &k };
        assert_eq!(decide(&s), None);
    }

    // ---- candidates + next_step (Claude implementou; verde já) ----

    #[test]
    fn candidates_includes_gather_when_reachable() {
        let k = world();
        let s = state(&k, 100, 0, (0, 0));
        let cs = candidates(&s);
        assert!(cs.iter().any(|c| matches!(c, Candidate::Gather { .. })));
        assert!(cs.contains(&Candidate::Rest));
        assert!(cs.contains(&Candidate::Deposit)); // banco existe no world()
    }

    #[test]
    fn candidates_omits_gather_when_level_too_low() {
        let k = world();
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, knowledge: &k };
        assert!(!candidates(&s).iter().any(|c| matches!(c, Candidate::Gather { .. })));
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
