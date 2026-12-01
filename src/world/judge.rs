//! Confere uma luta REAL contra o simulador: repete a luta com os críticos do log e compara
//! vencedor, número de turnos e a vida de cada lado após cada turno. Puro: sem I/O.
//!
//! Rigoroso de propósito: qualquer linha que não seja um golpe, o começo ou o fim deixa a luta
//! "inconclusiva" — assim uma mensagem nova (de barreira, de veneno) é lida por gente antes de
//! a regra ser dada como certa.

use std::collections::BTreeMap;

use crate::models::{CombatStats, FightResult};
use crate::world::combat::simulate_trace;
use crate::world::effects::mob_effects;
use crate::world::models::Monster;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Match,
    Differ(String),
    Inconclusive(String),
}

// O que as linhas de golpe de UM turno dizem.
#[derive(Default)]
struct Turn {
    crit: bool,
    my_hp: Option<i32>,
    mob_hp: Option<i32>,
}

// "Turn N: <eu> used <el> attack and dealt D damage[ (Critical strike)]. <mob> HP: a/b"
// "Turn N: <mob> used <el> attack against <eu> and dealt D damage[...]. <eu> HP: a/b"
// Devolve (turno, o golpe é meu, crítico, vida do alvo).
fn attack_line(line: &str, me: &str, mob: &str) -> Option<(i32, bool, bool, i32)> {
    let (turn, body) = line.strip_prefix("Turn ")?.split_once(": ")?;
    let turn = turn.parse().ok()?;
    let (mine, rest) = match body.strip_prefix(me).and_then(|r| r.strip_prefix(" used ")) {
        Some(rest) => (true, rest),
        None => (false, body.strip_prefix(mob)?.strip_prefix(" used ")?),
    };
    let (element, rest) = rest.split_once(" attack ")?;
    if !["fire", "earth", "water", "air"].contains(&element) {
        return None;
    }
    let rest = if mine { rest } else { rest.strip_prefix("against ")?.strip_prefix(me)?.strip_prefix(' ')? };
    let (dealt, rest) = rest.strip_prefix("and dealt ")?.split_once(" damage")?;
    dealt.parse::<i32>().ok()?;
    let (crit, rest) = match rest.strip_prefix(" (Critical strike)") {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let target = if mine { mob } else { me };
    let (hp, _max) = rest.strip_prefix(". ")?.strip_prefix(target)?.strip_prefix(" HP: ")?.split_once('/')?;
    Some((turn, mine, crit, hp.parse().ok()?))
}

// "Fight start: <eu> HP: a/b vs <mob> HP: c/d" → (a, c).
fn start_line(line: &str, me: &str, mob: &str) -> Option<(i32, i32)> {
    let rest = line.strip_prefix("Fight start: ")?.strip_prefix(me)?.strip_prefix(" HP: ")?;
    let (mine, rest) = rest.split_once(" vs ")?;
    let theirs = rest.strip_prefix(mob)?.strip_prefix(" HP: ")?;
    Some((mine.split_once('/')?.0.parse().ok()?, theirs.split_once('/')?.0.parse().ok()?))
}

/// `me` são os atributos ANTES da luta; `unmodeled`, os efeitos de item que o simulador ignora.
// PERF: uma passada pelo log (≤ ~100 linhas) e uma simulação; roda 1x por luta com efeito.
pub fn judge(me: &CombatStats, mob: &Monster, my_name: &str, fight: &FightResult, unmodeled: &[String]) -> Verdict {
    use Verdict::{Differ, Inconclusive, Match};
    if !unmodeled.is_empty() {
        return Inconclusive(format!("efeitos do personagem sem modelo: {}", unmodeled.join(", ")));
    }
    if mob_effects(mob).is_none() {
        return Inconclusive("o monstro tem efeito sem modelo".to_string());
    }
    let mut turns: BTreeMap<i32, Turn> = BTreeMap::new();
    let mut started = false;
    for line in &fight.logs {
        if line.starts_with("Fight start: ") {
            match start_line(line, my_name, &mob.name) {
                Some((mine, theirs)) if mine == me.hp && theirs == mob.hp => started = true,
                Some(_) => return Inconclusive(format!("vida inicial diferente da conhecida: {line}")),
                None => return Inconclusive(format!("linha não entendida: {line}")),
            }
        } else if !line.starts_with("Fight result: ") {
            let Some((n, mine, crit, hp)) = attack_line(line, my_name, &mob.name) else {
                return Inconclusive(format!("linha não entendida: {line}"));
            };
            let turn = turns.entry(n).or_default();
            turn.crit |= crit;
            if mine { turn.mob_hp = Some(hp) } else { turn.my_hp = Some(hp) }
        }
    }
    if !started {
        return Inconclusive("sem a linha de começo da luta".to_string());
    }

    // Um crítico por golpe, na ordem dos turnos: a n-ésima chamada é o turno n (só o último
    // turno pode não ter golpe — morte por veneno antes de atacar).
    let mut hits = 0;
    let (sim, trace) = simulate_trace(me, mob, |_| {
        hits += 1;
        turns.get(&hits).is_some_and(|t| t.crit)
    });

    let won = fight.result == "win";
    if sim.win != won {
        return Differ(format!("vencedor: previ {}, o jogo deu {}", if sim.win { "vitória" } else { "derrota" }, fight.result));
    }
    if sim.turns != fight.turns {
        return Differ(format!("duração: previ {} turnos, o jogo deu {}", sim.turns, fight.turns));
    }
    for (i, &(my_hp, mob_hp)) in trace.iter().enumerate() {
        let n = i as i32 + 1;
        let Some(turn) = turns.get(&n) else {
            if n == sim.turns && hits < sim.turns {
                continue;
            }
            return Inconclusive(format!("turno {n} sem linha no log"));
        };
        if turn.mob_hp.is_some_and(|hp| hp != mob_hp) || turn.my_hp.is_some_and(|hp| hp != my_hp) {
            return Differ(format!(
                "turno {n}: previ eu {my_hp} / monstro {mob_hp}, o jogo deu eu {:?} / monstro {:?}",
                turn.my_hp, turn.mob_hp
            ));
        }
    }
    Match
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::Effect;
    use serde_json::Value;

    fn fight(result: &str, turns: i32, logs: Vec<String>) -> FightResult {
        FightResult { result: result.into(), turns, opponent: "m".into(), logs, characters: vec![] }
    }

    #[test]
    fn every_captured_real_fight_matches() {
        let raw = include_str!("../../tests/fixtures/real_fights.jsonl");
        let mut n = 0;
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).unwrap();
            let i = |k: &str| v["stats"][k].as_i64().unwrap() as i32;
            let me = CombatStats {
                attack: [i("attack_fire"), i("attack_earth"), i("attack_water"), i("attack_air")],
                res: [i("res_fire"), i("res_earth"), i("res_water"), i("res_air")],
                hp: i("hp"), max_hp: i("max_hp"), dmg: i("dmg"),
                dmg_el: [i("dmg_fire"), i("dmg_earth"), i("dmg_water"), i("dmg_air")],
                crit: i("critical_strike"), initiative: i("initiative"), ..Default::default()
            };
            let mob: Monster = serde_json::from_value(v["monster"].clone()).unwrap();
            let logs: Vec<String> = v["logs"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().into()).collect();
            let name = logs[0].strip_prefix("Fight start: ").unwrap().split(" HP:").next().unwrap().to_string();
            let f = fight(v["result"].as_str().unwrap(), v["turns"].as_i64().unwrap() as i32, logs);
            assert_eq!(judge(&me, &mob, &name, &f, &[]), Verdict::Match, "luta #{n}");
            n += 1;
        }
        assert!(n > 80, "só {n} lutas");
    }

    fn mob(hp: i32, atk: i32, effects: &[(&str, i32)]) -> Monster {
        Monster {
            code: "m".into(), name: "Slime Rei".into(), level: 1, hp, attack_fire: atk, attack_earth: 0, attack_water: 0,
            attack_air: 0, res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, critical_strike: 0, initiative: 0,
            effects: effects.iter().map(|(c, v)| Effect { code: c.to_string(), value: *v }).collect(),
            min_gold: 0, max_gold: 0, drops: vec![],
        }
    }

    fn me(hp: i32, atk: i32) -> CombatStats {
        CombatStats { attack: [atk, 0, 0, 0], hp, max_hp: hp, initiative: 1, ..Default::default() }
    }

    // O log que o jogo daria se as leituras estivessem certas (formato das lutas reais).
    fn log_of(me: &CombatStats, m: &Monster) -> FightResult {
        let (sim, trace) = simulate_trace(me, m, |_| false);
        let mut logs = vec![format!("Fight start: Ana HP: {}/{} vs {} HP: {}/{}", me.hp, me.max_hp, m.name, m.hp, m.hp)];
        for (i, (mine_hp, mob_hp)) in trace.iter().enumerate() {
            let turn = i + 1;
            logs.push(if i % 2 == 0 {
                format!("Turn {turn}: Ana used fire attack and dealt {} damage. {} HP: {mob_hp}/{}", me.attack[0], m.name, m.hp)
            } else {
                format!("Turn {turn}: {} used fire attack against Ana and dealt {} damage. Ana HP: {mine_hp}/{}", m.name, m.attack_fire, me.max_hp)
            });
        }
        let result = if sim.win { "win" } else { "loss" };
        let (a, b) = *trace.last().unwrap();
        logs.push(format!("Fight result: {result}. Ana HP: {a}/{} vs {} HP: {b}/{}", me.max_hp, m.name, m.hp));
        fight(result, sim.turns, logs)
    }

    #[test]
    fn a_synthetic_barrier_log_matches() {
        let (m, b) = (me(100, 10), mob(60, 5, &[("barrier", 25)]));
        assert_eq!(judge(&m, &b, "Ana", &log_of(&m, &b), &[]), Verdict::Match);
    }

    #[test]
    fn one_wrong_hp_differs_and_names_the_turn() {
        let (m, b) = (me(100, 10), mob(60, 5, &[("barrier", 25)]));
        let mut f = log_of(&m, &b);
        // Turno 7: o golpe que passa a barreira. O jogo "diz" que sobrou outra vida.
        f.logs[7] = f.logs[7].replace("HP: 50/60", "HP: 45/60");
        match judge(&m, &b, "Ana", &f, &[]) {
            Verdict::Differ(why) => assert!(why.contains("turno 7"), "{why}"),
            other => panic!("{other:?}"),
        }
        // Contagem de turnos ou vencedor diferentes também.
        let mut f = log_of(&m, &b);
        f.result = "loss".into();
        assert!(matches!(judge(&m, &b, "Ana", &f, &[]), Verdict::Differ(_)));
    }

    #[test]
    fn an_unknown_line_is_inconclusive() {
        let (m, b) = (me(100, 10), mob(60, 5, &[("barrier", 25)]));
        for strange in [
            "Turn 3: Slime Rei gains a barrier of 25 HP.".to_string(),
            "Turn 1: Ana used fire attack and dealt 10 damage (barrier). Slime Rei HP: 60/60".to_string(),
        ] {
            let mut f = log_of(&m, &b);
            f.logs.insert(2, strange.clone());
            assert!(matches!(judge(&m, &b, "Ana", &f, &[]), Verdict::Inconclusive(_)), "{strange}");
        }
        // Um turno sem linha nenhuma também não dá para conferir.
        let mut f = log_of(&m, &b);
        f.logs.remove(3);
        assert!(matches!(judge(&m, &b, "Ana", &f, &[]), Verdict::Inconclusive(_)));
    }

    #[test]
    fn an_unmodeled_character_effect_or_monster_effect_is_inconclusive() {
        let (m, b) = (me(100, 10), mob(60, 5, &[("barrier", 25)]));
        let f = log_of(&m, &b);
        assert!(matches!(judge(&m, &b, "Ana", &f, &["restore".into()]), Verdict::Inconclusive(_)));
        let burning = mob(60, 5, &[("burn", 5)]);
        assert!(matches!(judge(&m, &burning, "Ana", &f, &[]), Verdict::Inconclusive(_)));
        // HP inicial diferente do que se conhecia (algum bônus): não dá para culpar a regra.
        assert!(matches!(judge(&me(90, 10), &b, "Ana", &f, &[]), Verdict::Inconclusive(_)));
    }

    #[test]
    fn a_lost_fight_can_match() {
        let (m, b) = (me(20, 10), mob(1000, 5, &[("poison", 15)]));
        let f = log_of(&m, &b);
        assert_eq!(f.result, "loss");
        // O veneno mata no começo do meu turno: esse turno não tem golpe no log real nem aqui.
        let mut f = f;
        let last = f.logs.len() - 2;
        f.logs.remove(last);
        assert_eq!(judge(&m, &b, "Ana", &f, &[]), Verdict::Match);
    }
}
