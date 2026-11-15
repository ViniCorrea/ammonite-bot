use crate::models::CombatStats;
use crate::world::models::Monster;

// Previsão de uma luta (função pura, sem RNG, sem rede). v1 conservador:
// ignora crítico/haste/iniciativa exata (subestima meu dano → erra para o seguro).
pub struct Outcome {
    pub win: bool,
    pub hp_final: i32, // HP previsto ao fim (0 se perco)
    pub turns: i32,    // turnos até matar o monstro (turns_to_kill)
}

// Redução de dano por resistência — v1 CALIBRÁVEL. A skill combat.md é qualitativa
// ("redução percentual pela resistência"); esta fórmula linear é a hipótese v1, a
// ajustar contra o log real de um FightData (turns/final_hp).
// PERF: aritmética escalar O(1), zero alocação.
fn dmg(attack: i32, res: i32) -> i32 {
    (attack as f64 * (1.0 - res as f64 / 100.0)).round().max(0.0) as i32
}

// Miolo conceitual da fatia: dado meus stats e um monstro, decide se a luta é
// vencível e prevê o HP final — função pura, base para o gate de combate no L1/L2.
pub fn estimate_fight(me: &CombatStats, mob: &Monster) -> Outcome {
    let mob_attack = [mob.attack_fire, mob.attack_earth, mob.attack_water, mob.attack_air];
    let mob_res = [mob.res_fire, mob.res_earth, mob.res_water, mob.res_air];

    // Dano por turno em cada direção = soma elemento a elemento.
    // PERF: dois folds sobre 4 elementos fixos — O(1), stack-only, zero alocação.
    // Anotado por convenção; nada a otimizar (bot I/O-bound pelo cooldown).
    let dano_meu: i32 = (0..4).map(|e| dmg(me.attack[e], mob_res[e])).sum();
    let dano_dele: i32 = (0..4).map(|e| dmg(mob_attack[e], me.res[e])).sum();

    // Guard de divisão por zero: sem dano, não mato (turns_to_kill = ∞ → não vence).
    // Cobre os stats-default (tudo 0) que mantêm os testes antigos verdes.
    // hp_final=0 (não me.hp): dano_meu==0 não implica dano_dele==0 — se o mob me
    // acerta, é derrota real, não "fight ileso" (ramo assimétrico, ver regressão abaixo).
    if dano_meu == 0 {
        return Outcome { win: false, hp_final: 0, turns: 0 };
    }
    // ceil(a/b) com inteiros positivos = (a + b - 1) / b.
    let turns_to_kill = (mob.hp + dano_meu - 1) / dano_meu;
    let turns_to_die = if dano_dele == 0 { i32::MAX } else { (me.hp + dano_dele - 1) / dano_dele };

    let win = turns_to_kill <= turns_to_die && turns_to_kill <= 100;
    // Vitória: apanho em cada turno ANTES do golpe fatal → (turns_to_kill - 1) vezes
    // (aproximação de iniciativa: assumo que ataco primeiro — ver limitação no spec).
    let hp_final = if win { me.hp - dano_dele * (turns_to_kill - 1) } else { 0 };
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
        CombatStats { attack: atk, res, hp }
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
}
