//! Efeitos de combate que o simulador modela. As LEITURAS das regras (o texto do jogo deixa
//! detalhes em aberto) são o que a luta de prova confere:
//! - cada ação é 1 turno; "turnos jogados" são os do portador;
//! - barreira V: o monstro começa com V de barreira; no começo dos turnos dele 5, 10, 15… ela
//!   volta a V. Meu golpe vai na barreira; o excesso se perde;
//! - veneno V: no começo do 1º turno do monstro eu ganho veneno V; no começo de cada turno meu
//!   depois disso perco V (pode matar);
//! - antídoto V (n usos): no começo do meu turno, envenenado e com uso sobrando, veneno -= V,
//!   gasta 1 uso, e só então o veneno bate.

use crate::world::models::{Item, Monster};

/// Versão das leituras acima. Subir (depois de corrigir uma regra) devolve todo efeito a "não
/// provado".
pub const RULES_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CombatEffect {
    Barrier,
    Poison,
    Antipoison,
}

impl CombatEffect {
    pub fn code(self) -> &'static str {
        match self {
            CombatEffect::Barrier => "barrier",
            CombatEffect::Poison => "poison",
            CombatEffect::Antipoison => "antipoison",
        }
    }
}

/// Os efeitos de um monstro, já em forma de números para o simulador (0 = ausente).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MobEffects {
    pub barrier: i32,
    pub poison: i32,
}

/// `None` se o monstro tem algum efeito que o simulador não modela.
// PERF: ≤ 2 comparações de string por efeito; monstros têm 0 a 2 efeitos.
pub fn mob_effects(mob: &Monster) -> Option<MobEffects> {
    let mut fx = MobEffects::default();
    for e in &mob.effects {
        match e.code.as_str() {
            "barrier" => fx.barrier = e.value,
            "poison" => fx.poison = e.value,
            _ => return None,
        }
    }
    Some(fx)
}

// Efeitos de ITEM que mudam uma luta e o simulador ignora (lista de `GET /effects`, tipo combat).
// Atributos simples (hp, dmg, attack_*, res_*…) já entram nos stats.
const UNMODELED_ITEM_EFFECTS: [&str; 18] = [
    "restore", "splash_restore", "burn", "lifesteal", "healing", "healing_aura", "void_drain",
    "berserker_rage", "vampiric_strike", "reconstitution", "poison", "christmas_magic",
    "protective_bubble", "enchanted_mirror", "frenzy", "shell", "corrupted", "guard",
];
const UNMODELED_ITEM_EFFECTS_2: [&str; 3] = ["sun_shield", "greed", "barrier"];

/// Efeitos de combate dos itens que o simulador NÃO modela: uma luta com eles não serve para
/// julgar uma regra.
// PERF: Vec alocado por chamada; só roda ao julgar ou escolher uma prova.
pub fn unmodeled_character_effects(items: &[&Item]) -> Vec<String> {
    items
        .iter()
        .flat_map(|i| i.effects.iter())
        .map(|e| e.code.as_str())
        .filter(|c| c.starts_with("boost_") || UNMODELED_ITEM_EFFECTS.contains(c) || UNMODELED_ITEM_EFFECTS_2.contains(c))
        .map(str::to_string)
        .collect()
}
