//! A luta de prova: quando alguém consegue vencer (pela previsão) um monstro cujo efeito ainda
//! não foi provado, UM personagem vai lá, de vida cheia e com o equipamento que já usa, para o
//! bot conferir a regra. Uma por efeito por versão das regras (ver world::effects).

use crate::brain::step::Step;
use crate::client::GameError;
use crate::models::Character;
use crate::world::combat::{estimate_fight, simulate_marks, win_probability};
use crate::world::effects::{effects_of, mob_effects, unmodeled_character_effects, CombatEffect, Status};
use crate::world::judge::{equipped, exercised, fight_stats};
use crate::world::knowledge::{meets_bar, Knowledge, FIGHT_MC_SAMPLES, FIGHT_MC_SEED};
use crate::world::models::Monster;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofPlan {
    pub effect: CombatEffect,
    pub monster: String,
    pub tile: (i32, i32),
}

// O único efeito de monstro por provar (e ainda sem tentativa), se for exatamente um.
fn effect_to_prove(k: &Knowledge, mob: &Monster) -> Option<CombatEffect> {
    let book = k.effects();
    let mut open = effects_of(mob_effects(mob)?).filter(|e| book.status(*e) != Status::Trusted);
    let effect = open.next()?;
    (open.next().is_none() && book.status(effect) == Status::Unproven && !book.attempted(effect)).then_some(effect)
}

// Margem de `c` contra `mob` de vida cheia, se ele pode fazer a prova: (P(vitória), vida final).
// PERF: um estimate + 2×200 lutas de Monte Carlo, só para os poucos monstros com efeito por
// provar; o bot é I/O-bound pelo cooldown.
fn margin(k: &Knowledge, c: &Character, mob: &Monster, effect: CombatEffect) -> Option<(f64, f64)> {
    if c.inventory_max_items > 0 && c.room_count() >= c.inventory_max_items as u32 {
        return None;
    }
    if !unmodeled_character_effects(&equipped(k, c)).is_empty() {
        return None;
    }
    let mut stats = fight_stats(k, c);
    stats.hp = c.max_hp;
    // Antídoto por provar equipado seria um segundo efeito em jogo.
    let poisons = mob_effects(mob).is_some_and(|fx| fx.poison > 0);
    if poisons && stats.antipoison > 0 && k.effects().status(CombatEffect::Antipoison) != Status::Trusted {
        return None;
    }
    if !meets_bar(&stats, mob) {
        return None;
    }
    // A luta tem de fazer o efeito agir mesmo na versão mais curta plausível (todos os meus
    // golpes críticos, se tenho crítico): senão gastaria a única tentativa sem provar nada.
    if !exercised(effect, &simulate_marks(&stats, mob, |mine| mine && stats.crit > 0)) {
        return None;
    }
    let p = win_probability(&stats, mob, FIGHT_MC_SAMPLES, FIGHT_MC_SEED);
    let left = estimate_fight(&stats, mob).hp_final as f64 / stats.max_hp.max(1) as f64;
    Some((p, left))
}

/// A prova que cabe a `me` agora. `fleet` são os personagens que poderiam ir (inclusive `me` ou
/// não): se outro tem margem maior (empate: o primeiro nome), a vez é dele.
pub fn proof_for(k: &Knowledge, me: &Character, fleet: &[Character]) -> Option<ProofPlan> {
    // PERF: filtra e ordena o catálogo a cada tick; os com efeito são ~30. Ordem por nível para
    // a prova mais fácil vir primeiro (e ser determinística: o catálogo é um HashMap).
    let mut candidates: Vec<(&Monster, CombatEffect)> =
        k.monsters().filter(|m| !m.effects.is_empty()).filter_map(|m| effect_to_prove(k, m).map(|e| (m, e))).collect();
    candidates.sort_by(|a, b| a.0.level.cmp(&b.0.level).then_with(|| a.0.code.cmp(&b.0.code)));
    for (mob, effect) in candidates {
        let Some(&tile) = k.monster_tiles(&mob.code).iter().min_by_key(|(x, y)| (x - me.x).abs() + (y - me.y).abs()) else {
            continue;
        };
        let Some(mine) = margin(k, me, mob, effect) else { continue };
        let someone_better = fleet.iter().filter(|c| c.name != me.name).any(|c| {
            margin(k, c, mob, effect).is_some_and(|theirs| {
                theirs > mine || (theirs == mine && c.name < me.name)
            })
        });
        if !someone_better {
            return Some(ProofPlan { effect, monster: mob.code.clone(), tile });
        }
    }
    None
}

/// Próximo passo da prova: ir até o monstro, encher a vida, lutar.
pub fn proof_step(plan: &ProofPlan, me: &Character) -> Step {
    if (me.x, me.y) != plan.tile {
        Step::Move { x: plan.tile.0, y: plan.tile.1 }
    } else if me.hp < me.max_hp {
        Step::Rest
    } else {
        Step::Fight
    }
}

/// O servidor RECUSOU o pedido (não houve luta)? Erro de rede, 5xx ou resposta ilegível: a luta
/// pode ter acontecido, e a tentativa continua contada.
pub fn fight_was_rejected(e: &GameError) -> bool {
    !matches!(
        e,
        GameError::Network(_) | GameError::Parse(_) | GameError::CharacterMissingFromFight { .. }
    ) && !matches!(e, GameError::Api { code, .. } if (500..=599).contains(code))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world::models::{Effect, Item, MapContent, MapInteractions, MapTile, Monster};

    pub(crate) fn venom_world() -> Knowledge {
        let mob = Monster {
            code: "spider".into(), name: "Spider".into(), level: 5, hp: 60, attack_fire: 5, attack_earth: 0,
            attack_water: 0, attack_air: 0, res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, critical_strike: 0,
            initiative: 0, effects: vec![Effect { code: "poison".into(), value: 2 }], min_gold: 0, max_gold: 0, drops: vec![],
        };
        let tile = MapTile { x: 3, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "monster".into(), code: "spider".into() }) }, ..Default::default() };
        let item = |code: &str, effect: &str, value: i32| -> Item {
            serde_json::from_value(serde_json::json!({
                "code": code, "name": code, "level": 1, "type": "utility", "subtype": "potion",
                "effects": [{"code": effect, "value": value}]
            })).unwrap()
        };
        Knowledge::build(vec![], vec![tile], vec![mob], vec![item("potion", "restore", 3), item("antidote", "antipoison", 1)])
    }

    fn hero(name: &str, atk: i32) -> Character {
        Character { name: name.into(), level: 10, hp: 40, max_hp: 200, attack_fire: atk, initiative: 1, inventory_max_items: 100, ..Default::default() }
    }

    fn plan() -> ProofPlan {
        ProofPlan { effect: CombatEffect::Poison, monster: "spider".into(), tile: (3, 0) }
    }

    #[test]
    fn a_strong_enough_character_gets_the_proof_even_with_low_hp_now() {
        let k = venom_world();
        assert_eq!(proof_for(&k, &hero("Ana", 40), &[]), Some(plan()));
        assert_eq!(proof_for(&k, &hero("Ana", 1), &[]), None, "não passa na régua");
    }

    #[test]
    fn no_proof_once_attempted_or_decided() {
        let k = venom_world();
        k.effects().mark_attempted(CombatEffect::Poison);
        assert_eq!(proof_for(&k, &hero("Ana", 40), &[]), None);
        for status in [Status::Trusted, Status::Refused] {
            let k = venom_world();
            k.effects().set(CombatEffect::Poison, status);
            assert_eq!(proof_for(&k, &hero("Ana", 40), &[]), None, "{status:?}");
        }
    }

    #[test]
    fn unmodeled_or_unproven_character_effects_and_a_full_bag_disqualify() {
        let k = venom_world();
        let mut c = hero("Ana", 40);
        (c.utility1_slot, c.utility1_slot_quantity) = ("potion".into(), 3);
        assert_eq!(proof_for(&k, &c, &[]), None, "restore não é modelado");
        (c.utility1_slot, c.utility1_slot_quantity) = ("antidote".into(), 3);
        assert_eq!(proof_for(&k, &c, &[]), None, "dois efeitos por provar");
        k.effects().set(CombatEffect::Antipoison, Status::Trusted);
        // O antídoto de teste (1) não zera o veneno (2): a luta ainda o exercita.
        assert_eq!(proof_for(&k, &c, &[]), Some(plan()));
        let mut full = hero("Ana", 40);
        full.inventory = vec![crate::models::InventorySlot { slot: 1, code: "x".into(), quantity: 100 }];
        assert_eq!(proof_for(&k, &full, &[]), None);
    }

    #[test]
    fn only_the_best_placed_character_goes() {
        let k = venom_world();
        let (weak, strong) = (hero("Ana", 25), hero("Bia", 50));
        let fleet = [weak.clone(), strong.clone()];
        assert_eq!(proof_for(&k, &weak, &fleet), None);
        assert_eq!(proof_for(&k, &strong, &fleet), Some(plan()));
        // Empate: o primeiro nome.
        let twin = hero("Cid", 50);
        assert_eq!(proof_for(&k, &twin, &[strong.clone(), twin.clone()]), None);
        // Quem não se qualifica não segura a vez de ninguém.
        let mut stuffed = hero("Dan", 90);
        stuffed.inventory = vec![crate::models::InventorySlot { slot: 1, code: "x".into(), quantity: 100 }];
        assert_eq!(proof_for(&k, &weak, &[weak.clone(), stuffed]), Some(plan()));
    }

    // Quem mata antes de o efeito agir não serve de prova: a luta não provaria nada.
    #[test]
    fn a_character_too_strong_to_exercise_the_effect_is_not_sent() {
        let k = venom_world();
        assert_eq!(proof_for(&k, &hero("Ana", 100), &[]), None, "mata no 1º golpe, sem veneno");
        let (strong, weaker) = (hero("Ana", 100), hero("Bia", 40));
        let fleet = [strong, weaker.clone()];
        assert_eq!(proof_for(&k, &weaker, &fleet), Some(plan()));
    }

    #[test]
    fn the_steps_are_move_then_rest_then_fight() {
        let mut c = hero("Ana", 40);
        assert_eq!(proof_step(&plan(), &c), Step::Move { x: 3, y: 0 });
        (c.x, c.y) = (3, 0);
        assert_eq!(proof_step(&plan(), &c), Step::Rest);
        c.hp = c.max_hp;
        assert_eq!(proof_step(&plan(), &c), Step::Fight);
    }

    #[test]
    fn a_server_rejection_means_there_was_no_fight() {
        use crate::client::GameError;
        for e in [GameError::InventoryFull, GameError::OnCooldown { message: "x".into() }, GameError::Api { code: 486, message: "x".into() }] {
            assert!(fight_was_rejected(&e), "{e}");
        }
        for e in [GameError::Api { code: 502, message: "x".into() }, GameError::CharacterMissingFromFight { name: "a".into() }] {
            assert!(!fight_was_rejected(&e), "{e}");
        }
    }
}
