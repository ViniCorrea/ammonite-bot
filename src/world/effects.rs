//! Efeitos de combate que o simulador modela. As LEITURAS das regras (o texto do jogo deixa
//! detalhes em aberto) são o que a luta de prova confere:
//! - cada ação é 1 turno; "turnos jogados" são os do portador;
//! - barreira V: o monstro começa com V de barreira; no começo dos turnos dele 5, 10, 15… ela
//!   volta a V. Meu golpe vai na barreira; o excesso se perde;
//! - veneno V: no começo do 1º turno do monstro eu ganho veneno V; no começo de cada turno meu
//!   depois disso perco V (pode matar);
//! - antídoto V (n usos): no começo do meu turno, envenenado e com uso sobrando, veneno -= V,
//!   gasta 1 uso, e só então o veneno bate.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::world::models::{Item, Monster};

/// Arquivo do estado dos efeitos, no diretório de onde o bot roda (como `control.json`).
pub const EFFECTS_PATH: &str = "effects.json";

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Unproven,
    Trusted,
    Refused,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    status: Status,
    /// Já houve uma luta de prova nesta versão das regras.
    #[serde(default)]
    attempted: bool,
}

#[derive(Serialize, Deserialize)]
struct Persisted {
    rules_version: u32,
    effects: BTreeMap<String, Entry>,
}

#[derive(Debug, Default)]
struct BookState {
    entries: BTreeMap<String, Entry>,
    // Quem está a caminho da prova de cada efeito. Só em memória.
    claims: HashMap<CombatEffect, String>,
    // Lutas sem veredito já relatadas nesta execução (para não repetir arquivo e log).
    reported: HashSet<String>,
}

/// O que o bot já sabe sobre cada efeito. Um por processo, dentro do `Knowledge`, então todos os
/// personagens (e o planejador) veem o mesmo. `Default`: nada provado e nada em disco.
// PERF: Mutex std e um mapa de ≤ 3 entradas; consultado nos portões de luta, nunca através de
// um .await.
#[derive(Debug, Default)]
pub struct EffectBook {
    path: Option<PathBuf>,
    state: Mutex<BookState>,
}

impl EffectBook {
    /// Ausente, corrompido ou de outra versão das regras → tudo não provado (uma linha no log).
    pub fn load(path: &Path) -> Self {
        let entries = match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => {
                tracing::warn!(event = "effects", path = %path.display(), error = %e, "efeitos: falha ao ler {} ({e}); nada provado", path.display());
                BTreeMap::new()
            }
            Ok(bytes) => match serde_json::from_slice::<Persisted>(&bytes) {
                Ok(p) if p.rules_version == RULES_VERSION => p.effects,
                Ok(p) => {
                    tracing::info!(
                        event = "effects", path = %path.display(),
                        "efeitos: {} é das regras v{} (atual v{RULES_VERSION}); nada provado", path.display(), p.rules_version
                    );
                    BTreeMap::new()
                }
                Err(e) => {
                    tracing::warn!(event = "effects", path = %path.display(), error = %e, "efeitos: {} corrompido ({e}); nada provado", path.display());
                    BTreeMap::new()
                }
            },
        };
        EffectBook { path: Some(path.to_path_buf()), state: Mutex::new(BookState { entries, ..Default::default() }) }
    }

    fn lock(&self) -> MutexGuard<'_, BookState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn entry(&self, effect: CombatEffect) -> Entry {
        self.lock().entries.get(effect.code()).copied().unwrap_or_default()
    }

    pub fn status(&self, effect: CombatEffect) -> Status {
        self.entry(effect).status
    }

    pub fn attempted(&self, effect: CombatEffect) -> bool {
        self.entry(effect).attempted
    }

    pub fn set(&self, effect: CombatEffect, status: Status) {
        self.change(effect, |e| e.status = status);
    }

    pub fn mark_attempted(&self, effect: CombatEffect) {
        self.change(effect, |e| e.attempted = true);
    }

    /// Só para um pedido de luta que o servidor recusou: não houve luta.
    pub fn clear_attempted(&self, effect: CombatEffect) {
        self.change(effect, |e| e.attempted = false);
    }

    // Grava SOB o lock: mudanças são raríssimas (uma por prova ou veredito) e assim duas
    // escritas nunca se cruzam. Temporário + rename, como o control.json.
    fn change(&self, effect: CombatEffect, f: impl FnOnce(&mut Entry)) {
        let mut state = self.lock();
        f(state.entries.entry(effect.code().to_string()).or_default());
        let Some(path) = &self.path else { return };
        let persisted = Persisted { rules_version: RULES_VERSION, effects: state.entries.clone() };
        let tmp = path.with_extension("json.tmp");
        let saved = serde_json::to_vec_pretty(&persisted)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&tmp, bytes))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = saved {
            tracing::warn!(event = "effects", path = %path.display(), error = %e, "efeitos: falha ao salvar {} — {e}", path.display());
        }
    }

    /// True só na primeira vez que `key` aparece neste processo.
    pub fn first_report(&self, key: String) -> bool {
        self.lock().reported.insert(key)
    }

    /// Reserva a prova de `effect` para `who`; true se é dele.
    pub fn claim(&self, effect: CombatEffect, who: &str) -> bool {
        self.lock().claims.entry(effect).or_insert_with(|| who.to_string()) == who
    }

    pub fn release(&self, effect: CombatEffect, who: &str) {
        let mut state = self.lock();
        if state.claims.get(&effect).is_some_and(|owner| owner == who) {
            state.claims.remove(&effect);
        }
    }
}

/// Os efeitos de combate que um monstro usa (só os modelados; ver `mob_effects`).
pub fn effects_of(fx: MobEffects) -> impl Iterator<Item = CombatEffect> {
    [(fx.barrier, CombatEffect::Barrier), (fx.poison, CombatEffect::Poison)]
        .into_iter()
        .filter_map(|(v, e)| (v > 0).then_some(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("effects.json");
        let book = EffectBook::load(&path);
        assert_eq!((book.status(CombatEffect::Poison), book.attempted(CombatEffect::Poison)), (Status::Unproven, false));
        book.set(CombatEffect::Poison, Status::Trusted);
        book.mark_attempted(CombatEffect::Barrier);
        assert!(book.claim(CombatEffect::Barrier, "Ana"));
        let back = EffectBook::load(&path);
        assert_eq!(back.status(CombatEffect::Poison), Status::Trusted);
        assert_eq!(back.status(CombatEffect::Barrier), Status::Unproven);
        assert!(back.attempted(CombatEffect::Barrier));
        back.clear_attempted(CombatEffect::Barrier);
        assert!(!EffectBook::load(&path).attempted(CombatEffect::Barrier));
        // A reserva não é gravada: um processo novo começa sem ninguém a caminho.
        assert!(back.claim(CombatEffect::Barrier, "Bia"));
    }

    #[test]
    fn corrupt_partial_or_other_version_file_is_all_unproven() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("effects.json");
        for body in [
            "isto não é json".to_string(),
            r#"{"rules_version":1,"effects":{"poison":{"status":"trus"#.to_string(),
            format!(r#"{{"rules_version":{},"effects":{{"poison":{{"status":"trusted","attempted":true}}}}}}"#, RULES_VERSION + 1),
        ] {
            std::fs::write(&path, &body).unwrap();
            let book = EffectBook::load(&path);
            assert_eq!((book.status(CombatEffect::Poison), book.attempted(CombatEffect::Poison)), (Status::Unproven, false), "{body}");
        }
    }

    #[test]
    fn claim_is_exclusive_until_released() {
        let book = EffectBook::default();
        assert!(book.claim(CombatEffect::Poison, "Ana"));
        assert!(book.claim(CombatEffect::Poison, "Ana"), "quem já tem continua tendo");
        assert!(!book.claim(CombatEffect::Poison, "Bia"));
        book.release(CombatEffect::Poison, "Bia");
        assert!(!book.claim(CombatEffect::Poison, "Bia"), "só o dono solta");
        book.release(CombatEffect::Poison, "Ana");
        assert!(book.claim(CombatEffect::Poison, "Bia"));
    }
}
