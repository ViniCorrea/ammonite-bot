//! Confere uma luta REAL contra o simulador: repete a luta com os críticos do log e compara
//! vencedor, número de turnos e a vida de cada lado após cada turno. Puro: sem I/O.
//!
//! Rigoroso de propósito: qualquer linha que não seja um golpe, o começo ou o fim deixa a luta
//! "inconclusiva" — assim uma mensagem nova (de barreira, de veneno) é lida por gente antes de
//! a regra ser dada como certa.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::gear::Slot;
use crate::models::{Character, CombatStats, FightResult};
use crate::world::combat::simulate_trace;
use crate::world::effects::{effects_of, mob_effects, unmodeled_character_effects, CombatEffect, Status};
use crate::world::knowledge::Knowledge;
use crate::world::models::{Item, Monster};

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

/// Onde vão as lutas que não bateram ou não puderam ser julgadas. Nos testes, um diretório
/// temporário (como o log).
pub fn effects_log_dir() -> PathBuf {
    if cfg!(test) { std::env::temp_dir().join("artifactsmmo-test-effects") } else { PathBuf::from("logs/effects") }
}

/// Os itens equipados (um por slot ocupado).
pub fn equipped<'k>(k: &'k Knowledge, c: &Character) -> Vec<&'k Item> {
    let loadout = c.loadout();
    Slot::ALL.iter().filter_map(|s| k.item(loadout.get(*s))).collect()
}

/// Atributos do personagem como o simulador os vê, COM o antídoto equipado (provado ou não:
/// aqui é para conferir o que aconteceu, não para decidir).
pub fn fight_stats(k: &Knowledge, c: &Character) -> CombatStats {
    let antidote = [(&c.utility1_slot, c.utility1_slot_quantity), (&c.utility2_slot, c.utility2_slot_quantity)]
        .into_iter()
        .filter(|(_, uses)| *uses > 0)
        .find_map(|(code, uses)| {
            let e = k.item(code)?.effects.iter().find(|e| e.code == "antipoison")?;
            Some((e.value, uses))
        });
    let (antipoison, antipoison_uses) = antidote.unwrap_or((0, 0));
    CombatStats { antipoison, antipoison_uses, ..c.combat_stats() }
}

/// Julga uma luta real e atualiza o estado dos efeitos. `before` é o personagem ANTES da luta.
/// `None` quando a luta não envolveu efeito modelado nenhum.
///
/// Só um efeito não provado por vez pode ser julgado (senão não se sabe de quem é a culpa).
/// Bateu → ele fica confiável. Divergiu → ele é recusado; sem nenhum por provar, TODOS os
/// envolvidos são recusados (o jogo mudou uma regra).
// PERF: roda 1x por luta com efeito; a escrita em disco é rara (só o que não bateu).
pub fn apply_fight(k: &Knowledge, before: &Character, fight: &FightResult, log_dir: &Path) -> Option<Verdict> {
    let mob = k.monster(&fight.opponent)?;
    let fx = mob_effects(mob)?;
    let stats = fight_stats(k, before);
    let mut involved: Vec<CombatEffect> = effects_of(fx).collect();
    if fx.poison > 0 && stats.antipoison > 0 {
        involved.push(CombatEffect::Antipoison);
    }
    if involved.is_empty() {
        return None;
    }
    let book = k.effects();
    let unproven: Vec<CombatEffect> =
        involved.iter().copied().filter(|e| book.status(*e) == Status::Unproven).collect();
    let unmodeled = unmodeled_character_effects(&equipped(k, before));
    let mut verdict = judge(&stats, mob, &before.name, fight, &unmodeled);
    if unproven.len() > 1 && !matches!(verdict, Verdict::Inconclusive(_)) {
        verdict = Verdict::Inconclusive("mais de um efeito por provar na mesma luta".to_string());
    }
    let names = |list: &[CombatEffect]| list.iter().map(|e| e.code()).collect::<Vec<_>>().join("+");
    match &verdict {
        Verdict::Match => {
            if let [only] = unproven[..] {
                book.set(only, Status::Trusted);
                crate::live_log::log_line(&format!("efeitos: {} PROVADO — a luta contra {} bateu com o simulador", only.code(), mob.code));
            }
        }
        Verdict::Differ(why) => {
            let blamed = if unproven.is_empty() { involved.clone() } else { unproven.clone() };
            for effect in &blamed {
                book.set(*effect, Status::Refused);
            }
            let file = save_fight(log_dir, before, &stats, fight, &verdict);
            crate::live_log::log_line(&format!("efeitos: {} RECUSADO — {why} (luta: {file})", names(&blamed)));
        }
        Verdict::Inconclusive(why) => {
            let file = save_fight(log_dir, before, &stats, fight, &verdict);
            crate::live_log::log_line(&format!("efeitos: {} sem veredito — {why} (luta: {file})", names(&involved)));
        }
    }
    Some(verdict)
}

// Grava a luta inteira para virar teste. Devolve o caminho, ou por que não deu.
fn save_fight(dir: &Path, before: &Character, me: &CombatStats, fight: &FightResult, verdict: &Verdict) -> String {
    let path = dir.join(format!("{}-{}.json", chrono::Utc::now().timestamp_millis(), fight.opponent));
    let body = serde_json::json!({
        "verdict": format!("{verdict:?}"),
        "character": before.name,
        "stats": {
            "attack": me.attack, "res": me.res, "hp": me.hp, "max_hp": me.max_hp, "dmg": me.dmg,
            "dmg_el": me.dmg_el, "crit": me.crit, "initiative": me.initiative,
            "antipoison": me.antipoison, "antipoison_uses": me.antipoison_uses,
        },
        "opponent": fight.opponent, "result": fight.result, "turns": fight.turns, "logs": fight.logs,
    });
    let saved = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, body.to_string()));
    match saved {
        Ok(()) => path.display().to_string(),
        Err(e) => format!("não gravada: {e}"),
    }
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

    // ---- aplicar o veredito ----

    use crate::models::Character;
    use crate::world::effects::{CombatEffect, Status};
    use crate::world::knowledge::Knowledge;

    fn world(effects: &[(&str, i32)]) -> (Knowledge, Monster) {
        let m = mob(60, 5, effects);
        let antidote = serde_json::from_value(serde_json::json!({
            "code": "antidote", "name": "a", "level": 1, "type": "utility", "subtype": "potion",
            "effects": [{"code": "antipoison", "value": 3}]
        })).unwrap();
        (Knowledge::build(vec![], vec![], vec![m.clone()], vec![antidote]), m)
    }

    fn ana() -> Character {
        Character { name: "Ana".into(), hp: 100, max_hp: 100, attack_fire: 10, initiative: 1, ..Default::default() }
    }

    // Log que o jogo daria para `ana` contra o monstro, e uma versão com uma vida errada.
    fn logs_for(m: &Monster) -> (FightResult, FightResult) {
        let good = FightResult { opponent: "m".into(), ..log_of(&me(100, 10), m) };
        let mut bad = good.clone();
        let line = bad.logs[1].clone();
        bad.logs[1] = format!("{}{}", line.split("HP: ").next().unwrap(), "HP: 1/60");
        (good, bad)
    }

    fn statuses(k: &Knowledge) -> (Status, Status) {
        (k.effects().status(CombatEffect::Barrier), k.effects().status(CombatEffect::Poison))
    }

    #[test]
    fn a_match_trusts_and_a_difference_refuses_the_one_unproven_effect() {
        use Status::{Refused, Trusted, Unproven};
        let dir = tempfile::tempdir().unwrap();
        let (k, m) = world(&[("barrier", 25)]);
        let (good, bad) = logs_for(&m);
        assert_eq!(apply_fight(&k, &ana(), &good, dir.path()), Some(Verdict::Match));
        assert_eq!(statuses(&k), (Trusted, Unproven));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "o que bate não é guardado");
        // Um efeito já confiável que passa a divergir (o jogo mudou) é recusado.
        assert!(matches!(apply_fight(&k, &ana(), &bad, dir.path()), Some(Verdict::Differ(_))));
        assert_eq!(statuses(&k).0, Refused);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        // Recusado não volta sozinho por uma luta que bate.
        apply_fight(&k, &ana(), &good, dir.path());
        assert_eq!(statuses(&k).0, Refused);
    }

    #[test]
    fn two_unproven_effects_or_a_strange_line_change_nothing_and_keep_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let (k, m) = world(&[("barrier", 25), ("poison", 1)]);
        let (good, _) = logs_for(&m);
        assert!(matches!(apply_fight(&k, &ana(), &good, dir.path()), Some(Verdict::Inconclusive(_))));
        assert_eq!(statuses(&k), (Status::Unproven, Status::Unproven));
        let (k, m) = world(&[("barrier", 25)]);
        let (mut good, _) = logs_for(&m);
        good.logs.insert(1, "Turn 1: Slime Rei gains a barrier.".into());
        assert!(matches!(apply_fight(&k, &ana(), &good, dir.path()), Some(Verdict::Inconclusive(_))));
        assert_eq!(statuses(&k).0, Status::Unproven);
        let saved: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
        assert!(saved.iter().any(|s| s.contains("gains a barrier") && s.contains("\"attack\"")), "{saved:?}");
    }

    #[test]
    fn an_equipped_unproven_antidote_counts_as_a_second_effect() {
        let (k, m) = world(&[("poison", 4)]);
        let mut c = ana();
        c.utility1_slot = "antidote".into();
        c.utility1_slot_quantity = 5;
        let with_antidote = CombatStats { antipoison: 3, antipoison_uses: 5, ..me(100, 10) };
        let fight = FightResult { opponent: "m".into(), ..log_of(&with_antidote, &m) };
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(apply_fight(&k, &c, &fight, dir.path()), Some(Verdict::Inconclusive(_))));
        // Com o veneno já provado, a mesma luta prova o antídoto.
        k.effects().set(CombatEffect::Poison, Status::Trusted);
        assert_eq!(apply_fight(&k, &c, &fight, dir.path()), Some(Verdict::Match));
        assert_eq!(k.effects().status(CombatEffect::Antipoison), Status::Trusted);
    }

    #[test]
    fn a_lost_but_matching_fight_trusts_the_effect() {
        let (k, _) = world(&[("poison", 15)]);
        let m = k.monster("m").unwrap().clone();
        let weak = Character { hp: 20, max_hp: 20, ..ana() };
        let f = FightResult { opponent: "m".into(), ..log_of(&me(20, 10), &m) };
        assert_eq!(f.result, "loss");
        assert_eq!(apply_fight(&k, &weak, &f, tempfile::tempdir().unwrap().path()), Some(Verdict::Match));
        assert_eq!(k.effects().status(CombatEffect::Poison), Status::Trusted);
    }

    #[test]
    fn fights_without_effects_are_ignored_and_a_failed_write_still_applies_the_verdict() {
        let (k, m) = world(&[]);
        let (good, _) = logs_for(&m);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(apply_fight(&k, &ana(), &good, dir.path()), None);

        let (k, m) = world(&[("barrier", 25)]);
        let (_, bad) = logs_for(&m);
        let not_a_dir = dir.path().join("arquivo");
        std::fs::write(&not_a_dir, "x").unwrap();
        assert!(matches!(apply_fight(&k, &ana(), &bad, &not_a_dir), Some(Verdict::Differ(_))));
        assert_eq!(statuses(&k).0, Status::Refused);
    }
}
