// Calibração do simulador de combate contra lutas REAIS capturadas da API
// (tests/fixtures/real_fights.jsonl — autocontido: nunca lê logs/ nem a rede).
// Cada linha: stats do personagem (HP = HP antes da luta), entrada do catálogo
// do monstro, e o resultado real (turns, final_hp, result, logs).
use artifactsmmo_bot::models::CombatStats;
use artifactsmmo_bot::world::combat::{estimate_fight, simulate_log, simulate_with, strike_damage, Rng};
use artifactsmmo_bot::world::models::Monster;
use serde_json::Value;

struct RealFight {
    idx: usize,
    stats: CombatStats,
    mob: Monster,
    turns: i32,
    final_hp: i32,
    win: bool,
    logs: Vec<String>,
}

fn i(v: &Value, k: &str) -> i32 {
    v[k].as_i64().unwrap_or_else(|| panic!("campo {k} ausente")) as i32
}

// PERF: fixture lida/parseada uma vez por teste (93 linhas, ~200 KB) — irrelevante.
fn load() -> Vec<RealFight> {
    let raw = include_str!("fixtures/real_fights.jsonl");
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(idx, l)| {
            let v: Value = serde_json::from_str(l).expect("linha JSON válida");
            let s = &v["stats"];
            // Ordem dos elementos no CombatStats: [fire, earth, water, air].
            let stats = CombatStats {
                attack: [i(s, "attack_fire"), i(s, "attack_earth"), i(s, "attack_water"), i(s, "attack_air")],
                res: [i(s, "res_fire"), i(s, "res_earth"), i(s, "res_water"), i(s, "res_air")],
                hp: i(s, "hp"),
                dmg: i(s, "dmg"),
                dmg_el: [i(s, "dmg_fire"), i(s, "dmg_earth"), i(s, "dmg_water"), i(s, "dmg_air")],
                crit: i(s, "critical_strike"),
                initiative: i(s, "initiative"),
                max_hp: i(s, "max_hp"),
                antipoison: 0,
                antipoison_uses: 0,
            };
            let mob: Monster = serde_json::from_value(v["monster"].clone()).expect("monstro do catálogo");
            let logs = v["logs"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
            RealFight {
                idx,
                stats,
                mob,
                turns: i(&v, "turns"),
                final_hp: i(&v, "final_hp"),
                win: v["result"] == "win",
                logs,
            }
        })
        .collect()
}

// Dano de UM golpe do monstro em mim (sem crítico) — unidade da tolerância de HP.
fn monster_hit(me: &CombatStats, mob: &Monster) -> i32 {
    let atk = [mob.attack_fire, mob.attack_earth, mob.attack_water, mob.attack_air];
    let hit: f64 = (0..4).map(|e| atk[e] as f64 * (1.0 - me.res[e] as f64 / 100.0)).sum();
    (hit.round() as i32).max(1)
}

#[test]
fn calibration_fixture_is_present_and_nontrivial() {
    let fights = load();
    assert!(fights.len() >= 20, "fixture com {} lutas", fights.len());
}

// Turnos (1-based) marcados como crítico no log real: "... dealt N damage (Critical strike). ..."
fn crit_turns(logs: &[String]) -> Vec<i32> {
    logs.iter()
        .filter(|l| l.contains("(Critical strike)"))
        .filter_map(|l| l.strip_prefix("Turn ")?.split(':').next()?.parse().ok())
        .collect()
}

// Nome do personagem a partir de "Fight start: <nome> HP: ...".
fn my_name(logs: &[String]) -> &str {
    logs[0].strip_prefix("Fight start: ").and_then(|r| r.split(" HP:").next()).expect("linha de início")
}

#[test]
fn calibration_simulator_matches_real_fights() {
    let mut failures = Vec::new();
    for f in load() {
        let crits = crit_turns(&f.logs);
        let sim = if crits.is_empty() {
            // Sem crítico no log → modo determinístico: crítico desligado dos dois lados.
            let me = CombatStats { crit: 0, ..f.stats };
            let mob = Monster { critical_strike: 0, ..f.mob.clone() };
            simulate_log(&me, &mob, &mut Rng::new(1))
        } else {
            // Com crítico → replay: o sorteio do turno t devolve "crítico" sse o log o marcou.
            let mut turn = 0;
            simulate_with(&f.stats, &f.mob, |_mine| {
                turn += 1;
                crits.contains(&turn)
            })
        };
        let tol = monster_hit(&f.stats, &f.mob);
        if sim.turns != f.turns || (sim.final_hp - f.final_hp).abs() > tol || sim.win != f.win {
            failures.push(format!(
                "luta #{} (crits {:?}): sim turns={} hp={} win={} | real turns={} hp={} win={} (tol ±{tol})",
                f.idx, crits, sim.turns, sim.final_hp, sim.win, f.turns, f.final_hp, f.win
            ));
        }
    }
    assert!(failures.is_empty(), "{} lutas divergem:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn calibration_fight_turns_counts_both_sides_actions() {
    // `fight.turns` da API == número de linhas "Turn N:" (ações dos DOIS lados).
    for f in load() {
        let n = f.logs.iter().filter(|l| l.starts_with("Turn ")).count() as i32;
        assert_eq!(n, f.turns, "luta #{}", f.idx);
    }
}

#[test]
fn calibration_per_hit_damage_matches_logs() {
    // Cada golpe logado (meu ou do monstro, com/sem crítico) bate com strike_damage.
    let mut checked = 0;
    for f in load() {
        let me = my_name(&f.logs).to_string();
        for l in f.logs.iter().filter(|l| l.starts_with("Turn ")) {
            let body = l.split_once(": ").unwrap().1;
            let mine = body.starts_with(&format!("{me} used"));
            let dealt: i32 = body.split("dealt ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
            let crit = l.contains("(Critical strike)");
            assert_eq!(strike_damage(&f.stats, &f.mob, mine, crit), dealt, "luta #{}: {l}", f.idx);
            checked += 1;
        }
    }
    assert!(checked > 300, "só {checked} golpes checados");
}

// Derrota SINTÉTICA (a fixture real só tem vitórias): um personagem fraco (1 earth, 10 HP,
// sem crítico) contra o MESMO monstro do catálogo da 1ª luta real (chicken: 60 HP, 4 water).
// Preciso de 60 golpes; ele me mata no 3º → derrota certa, sem depender de sorte. Marcada
// como sintética no idx (usize::MAX) para a mensagem de erro não confundir com uma luta real.
fn synthetic_loss(fights: &[RealFight]) -> RealFight {
    let base = &fights[0];
    let stats = CombatStats { attack: [0, 1, 0, 0], res: [0; 4], hp: 10, max_hp: 10, crit: 0, ..base.stats };
    RealFight { idx: usize::MAX, stats, mob: base.mob.clone(), turns: 0, final_hp: 0, win: false, logs: vec![] }
}

#[test]
fn calibration_no_real_fight_is_predicted_as_win_when_it_was_a_loss() {
    // Conservadorismo do estimador: nunca prever vitória onde a realidade foi derrota.
    // A fixture real só tem vitórias → o ramo de derrota é exercitado por um caso sintético
    // (ver synthetic_loss); as vitórias reais também precisam ser reconhecidas.
    let mut fights = load();
    let loss = synthetic_loss(&fights);
    // Sanidade do caso sintético: o simulador (calibrado) também o perde.
    assert!(!simulate_log(&loss.stats, &loss.mob, &mut Rng::new(1)).win, "caso sintético deveria ser derrota");
    fights.push(loss);
    let mut losses = 0;
    for f in fights {
        let o = estimate_fight(&f.stats, &f.mob);
        if !f.win {
            losses += 1;
            assert!(!o.win, "luta #{}: estimador previu vitória numa derrota", f.idx);
        } else {
            assert!(o.win, "luta #{}: vitória real não reconhecida", f.idx);
        }
    }
    assert!(losses >= 1, "nenhuma derrota exercitada");
}
