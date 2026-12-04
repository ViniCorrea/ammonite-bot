use crate::models::CombatStats;
use crate::world::effects::{mob_effects, MobEffects};
use crate::world::models::Monster;

// Previsão de uma luta (função pura, sem RNG, sem rede). Usa o dano ESPERADO por golpe
// (crítico entra como valor esperado, arredondado) e a ordem de ação por iniciativa;
// ignora haste/efeitos. `turns` aqui = golpes MEUS até matar (não ações totais).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub win: bool,
    pub hp_final: i32, // HP previsto ao fim (0 se perco)
    pub turns: i32,    // turnos até matar o monstro (turns_to_kill)
}

// ---- Pontos de calibração (Task 4 ajusta SÓ estes helpers) ----

// Dano de UM elemento num golpe: attack*(1+bônus/100)*(1-res/100), um único round no fim.
// Calibração (Task 9, 93 lutas): res do monstro 25% sobre 8 → 6 (exato); MINHA res 2% sobre
// 4 e 8 → 4 e 8 (3.92/7.84 sobem: exclui floor; round e ceil ainda empatam). dmg% não foi
// medido ao vivo (sem gear barata com dmg que gere fração discriminante).
// PERF: aritmética escalar O(1), zero alocação.
fn hit_damage(attack: i32, bonus: i32, res: i32) -> i32 {
    (attack as f64 * (1.0 + bonus as f64 / 100.0) * (1.0 - res as f64 / 100.0)).round().max(0.0) as i32
}

// Dano de um golpe crítico a partir do dano base. Calibrado (Task 4): todo crítico real
// logado foi 8 → 12 ("dealt 12 damage (Critical strike)"), ×1.5. Arredondamento do ×1.5
// sobre base ímpar NÃO é fixado pelos dados (8×1.5 é exato) — round é hipótese.
fn crit_damage(base: i32) -> i32 {
    (base as f64 * CRIT_MULT).round() as i32
}

const CRIT_MULT: f64 = 1.5;
// Limite do jogo: a luta acaba em 100 turnos (cada ação de um lado conta 1).
const MAX_TURNS: i32 = 100;

// Dano base (sem crítico) por golpe: soma dos 4 elementos.
fn strike(attack: [i32; 4], dmg: i32, dmg_el: [i32; 4], res: [i32; 4]) -> i32 {
    (0..4).map(|e| hit_damage(attack[e], dmg + dmg_el[e], res[e])).sum()
}

// Calibração: nas 32 lutas reais (init 100 vs Chicken 50) eu sempre agi no Turn 1.
// O desempate por HP máximo NÃO foi observado (nenhuma luta com iniciativa igual).
// Quem age primeiro: maior iniciativa; empate → maior HP máximo; empate total → eu.
// max_hp 0 (stats legados/default) é tratado como "desconhecido" → usa hp.
fn i_act_first(me: &CombatStats, mob: &Monster) -> bool {
    if me.initiative != mob.initiative {
        return me.initiative > mob.initiative;
    }
    let my_max = if me.max_hp == 0 { me.hp } else { me.max_hp };
    my_max >= mob.hp
}

// Dano esperado por golpe incluindo o valor esperado do crítico: 1 + 0.5*crit/100.
fn expected(base: i32, crit: i32) -> i32 {
    (base as f64 * (1.0 + (CRIT_MULT - 1.0) * crit.clamp(0, 100) as f64 / 100.0)).round() as i32
}

// ---- Gerador pseudoaleatório mínimo (xorshift64), sem dependências ----
// PERF: 3 xor/shifts por número; suficiente para Monte Carlo (não é criptográfico).
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        // Um passo de splitmix64 espalha sementes pequenas (1, 2, 7...) por todos os bits;
        // sem isso o 1º next_f64() de semente pequena sai ≈ 0 (bits altos zerados).
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        // xorshift trava em 0 → estado 0 vira constante não-nula.
        Rng(if z == 0 { 0x9E37_79B9_7F4A_7C15 } else { z })
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    // Uniforme em [0,1) usando os 53 bits altos.
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn roll(&mut self, pct: i32) -> bool {
        self.next_f64() * 100.0 < pct as f64
    }
}

// Resultado de UMA luta simulada (para calibração e Monte Carlo).
// ATENÇÃO: `SimLog.turns` conta ações TOTAIS (dos dois lados) — igual ao `fight.turns`
// da API (calibrado: = nº de linhas "Turn N:"). Já `Outcome.turns` conta só golpes MEUS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimLog {
    pub turns: i32,
    pub final_hp: i32,
    pub win: bool,
}

// Dano de UM golpe (meu se `mine`, senão do monstro em mim), com ou sem crítico.
// Fonte única do dano por golpe: o simulador e o teste de calibração (que compara com
// cada "dealt N damage" dos logs reais) usam esta mesma função.
// PERF: O(1), 4 elementos fixos; o simulador pré-computa os 4 valores uma vez por luta.
pub fn strike_damage(me: &CombatStats, mob: &Monster, mine: bool, crit: bool) -> i32 {
    let base = if mine {
        strike(me.attack, me.dmg, me.dmg_el, [mob.res_fire, mob.res_earth, mob.res_water, mob.res_air])
    } else {
        strike([mob.attack_fire, mob.attack_earth, mob.attack_water, mob.attack_air], 0, [0; 4], me.res)
    };
    if crit { crit_damage(base) } else { base }
}

// Simula uma luta sorteando crítico dos dois lados. Cada ação = 1 turno; cap de 100.
// Estourar o cap = não vence.
pub fn simulate_log(me: &CombatStats, mob: &Monster, rng: &mut Rng) -> SimLog {
    simulate_with(me, mob, |mine| rng.roll(if mine { me.crit } else { mob.critical_strike }))
}

// Núcleo do simulador com a decisão de crítico injetada: `is_crit(mine)` é chamado
// exatamente UMA vez por golpe, em ordem. simulate_log passa o RNG; a calibração passa um
// replay dos turnos marcados "(Critical strike)" no log real.
// Calibrado contra 32 lutas reais: turn order, contagem de turnos (ações dos dois lados),
// dano base e crítico batem exatamente. HP do monstro no log satura em 0 (overkill some).
// PERF: genérico (impl FnMut) → monomorfizado, closure inlinada; zero alocação.
pub fn simulate_with(me: &CombatStats, mob: &Monster, mut is_crit: impl FnMut(bool) -> bool) -> SimLog {
    let hits = hits(me, mob);
    run_fight(me, mob, |mine| hits[mine as usize][is_crit(mine) as usize], |_, _, _| {})
}

/// Como `simulate_with`, devolvendo também (minha vida, vida do monstro) após cada turno.
// PERF: um Vec de ≤ 100 pares; só para julgar uma luta real.
pub fn simulate_trace(me: &CombatStats, mob: &Monster, mut is_crit: impl FnMut(bool) -> bool) -> (SimLog, Vec<(i32, i32)>) {
    let hits = hits(me, mob);
    let mut trace = Vec::new();
    let log = run_fight(me, mob, |mine| hits[mine as usize][is_crit(mine) as usize], |a, b, _| trace.push((a.max(0), b.max(0))));
    (log, trace)
}

/// O que aconteceu num turno, para saber se um efeito chegou a agir.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    /// Dei um golpe neste turno.
    pub my_hit: bool,
    /// O veneno me tirou vida.
    pub ticked: bool,
    /// O antídoto gastou um uso.
    pub antidote: bool,
    /// A barreira do monstro foi refeita.
    pub refreshed: bool,
}

/// As marcas de cada turno de uma luta simulada.
// PERF: um Vec de ≤ 100 itens; só ao julgar uma luta ou escolher uma prova.
pub fn simulate_marks(me: &CombatStats, mob: &Monster, mut is_crit: impl FnMut(bool) -> bool) -> Vec<Marks> {
    let hits = hits(me, mob);
    let mut marks = Vec::new();
    run_fight(me, mob, |mine| hits[mine as usize][is_crit(mine) as usize], |_, _, m| marks.push(m));
    marks
}

// [de quem][crítico?] → dano de um golpe, calculado uma vez por luta.
fn hits(me: &CombatStats, mob: &Monster) -> [[i32; 2]; 2] {
    [false, true].map(|mine| [false, true].map(|crit| strike_damage(me, mob, mine, crit)))
}

// A luta, turno a turno, com os efeitos modelados (ver world::effects para as leituras).
// Sem efeitos é exatamente o laço calibrado de antes. Monstro com efeito desconhecido é
// simulado sem efeitos — quem decide se pode lutar é `Knowledge::allows`.
fn run_fight(
    me: &CombatStats,
    mob: &Monster,
    mut damage: impl FnMut(bool) -> i32,
    mut after_turn: impl FnMut(i32, i32, Marks),
) -> SimLog {
    let fx = mob_effects(mob).unwrap_or_default();
    let (mut my_hp, mut his_hp) = (me.hp, mob.hp);
    let mut my_turn = i_act_first(me, mob);
    let (mut barrier, mut poison, mut uses) = (fx.barrier, 0, me.antipoison_uses);
    let mut his_turns = 0;
    let mut turns = 0;
    while turns < MAX_TURNS && my_hp > 0 && his_hp > 0 {
        turns += 1;
        let mut marks = Marks::default();
        if my_turn {
            if poison > 0 {
                if uses > 0 && me.antipoison > 0 {
                    poison = (poison - me.antipoison).max(0);
                    uses -= 1;
                    marks.antidote = true;
                }
                marks.ticked = poison > 0;
                my_hp -= poison;
            }
            if my_hp > 0 {
                let dealt = damage(true);
                marks.my_hit = true;
                if barrier > 0 {
                    barrier = (barrier - dealt).max(0);
                } else {
                    his_hp -= dealt;
                }
            }
        } else {
            his_turns += 1;
            if his_turns == 1 {
                poison = fx.poison;
            }
            if fx.barrier > 0 && his_turns % 5 == 0 {
                barrier = fx.barrier;
                marks.refreshed = true;
            }
            my_hp -= damage(false);
        }
        after_turn(my_hp, his_hp, marks);
        my_turn = !my_turn;
    }
    let win = his_hp <= 0 && my_hp > 0;
    SimLog { turns, final_hp: my_hp.max(0), win }
}

// Fração de vitórias em `samples` lutas simuladas. Mesma semente → mesmo resultado.
// PERF: O(samples * turnos) sem alocação; roda no tempo "livre" do cooldown.
pub fn win_probability(me: &CombatStats, mob: &Monster, samples: u32, seed: u64) -> f64 {
    if samples == 0 {
        return 0.0;
    }
    let mut rng = Rng::new(seed);
    let wins = (0..samples).filter(|_| simulate_log(me, mob, &mut rng).win).count();
    wins as f64 / samples as f64
}

/// Quanto de uma luta eu venço: 1.0 se mato o monstro; senão a fração da vida dele que tiro
/// antes de cair. Serve para comparar equipamentos quando ainda não se vence (efeitos ignorados).
// PERF: aritmética O(1).
pub fn fight_progress(me: &CombatStats, mob: &Monster) -> f64 {
    if estimate_fight(me, mob).win {
        return 1.0;
    }
    let expect = |base: i32, crit: i32| base as f64 * (1.0 + (CRIT_MULT - 1.0) * crit.clamp(0, 100) as f64 / 100.0);
    let mine = expect(strike_damage(me, mob, true, false), me.crit);
    let his = expect(strike_damage(me, mob, false, false), mob.critical_strike);
    // Golpes meus antes de cair (o teto de turnos limita quem quase não apanha).
    let his_to_kill = if his <= 0.0 { f64::from(MAX_TURNS) } else { (me.hp as f64 / his).ceil() };
    let mine_before = if i_act_first(me, mob) { his_to_kill } else { his_to_kill - 1.0 };
    (mine_before.clamp(0.0, f64::from(MAX_TURNS / 2)) * mine / mob.hp.max(1) as f64).min(0.999)
}

// Miolo conceitual da fatia: dado meus stats e um monstro, decide se a luta é
// vencível e prevê o HP final — função pura, base para o gate de combate no L1/L2.
pub fn estimate_fight(me: &CombatStats, mob: &Monster) -> Outcome {
    let mob_attack = [mob.attack_fire, mob.attack_earth, mob.attack_water, mob.attack_air];
    let mob_res = [mob.res_fire, mob.res_earth, mob.res_water, mob.res_air];

    // Dano esperado por golpe em cada direção (bônus de dmg + valor esperado do crítico).
    // PERF: folds sobre 4 elementos fixos — O(1), stack-only, zero alocação.
    let dano_meu = expected(strike(me.attack, me.dmg, me.dmg_el, mob_res), me.crit);
    let dano_dele = expected(strike(mob_attack, 0, [0; 4], me.res), mob.critical_strike);

    // Guard de divisão por zero: sem dano, não mato (turns_to_kill = ∞ → não vence).
    // hp_final=0 (não me.hp): dano_meu==0 não implica dano_dele==0 — se o mob me
    // acerta, é derrota real, não "fight ileso".
    if dano_meu == 0 {
        return Outcome { win: false, hp_final: 0, turns: 0 };
    }
    // ceil(a/b) com inteiros positivos = (a + b - 1) / b.
    let turns_to_kill = (mob.hp + dano_meu - 1) / dano_meu;
    let turns_to_die = if dano_dele == 0 { i32::MAX } else { (me.hp + dano_dele - 1) / dano_dele };

    // Golpes que o monstro dá ANTES do meu golpe fatal: eu primeiro → kill-1; ele primeiro → kill.
    // Vitória exige que isso seja < turns_to_die. Cap: ações totais (as duas partes) <= 100.
    // Com efeitos a conta fechada não vale: roda a luta com o dano esperado de cada lado.
    if mob_effects(mob).unwrap_or_default() != MobEffects::default() {
        let mut mine = 0;
        let log = run_fight(me, mob, |m| {
            if m { mine += 1; dano_meu } else { dano_dele }
        }, |_, _, _| {});
        return Outcome { win: log.win, hp_final: if log.win { log.final_hp } else { 0 }, turns: mine };
    }

    let me_first = i_act_first(me, mob);
    let hits_taken = if me_first { turns_to_kill - 1 } else { turns_to_kill };
    let actions = turns_to_kill + hits_taken;
    let win = hits_taken < turns_to_die && actions <= MAX_TURNS;
    let hp_final = if win { me.hp - dano_dele * hits_taken } else { 0 };
    Outcome { win, hp_final, turns: turns_to_kill }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CombatStats;

    fn mob(hp: i32, atk: [i32; 4], res: [i32; 4]) -> Monster {
        Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: "m".into(), name: "m".into(), level: 1, hp,
            attack_fire: atk[0], attack_earth: atk[1], attack_water: atk[2], attack_air: atk[3],
            res_fire: res[0], res_earth: res[1], res_water: res[2], res_air: res[3],
            min_gold: 0, max_gold: 0, drops: vec![],
        }
    }
    fn me(hp: i32, atk: [i32; 4], res: [i32; 4]) -> CombatStats {
        CombatStats { attack: atk, res, hp, ..Default::default() }
    }

    #[test]
    fn clear_win_full_hp() {
        // Eu: 10 de fogo, 100 HP. Monstro: 20 HP, sem ataque, sem resistência.
        // dano_meu = 10 → mato em 2 turnos; dano_dele = 0 → nunca morro.
        let o = estimate_fight(&me(100, [10, 0, 0, 0], [0; 4]), &mob(20, [0; 4], [0; 4]));
        assert!(o.win);
        assert_eq!(o.turns, 2);
        assert_eq!(o.hp_final, 100); // dano_dele=0 → sem perda
    }

    #[test]
    fn clear_loss_when_outdamaged() {
        // Eu: 5 de fogo, 30 HP. Monstro: 100 HP, 20 de fogo, sem resist.
        // turns_to_kill = ceil(100/5)=20; turns_to_die = ceil(30/20)=2 → perco.
        let o = estimate_fight(&me(30, [5, 0, 0, 0], [0; 4]), &mob(100, [20, 0, 0, 0], [0; 4]));
        assert!(!o.win);
    }

    #[test]
    fn zero_damage_when_fully_resisted_is_a_loss() {
        // Monstro 100% resistente a fogo (res_fire=100) → dmg=0 → dano_meu=0 → não vence.
        // Cobre o guard de divisão por zero (sem ele: ceil(hp/0) → panic).
        let o = estimate_fight(&me(100, [50, 0, 0, 0], [0; 4]), &mob(50, [0; 4], [100, 0, 0, 0]));
        assert!(!o.win);
    }

    #[test]
    fn zero_damage_but_mob_hits_reports_death_not_full_hp() {
        // dano_meu==0 (100% resistido) MAS o mob me acerta → é derrota real, hp_final=0
        // (não me.hp). Cobre o ramo assimétrico que os outros testes de guard não pegam.
        let o = estimate_fight(&me(100, [50, 0, 0, 0], [0; 4]), &mob(50, [20, 0, 0, 0], [100, 0, 0, 0]));
        assert!(!o.win);
        assert_eq!(o.hp_final, 0);
    }

    #[test]
    fn default_stats_never_win() {
        // CombatStats::default() (tudo 0) → dano_meu=0 → não vence. É o que mantém
        // os testes de gather/rest/deposit inalterados quando Fight vira candidato.
        let o = estimate_fight(&CombatStats::default(), &mob(1, [0; 4], [0; 4]));
        assert!(!o.win);
    }

    #[test]
    fn boundary_kill_equals_die_is_a_win() {
        // turns_to_kill == turns_to_die → vitória (mato no mesmo turno em que morreria).
        // Eu: 10 atk, 20 HP. Monstro: 20 HP, 10 atk. Ambos ceil = 2. win = (2<=2).
        let o = estimate_fight(&me(20, [10, 0, 0, 0], [0; 4]), &mob(20, [10, 0, 0, 0], [0; 4]));
        assert!(o.win);
        // hp_final = 20 - 10*(2-1) = 10 (apanho 1 vez antes do golpe fatal).
        assert_eq!(o.hp_final, 10);
    }

    #[test]
    fn elemental_damage_sums_across_all_four() {
        // 5 em cada elemento vs res 0 → dano_meu = 20/turno. Monstro 20 HP → 1 turno.
        let o = estimate_fight(&me(100, [5, 5, 5, 5], [0; 4]), &mob(20, [0; 4], [0; 4]));
        assert_eq!(o.turns, 1);
        assert!(o.win);
    }

    // ---- efeitos: barreira, veneno, antídoto ----

    fn with_effects(m: Monster, list: &[(&str, i32)]) -> Monster {
        let effects = list.iter().map(|(c, v)| crate::world::models::Effect { code: c.to_string(), value: *v }).collect();
        Monster { effects, ..m }
    }

    // (minha vida, vida do monstro) após cada turno, sem críticos.
    fn trace(m: &CombatStats, b: &Monster) -> (SimLog, Vec<(i32, i32)>) {
        simulate_trace(m, b, |_| false)
    }

    #[test]
    fn barrier_absorbs_first_and_refreshes_on_the_monsters_fifth_turn() {
        let b = with_effects(mob(60, [5, 0, 0, 0], [0; 4]), &[("barrier", 25)]);
        let (log, t) = trace(&me(100, [10, 0, 0, 0], [0; 4]), &b);
        let mob_hp: Vec<i32> = t.iter().map(|x| x.1).collect();
        let mut want = vec![60; 6]; // 3 golpes na barreira (o excesso do 3º se perde)
        want.extend([50, 50]);
        want.extend([40; 8]); // refeita no 5º turno dele (turno 10): mais 3 golpes
        want.extend([30, 30]);
        want.extend([20; 8]); // refeita no 10º turno dele (turno 20)
        want.extend([10, 10, 0]);
        assert_eq!(mob_hp, want);
        assert_eq!((log.turns, log.win, log.final_hp), (29, true, 30));
    }

    #[test]
    fn barrier_excess_does_not_reach_hp() {
        let b = with_effects(mob(10, [0; 4], [0; 4]), &[("barrier", 1)]);
        let (_, t) = trace(&me(100, [50, 0, 0, 0], [0; 4]), &b);
        assert_eq!(t[0].1, 10);
    }

    #[test]
    fn poison_starts_on_the_monsters_first_turn_and_ticks_before_mine() {
        let b = with_effects(mob(30, [5, 0, 0, 0], [0; 4]), &[("poison", 7)]);
        let (log, t) = trace(&me(100, [10, 0, 0, 0], [0; 4]), &b);
        assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![100, 95, 88, 83, 76]);
        assert_eq!((log.turns, log.win, log.final_hp), (5, true, 76));
    }

    #[test]
    fn poison_can_kill_me() {
        let b = with_effects(mob(1000, [5, 0, 0, 0], [0; 4]), &[("poison", 15)]);
        // Iniciativa minha: o monstro de 1000 HP agiria primeiro no desempate por HP máximo.
        let m = CombatStats { initiative: 1, ..me(20, [10, 0, 0, 0], [0; 4]) };
        let (log, t) = trace(&m, &b);
        assert_eq!((log.turns, log.win, log.final_hp), (3, false, 0));
        assert_eq!(t[2], (0, 990), "morto pelo veneno antes de atacar");
    }

    #[test]
    fn antipoison_reduces_until_uses_run_out() {
        let b = with_effects(mob(40, [0; 4], [0; 4]), &[("poison", 10)]);
        let m = CombatStats { antipoison: 6, antipoison_uses: 1, ..me(100, [10, 0, 0, 0], [0; 4]) };
        let (log, t) = trace(&m, &b);
        assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![100, 100, 96, 96, 92, 92, 88]);
        assert!(log.win);
    }

    #[test]
    fn estimate_fight_agrees_with_the_simulator_when_nobody_crits() {
        let m = me(100, [10, 0, 0, 0], [0; 4]);
        for b in [
            with_effects(mob(60, [5, 0, 0, 0], [0; 4]), &[("barrier", 25)]),
            with_effects(mob(30, [5, 0, 0, 0], [0; 4]), &[("poison", 7)]),
            with_effects(mob(1000, [5, 0, 0, 0], [0; 4]), &[("poison", 15)]),
        ] {
            let (log, _) = trace(&m, &b);
            let out = estimate_fight(&m, &b);
            assert_eq!((out.win, out.hp_final), (log.win, if log.win { log.final_hp } else { 0 }), "{:?}", b.effects);
        }
    }

    #[test]
    fn an_unknown_effect_is_not_modeled() {
        use crate::world::effects::{mob_effects, MobEffects};
        let plain = mob(1, [0; 4], [0; 4]);
        assert_eq!(mob_effects(&plain), Some(MobEffects::default()));
        let both = with_effects(plain.clone(), &[("barrier", 100), ("poison", 20)]);
        assert_eq!(mob_effects(&both), Some(MobEffects { barrier: 100, poison: 20 }));
        assert_eq!(mob_effects(&with_effects(plain, &[("poison", 20), ("burn", 5)])), None);
    }

    #[test]
    fn fight_progress_is_the_share_of_the_monster_removed_before_dying() {
        // Eu ajo primeiro (100 ≥ 100): morro no 5º golpe dele, tendo dado 5 golpes de 10.
        let m = me(100, [10, 0, 0, 0], [0; 4]);
        assert!((fight_progress(&m, &mob(100, [20, 0, 0, 0], [0; 4])) - 0.5).abs() < 1e-9);
        assert_eq!(fight_progress(&m, &mob(20, [1, 0, 0, 0], [0; 4])), 1.0, "venço");
        assert_eq!(fight_progress(&CombatStats { hp: 10, ..Default::default() }, &mob(10, [1, 0, 0, 0], [0; 4])), 0.0);
    }

    fn mob_ci(hp: i32, atk: [i32; 4], crit: i32, init: i32) -> Monster {
        Monster { critical_strike: crit, initiative: init, ..mob(hp, atk, [0; 4]) }
    }

    #[test]
    fn dmg_bonus_scales_damage() {
        // attack 10 + dmg 50% vs res 0 → 15/turno; mob 30 HP → 2 turnos.
        let m = CombatStats { dmg: 50, ..me(100, [10, 0, 0, 0], [0; 4]) };
        let o = estimate_fight(&m, &mob(30, [0; 4], [0; 4]));
        assert_eq!(o.turns, 2);
        let o = estimate_fight(&m, &mob(31, [0; 4], [0; 4]));
        assert_eq!(o.turns, 3);
    }

    #[test]
    fn elemental_dmg_bonus_applies_only_to_its_element() {
        // dmg_el[1] (terra) +100% só afeta o ataque de terra: fogo 10 + terra 10*2 = 30.
        let m = CombatStats { dmg_el: [0, 100, 0, 0], ..me(100, [10, 10, 0, 0], [0; 4]) };
        assert_eq!(estimate_fight(&m, &mob(30, [0; 4], [0; 4])).turns, 1);
        assert_eq!(estimate_fight(&m, &mob(31, [0; 4], [0; 4])).turns, 2);
        // bônus de terra não toca um atacante só de fogo.
        let f = CombatStats { dmg_el: [0, 100, 0, 0], ..me(100, [10, 0, 0, 0], [0; 4]) };
        assert_eq!(estimate_fight(&f, &mob(30, [0; 4], [0; 4])).turns, 3);
    }

    #[test]
    fn crit_expected_value_raises_damage() {
        // crit 100% → esperado ×1.5: 10 → 15/turno; 30 HP → 2 turnos (sem crit: 3).
        let m = CombatStats { crit: 100, ..me(100, [10, 0, 0, 0], [0; 4]) };
        assert_eq!(estimate_fight(&m, &mob(30, [0; 4], [0; 4])).turns, 2);
        assert_eq!(estimate_fight(&me(100, [10, 0, 0, 0], [0; 4]), &mob(30, [0; 4], [0; 4])).turns, 3);
    }

    #[test]
    fn initiative_decides_who_hits_first_in_a_one_hit_race() {
        // Ambos matam em 1 golpe: quem age primeiro vence.
        let fast = CombatStats { initiative: 100, ..me(10, [100, 0, 0, 0], [0; 4]) };
        assert!(estimate_fight(&fast, &mob_ci(10, [100, 0, 0, 0], 0, 0)).win);
        let slow = CombatStats { initiative: 0, ..me(10, [100, 0, 0, 0], [0; 4]) };
        assert!(!estimate_fight(&slow, &mob_ci(10, [100, 0, 0, 0], 0, 100)).win);
    }

    #[test]
    fn win_probability_is_1_when_deterministic_win() {
        let p = win_probability(&me(100, [10, 0, 0, 0], [0; 4]), &mob(20, [0; 4], [0; 4]), 200, 1);
        assert_eq!(p, 1.0);
    }

    #[test]
    fn win_probability_is_0_when_deterministic_loss() {
        let p = win_probability(&me(10, [1, 0, 0, 0], [0; 4]), &mob(1000, [50, 0, 0, 0], [0; 4]), 200, 1);
        assert_eq!(p, 0.0);
    }

    fn crit_duel() -> (CombatStats, Monster) {
        (CombatStats { crit: 50, ..me(30, [10, 0, 0, 0], [0; 4]) }, mob_ci(25, [10, 0, 0, 0], 50, 0))
    }

    #[test]
    fn win_probability_between_0_and_1_with_crit_variance() {
        let (m, b) = crit_duel();
        let p = win_probability(&m, &b, 2000, 42);
        assert!(p > 0.0 && p < 1.0, "p = {p}");
    }

    #[test]
    fn rng_small_seeds_do_not_start_near_zero() {
        // Sem o passo splitmix64, Rng::new(1) dava 1º next_f64() ≈ 0 (crítico "garantido").
        for seed in 1..=8 {
            let x = Rng::new(seed).next_f64();
            assert!(x > 1e-3, "seed {seed}: 1º sorteio = {x}");
        }
    }

    #[test]
    fn different_seeds_can_give_different_win_probability() {
        let (m, b) = crit_duel();
        let ps: Vec<f64> = (1..=5).map(|s| win_probability(&m, &b, 50, s)).collect();
        assert!(ps.iter().any(|p| *p != ps[0]), "todas as sementes iguais: {ps:?}");
    }

    #[test]
    fn win_probability_is_reproducible_for_same_seed() {
        let (m, b) = crit_duel();
        assert_eq!(win_probability(&m, &b, 500, 7), win_probability(&m, &b, 500, 7));
    }
}
