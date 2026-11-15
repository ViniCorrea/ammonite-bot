// Slots de equipamento, stats de gear e condições de uso. Tipos puros (sem I/O) que o
// simulador de combate e a busca de loadouts consomem em tarefas seguintes.
use std::ops::{Add, Sub};

use crate::models::Skills;
use crate::world::models::{Effect, Item};

// Os 16 slots de equipamento da API. Copy: é só um discriminante (1 byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Weapon, Shield, Helmet, BodyArmor, LegArmor, Boots,
    Ring1, Ring2, Amulet,
    Artifact1, Artifact2, Artifact3,
    Utility1, Utility2,
    Bag, Rune,
}

impl Slot {
    pub const ALL: [Slot; 16] = [
        Slot::Weapon, Slot::Shield, Slot::Helmet, Slot::BodyArmor, Slot::LegArmor, Slot::Boots,
        Slot::Ring1, Slot::Ring2, Slot::Amulet,
        Slot::Artifact1, Slot::Artifact2, Slot::Artifact3,
        Slot::Utility1, Slot::Utility2, Slot::Bag, Slot::Rune,
    ];

    // Nome do slot no corpo das ações da API (ex.: "body_armor").
    pub fn api_name(&self) -> &'static str {
        match self {
            Slot::Weapon => "weapon", Slot::Shield => "shield", Slot::Helmet => "helmet",
            Slot::BodyArmor => "body_armor", Slot::LegArmor => "leg_armor", Slot::Boots => "boots",
            Slot::Ring1 => "ring1", Slot::Ring2 => "ring2", Slot::Amulet => "amulet",
            Slot::Artifact1 => "artifact1", Slot::Artifact2 => "artifact2", Slot::Artifact3 => "artifact3",
            Slot::Utility1 => "utility1", Slot::Utility2 => "utility2",
            Slot::Bag => "bag", Slot::Rune => "rune",
        }
    }

    // PERF: busca linear em 16 variantes; cold path, o compilador costuma gerar um match por string.
    pub fn from_api(s: &str) -> Option<Slot> {
        Slot::ALL.iter().copied().find(|sl| sl.api_name() == s)
    }

    // Slots onde um item de `type_` pode ser equipado. Ferramentas têm type "weapon".
    // Tipo desconhecido (resource, consumable...) → nenhum slot.
    pub fn for_item_type(type_: &str) -> &'static [Slot] {
        match type_ {
            "weapon" => &[Slot::Weapon],
            "shield" => &[Slot::Shield],
            "helmet" => &[Slot::Helmet],
            "body_armor" => &[Slot::BodyArmor],
            "leg_armor" => &[Slot::LegArmor],
            "boots" => &[Slot::Boots],
            "ring" => &[Slot::Ring1, Slot::Ring2],
            "amulet" => &[Slot::Amulet],
            "artifact" => &[Slot::Artifact1, Slot::Artifact2, Slot::Artifact3],
            "utility" => &[Slot::Utility1, Slot::Utility2],
            "bag" => &[Slot::Bag],
            "rune" => &[Slot::Rune],
            _ => &[],
        }
    }

    fn idx(self) -> usize { self as usize }
}

// Um código de item por slot ("" = vazio) + quantidades dos dois slots utility.
// PERF: 16 Strings (heap por slot não-vazio); clonar um Loadout aloca. Cold path — a busca
// de loadouts deve operar sobre índices/&str e só materializar o vencedor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loadout {
    slots: [String; 16],
    pub utility1_qty: i32,
    pub utility2_qty: i32,
}

impl Loadout {
    pub fn get(&self, slot: Slot) -> &str { &self.slots[slot.idx()] }
    pub fn set(&mut self, slot: Slot, code: String) { self.slots[slot.idx()] = code; }
}

// Assinatura estável do equipamento: hash FNV-1a (64 bits) dos 16 códigos vestidos. As
// QUANTIDADES dos slots utility ficam de fora de propósito: a assinatura é a chave das lutas
// perdidas, e poções são consumidas a cada luta — com a quantidade na chave, o ban
// (monstro, gear) expirava sozinho e o bot voltava a perder. Escolhi FNV-1a à mão em vez de DefaultHasher: este é
// determinístico por construção (SipHash do std pode mudar entre versões e não promete
// estabilidade), e a lista de lutas perdidas só vive em memória, então 64 bits sobram.
// Cada código leva um separador 0xFF (nunca ocorre em UTF-8) e o índice do slot é implícito
// pela posição, logo o mesmo código em slots diferentes não colide.
// PERF: O(bytes dos códigos), sem alocação; chamado 1x por tick (e por candidato de loadout).
pub fn gear_signature(l: &Loadout) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET;
    let mut feed = |bytes: &[u8]| for b in bytes { h ^= *b as u64; h = h.wrapping_mul(PRIME); };
    for s in Slot::ALL {
        feed(l.get(s).as_bytes());
        feed(&[0xFF]);
    }
    h
}

// Stats que o gear altera. Ordem elemental: fire, earth, water, air.
// PERF: tudo i32 inline → Copy, zero heap.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct GearStats {
    pub hp: i32,
    pub attack: [i32; 4],
    pub dmg: i32,
    pub dmg_el: [i32; 4],
    pub res: [i32; 4],
    pub crit: i32,
    pub initiative: i32,
    pub haste: i32,
    pub prospecting: i32,
    pub wisdom: i32,
    pub threat: i32,
}

const ELEMENTS: [&str; 4] = ["fire", "earth", "water", "air"];

fn element_idx(s: &str) -> Option<usize> { ELEMENTS.iter().position(|e| *e == s) }

impl GearStats {
    // Soma os efeitos reconhecidos; códigos desconhecidos (restore, gold...) são ignorados.
    pub fn from_effects(effects: &[Effect]) -> GearStats {
        let mut g = GearStats::default();
        for e in effects {
            let v = e.value;
            match e.code.as_str() {
                "hp" => g.hp += v,
                "dmg" => g.dmg += v,
                "critical_strike" => g.crit += v,
                "initiative" => g.initiative += v,
                "haste" => g.haste += v,
                "prospecting" => g.prospecting += v,
                "wisdom" => g.wisdom += v,
                "threat" => g.threat += v,
                c => {
                    if let Some(el) = c.strip_prefix("attack_").and_then(element_idx) { g.attack[el] += v; }
                    else if let Some(el) = c.strip_prefix("dmg_").and_then(element_idx) { g.dmg_el[el] += v; }
                    else if let Some(el) = c.strip_prefix("res_").and_then(element_idx) { g.res[el] += v; }
                }
            }
        }
        g
    }

    // Aplica f campo a campo entre dois GearStats.
    fn zip(self, o: GearStats, f: impl Fn(i32, i32) -> i32) -> GearStats {
        let arr = |a: [i32; 4], b: [i32; 4]| [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), f(a[3], b[3])];
        GearStats {
            hp: f(self.hp, o.hp), attack: arr(self.attack, o.attack), dmg: f(self.dmg, o.dmg),
            dmg_el: arr(self.dmg_el, o.dmg_el), res: arr(self.res, o.res), crit: f(self.crit, o.crit),
            initiative: f(self.initiative, o.initiative), haste: f(self.haste, o.haste),
            prospecting: f(self.prospecting, o.prospecting), wisdom: f(self.wisdom, o.wisdom),
            threat: f(self.threat, o.threat),
        }
    }

    // Trunca cada campo em 0 (stat base nunca é negativo).
    pub fn clamped_min0(self) -> GearStats { self.zip(GearStats::default(), |a, _| a.max(0)) }
}

impl Add for GearStats {
    type Output = GearStats;
    fn add(self, o: GearStats) -> GearStats { self.zip(o, |a, b| a + b) }
}
impl Sub for GearStats {
    type Output = GearStats;
    fn sub(self, o: GearStats) -> GearStats { self.zip(o, |a, b| a - b) }
}

// Condição de uso de um item (ItemSchema.conditions).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Condition {
    pub code: String,
    pub operator: String,
    pub value: i32,
}

impl Condition {
    // Conservador: código desconhecido ou conquista (achievement_unlocked) → false,
    // pois não temos como verificá-los; melhor não equipar do que errar a ação.
    pub fn met(&self, level: i32, skills: &Skills) -> bool {
        let have = if self.code == "level" {
            level
        } else if let Some(skill) = self.code.strip_suffix("_level") {
            if !Skills::KNOWN.contains(&skill) { return false; }
            skills.level(skill)
        } else {
            return false;
        };
        match self.operator.as_str() {
            "gt" => have > self.value,
            "lt" => have < self.value,
            "eq" => have == self.value,
            _ => false,
        }
    }
}

impl Item {
    pub fn gear_stats(&self) -> GearStats { GearStats::from_effects(&self.effects) }

    // Todas as condições satisfeitas (sem condições → true).
    pub fn equippable(&self, level: i32, skills: &Skills) -> bool {
        self.conditions.iter().all(|c| c.met(level, skills))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eff(code: &str, value: i32) -> Effect { Effect { code: code.into(), value } }

    #[test]
    fn slot_api_names_roundtrip() {
        assert_eq!(Slot::ALL.len(), 16);
        for s in Slot::ALL {
            assert_eq!(Slot::from_api(s.api_name()), Some(s));
        }
        assert_eq!(Slot::from_api("bogus"), None);
    }

    #[test]
    fn for_item_type_ring_gives_two_slots() {
        assert_eq!(Slot::for_item_type("ring"), &[Slot::Ring1, Slot::Ring2]);
        assert_eq!(Slot::for_item_type("weapon"), &[Slot::Weapon]);
        assert_eq!(Slot::for_item_type("artifact").len(), 3);
        assert_eq!(Slot::for_item_type("utility"), &[Slot::Utility1, Slot::Utility2]);
        assert!(Slot::for_item_type("resource").is_empty());
    }

    #[test]
    fn from_effects_maps_attack_dmg_res_hp_crit() {
        let g = GearStats::from_effects(&[
            eff("attack_earth", 8), eff("dmg_air", 10), eff("res_fire", 3),
            eff("hp", 20), eff("critical_strike", 5), eff("initiative", 2), eff("restore", 99),
        ]);
        assert_eq!(g.attack, [0, 8, 0, 0]);
        assert_eq!(g.dmg_el, [0, 0, 0, 10]);
        assert_eq!(g.res, [3, 0, 0, 0]);
        assert_eq!((g.hp, g.crit, g.initiative, g.dmg), (20, 5, 2, 0));
    }

    #[test]
    fn condition_level_gt_is_strict() {
        let c = Condition { code: "level".into(), operator: "gt".into(), value: 9 };
        let s = Skills::default();
        assert!(c.met(10, &s));
        assert!(!c.met(9, &s));
    }

    #[test]
    fn condition_skill_level_uses_skills() {
        let c = Condition { code: "mining_level".into(), operator: "gt".into(), value: 4 };
        assert!(c.met(1, &Skills { mining: 5, ..Default::default() }));
        assert!(!c.met(99, &Skills::default()));
    }

    #[test]
    fn condition_achievement_or_unknown_is_not_met() {
        let s = Skills::default();
        let ach = Condition { code: "some_achievement".into(), operator: "achievement_unlocked".into(), value: 0 };
        let unk = Condition { code: "bogus_level".into(), operator: "gt".into(), value: 0 };
        assert!(!ach.met(50, &s));
        assert!(!unk.met(50, &s));
    }

    #[test]
    fn loadout_get_set() {
        let mut l = Loadout::default();
        l.set(Slot::Ring2, "iron_ring".into());
        assert_eq!(l.get(Slot::Ring2), "iron_ring");
        assert_eq!(l.get(Slot::Ring1), "");
    }

    #[test]
    fn gear_signature_changes_when_any_slot_changes() {
        let base = Loadout::default();
        let sig0 = gear_signature(&base);
        assert_eq!(sig0, gear_signature(&Loadout::default()), "determinístico");
        let mut seen = vec![sig0];
        for s in Slot::ALL {
            let mut l = base.clone();
            l.set(s, "x".into());
            let sig = gear_signature(&l);
            assert!(!seen.contains(&sig), "slot {:?} colidiu", s);
            seen.push(sig);
        }
        let mut l = base.clone();
        l.utility1_qty = 3;
        assert_eq!(gear_signature(&l), sig0, "quantidade de utility NÃO conta (poção consumida mantém o ban)");
        // mesmo código em slots diferentes não pode colidir
        let (mut a, mut b) = (Loadout::default(), Loadout::default());
        a.set(Slot::Ring1, "r".into());
        b.set(Slot::Ring2, "r".into());
        assert_ne!(gear_signature(&a), gear_signature(&b));
    }
}
