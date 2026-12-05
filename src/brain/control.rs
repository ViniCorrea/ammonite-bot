//! Estado de controle manual do operador (fixações, pulos e pausas) e
//! persistência atômica em `control.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use protocol::{ControlState, PinView, SkipDuration, SkipView};
use serde::{Deserialize, Serialize};

pub const CONTROL_PATH: &str = "control.json";
pub const SKIP_ONE_HOUR: chrono::Duration = chrono::Duration::hours(1);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SkipEntry {
    character: String,
    achievement: String,
    objective: usize,
    duration: SkipDuration,
    expires_at: Option<DateTime<Utc>>,
}

impl SkipEntry {
    fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_none_or(|exp| exp > now)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedControl {
    #[serde(default)]
    pins: BTreeMap<String, PersistedPin>,
    #[serde(default)]
    skips: Vec<PersistedSkip>,
    #[serde(default)]
    paused: BTreeSet<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedPin {
    achievement: String,
    objective: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSkip {
    character: String,
    achievement: String,
    objective: usize,
    expires_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Control {
    pins: BTreeMap<String, (String, usize)>,
    skips: Vec<SkipEntry>,
    paused: BTreeSet<String>,
}

impl Control {
    /// Carrega `control.json` do disco. Arquivo ausente ou corrompido resulta em
    /// estado vazio + linha no log; pulos de 1h já expirados são podados no load.
    pub fn load_or_default(path: &Path) -> Self {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(event = "control", path = %path.display(), "controle: {} ausente; iniciando vazio", path.display());
                return Self::default();
            }
            Err(e) => {
                tracing::warn!(event = "control", path = %path.display(), error = %e, "controle: falha ao ler {} ({e}); iniciando vazio", path.display());
                return Self::default();
            }
        };

        let persisted: PersistedControl = match serde_json::from_slice(&bytes) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(event = "control", path = %path.display(), error = %e, "controle: {} corrompido ({e}); iniciando vazio", path.display());
                return Self::default();
            }
        };

        let mut ctrl = Self {
            pins: persisted
                .pins
                .into_iter()
                .map(|(ch, pin)| (ch, (pin.achievement, pin.objective)))
                .collect(),
            skips: Vec::with_capacity(persisted.skips.len()),
            paused: persisted.paused,
        };

        for s in persisted.skips {
            let Ok(exp) = DateTime::parse_from_rfc3339(&s.expires_at).map(|dt| dt.with_timezone(&Utc))
            else {
                tracing::warn!(
                    event = "control", path = %path.display(),
                    "controle: timestamp inválido em {} ({}); iniciando vazio", path.display(), s.expires_at
                );
                return Self::default();
            };
            ctrl.upsert_skip(SkipEntry {
                character: s.character,
                achievement: s.achievement,
                objective: s.objective,
                duration: SkipDuration::OneHour,
                expires_at: Some(exp),
            });
        }

        ctrl.prune_expired_skips(Utc::now());
        ctrl
    }

    /// Grava o estado persistente em arquivo temporário irmão e renomeia
    /// atomicamente sobre `path`. Pulos de sessão (`SkipDuration::Session`)
    /// não são gravados no disco.
    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!("falha ao criar diretório de controle {}: {e}", parent.display())
            })?;
        }

        let tmp_path = sibling_tmp_path(path)?;

        let persisted = PersistedControl {
            pins: self
                .pins
                .iter()
                .map(|(ch, (ach, obj))| {
                    (
                        ch.clone(),
                        PersistedPin {
                            achievement: ach.clone(),
                            objective: *obj,
                        },
                    )
                })
                .collect(),
            skips: self
                .skips
                .iter()
                .filter(|s| s.duration == SkipDuration::OneHour)
                .filter_map(|s| {
                    s.expires_at.map(|exp| PersistedSkip {
                        character: s.character.clone(),
                        achievement: s.achievement.clone(),
                        objective: s.objective,
                        expires_at: exp.to_rfc3339(),
                    })
                })
                .collect(),
            paused: self.paused.clone(),
        };

        // PERF: cold path (somente em comandos manuais do operador ou conclusão de pin);
        // `to_vec_pretty` aloca poucos KB e mantém `control.json` legível para debug.
        let bytes = serde_json::to_vec_pretty(&persisted)
            .map_err(|e| format!("falha ao serializar controle: {e}"))?;

        // Escrita em arquivo irmão no mesmo diretório garante que `rename`
        // seja atômico no mesmo filesystem e evita `control.json` truncado em crash.
        let write_res = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("falha ao gravar {}: {e}", tmp_path.display()));
        }

        if let Err(e) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!(
                "falha ao renomear {} -> {}: {e}",
                tmp_path.display(),
                path.display()
            ));
        }

        Ok(())
    }

    pub fn pins(&self) -> &BTreeMap<String, (String, usize)> {
        &self.pins
    }

    pub fn paused(&self) -> &BTreeSet<String> {
        &self.paused
    }

    pub fn active_skips(&self, now: DateTime<Utc>) -> Vec<(String, String, usize)> {
        self.active_entries(now)
            .into_iter()
            .map(|s| (s.character.clone(), s.achievement.clone(), s.objective))
            .collect()
    }

    pub fn set_pin(&mut self, character: String, achievement: String, objective: usize) {
        self.pins.insert(character, (achievement, objective));
    }

    pub fn clear_pin(&mut self, character: &str) -> bool {
        self.pins.remove(character).is_some()
    }

    pub fn pin_of(&self, character: &str) -> Option<(&str, usize)> {
        self.pins
            .get(character)
            .map(|(ach, obj)| (ach.as_str(), *obj))
    }

    pub fn add_skip(
        &mut self,
        character: String,
        achievement: String,
        objective: usize,
        duration: SkipDuration,
        now: DateTime<Utc>,
    ) {
        let expires_at = match duration {
            SkipDuration::OneHour => Some(now + SKIP_ONE_HOUR),
            SkipDuration::Session => None,
        };
        self.upsert_skip(SkipEntry {
            character,
            achievement,
            objective,
            duration,
            expires_at,
        });
    }

    pub fn remove_skip(&mut self, character: &str, achievement: &str, objective: usize) -> bool {
        let before = self.skips.len();
        self.skips.retain(|s| {
            !(s.character == character && s.achievement == achievement && s.objective == objective)
        });
        self.skips.len() != before
    }

    pub fn prune_expired_skips(&mut self, now: DateTime<Utc>) -> bool {
        let before = self.skips.len();
        self.skips.retain(|s| s.is_active(now));
        self.skips.len() != before
    }

    pub fn set_paused(&mut self, character: String, paused: bool) -> bool {
        if paused {
            self.paused.insert(character)
        } else {
            self.paused.remove(&character)
        }
    }

    pub fn is_paused(&self, character: &str) -> bool {
        self.paused.contains(character)
    }

    /// Remove a fixação e todos os pulos do operador para `character`, mantendo o
    /// estado de pausa inalterado.
    pub fn clear_auto(&mut self, character: &str) -> bool {
        let had_pin = self.pins.remove(character).is_some();
        let before = self.skips.len();
        self.skips.retain(|s| s.character != character);
        had_pin || self.skips.len() != before
    }

    pub fn view(&self, now: DateTime<Utc>) -> ControlState {
        let pins = self
            .pins
            .iter()
            .map(|(character, (achievement, objective))| PinView {
                character: character.clone(),
                achievement: achievement.clone(),
                objective: u32::try_from(*objective).unwrap_or(u32::MAX),
            })
            .collect();

        let skips = self
            .active_entries(now)
            .into_iter()
            .map(|s| SkipView {
                character: s.character.clone(),
                achievement: s.achievement.clone(),
                objective: u32::try_from(s.objective).unwrap_or(u32::MAX),
                duration: s.duration,
                expires_at: s.expires_at.map(|dt| dt.to_rfc3339()),
            })
            .collect();

        let paused = self.paused.iter().cloned().collect();

        ControlState {
            pins,
            skips,
            paused,
        }
    }

    fn upsert_skip(&mut self, entry: SkipEntry) {
        if let Some(existing) = self.skips.iter_mut().find(|s| {
            s.character == entry.character
                && s.achievement == entry.achievement
                && s.objective == entry.objective
        }) {
            existing.duration = entry.duration;
            existing.expires_at = entry.expires_at;
        } else {
            self.skips.push(entry);
        }
    }

    // PERF: lista tipicamente pequena (dezenas de entradas no máx.); filtrar e
    // ordenar referências evita manter índices secundários em memória.
    fn active_entries(&self, now: DateTime<Utc>) -> Vec<&SkipEntry> {
        let mut active: Vec<&SkipEntry> = self.skips.iter().filter(|s| s.is_active(now)).collect();
        active.sort_by(|a, b| {
            a.character
                .cmp(&b.character)
                .then_with(|| a.achievement.cmp(&b.achievement))
                .then_with(|| a.objective.cmp(&b.objective))
        });
        active
    }
}

fn sibling_tmp_path(path: &Path) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("caminho de controle sem nome de arquivo: {}", path.display()))?;
    Ok(path.with_file_name(format!(".{}.tmp", file_name.to_string_lossy())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_persists_pins_paused_and_one_hour_skips_but_not_session_skips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("control.json");
        let now = Utc::now();

        let mut ctrl = Control::default();
        ctrl.set_pin("Ana".into(), "copper_miner".into(), 0);
        ctrl.set_pin("Bia".into(), "slime_slayer".into(), 1);
        assert!(ctrl.set_paused("Bia".into(), true));
        assert!(!ctrl.set_paused("Bia".into(), true));
        ctrl.add_skip("Ana".into(), "iron_smith".into(), 0, SkipDuration::OneHour, now);
        ctrl.add_skip("Ana".into(), "gold_rush".into(), 2, SkipDuration::Session, now);

        // Em memória ambos os pulos aparecem no view e active_skips.
        let mem_view = ctrl.view(now);
        assert_eq!(mem_view.pins.len(), 2);
        assert_eq!(mem_view.paused, vec!["Bia".to_string()]);
        assert_eq!(mem_view.skips.len(), 2);
        assert_eq!(ctrl.active_skips(now).len(), 2);

        ctrl.save_atomic(&path).unwrap();
        assert!(path.exists());
        assert!(!dir.path().join("nested").join(".control.json.tmp").exists());

        // Ao recarregar do disco, Session skip não foi persistido.
        let loaded = Control::load_or_default(&path);
        assert_eq!(loaded.pin_of("Ana"), Some(("copper_miner", 0)));
        assert_eq!(loaded.pin_of("Bia"), Some(("slime_slayer", 1)));
        assert!(loaded.is_paused("Bia"));
        assert!(!loaded.is_paused("Ana"));

        let loaded_view = loaded.view(now);
        assert_eq!(loaded_view.skips.len(), 1);
        assert_eq!(loaded_view.skips[0].achievement, "iron_smith");
        assert_eq!(loaded_view.skips[0].duration, SkipDuration::OneHour);
        assert!(loaded_view.skips[0].expires_at.is_some());
    }

    #[test]
    fn corrupt_or_missing_file_returns_empty_control() {
        let dir = tempfile::tempdir().unwrap();

        let missing = dir.path().join("nao_existe.json");
        crate::logging::capture::start();
        let c1 = Control::load_or_default(&missing);
        assert_eq!(c1, Control::default());
        let logs = crate::logging::capture::lines();
        assert!(!logs.is_empty(), "esperava log para arquivo ausente");

        let corrupt = dir.path().join("control.json");
        std::fs::write(&corrupt, b"{ invalid json !!!").unwrap();
        crate::logging::capture::start();
        let c2 = Control::load_or_default(&corrupt);
        assert_eq!(c2, Control::default());
        let logs = crate::logging::capture::lines();
        assert!(!logs.is_empty(), "esperava log para arquivo corrompido");
    }

    #[test]
    fn expired_one_hour_skips_are_pruned_on_load_and_prune() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        let past = Utc::now() - chrono::Duration::hours(2);
        let now = Utc::now();

        let mut ctrl = Control::default();
        ctrl.add_skip("Ana".into(), "old_ach".into(), 0, SkipDuration::OneHour, past);
        ctrl.add_skip("Ana".into(), "fresh_ach".into(), 0, SkipDuration::OneHour, now);
        ctrl.add_skip("Bia".into(), "session_ach".into(), 1, SkipDuration::Session, past);

        // No view(now), o skip expirado não aparece.
        assert_eq!(ctrl.view(now).skips.len(), 2);
        assert_eq!(ctrl.active_skips(now).len(), 2);

        // prune_expired_skips remove só o expirado.
        assert!(ctrl.prune_expired_skips(now));
        assert!(!ctrl.prune_expired_skips(now));
        assert_eq!(ctrl.view(now).skips.len(), 2);

        // Recarregar arquivo com skip já expirado limpa no load.
        let mut stale = Control::default();
        stale.add_skip("Ana".into(), "old_ach".into(), 0, SkipDuration::OneHour, past);
        stale.add_skip("Ana".into(), "fresh_ach".into(), 0, SkipDuration::OneHour, now);
        stale.save_atomic(&path).unwrap();

        let loaded = Control::load_or_default(&path);
        let view = loaded.view(now);
        assert_eq!(view.skips.len(), 1);
        assert_eq!(view.skips[0].achievement, "fresh_ach");
    }

    #[test]
    fn auto_clears_pin_and_skips_for_character_only_and_keeps_pause() {
        let now = Utc::now();
        let mut ctrl = Control::default();
        ctrl.set_pin("Ana".into(), "ach_a".into(), 0);
        ctrl.set_pin("Bia".into(), "ach_b".into(), 1);
        ctrl.add_skip("Ana".into(), "s1".into(), 0, SkipDuration::OneHour, now);
        ctrl.add_skip("Ana".into(), "s2".into(), 1, SkipDuration::Session, now);
        ctrl.add_skip("Bia".into(), "s3".into(), 0, SkipDuration::OneHour, now);
        ctrl.set_paused("Ana".into(), true);
        ctrl.set_paused("Bia".into(), true);

        assert!(ctrl.clear_auto("Ana"));
        assert!(!ctrl.clear_auto("Ana"));

        assert_eq!(ctrl.pin_of("Ana"), None);
        assert_eq!(ctrl.pin_of("Bia"), Some(("ach_b", 1)));
        assert!(ctrl.is_paused("Ana"));
        assert!(ctrl.is_paused("Bia"));

        let view = ctrl.view(now);
        assert_eq!(view.skips.len(), 1);
        assert_eq!(view.skips[0].character, "Bia");
    }

    #[test]
    fn unskip_removes_matching_skip_only() {
        let now = Utc::now();
        let mut ctrl = Control::default();
        ctrl.add_skip("Ana".into(), "ach_1".into(), 0, SkipDuration::OneHour, now);
        ctrl.add_skip("Ana".into(), "ach_1".into(), 1, SkipDuration::OneHour, now);
        ctrl.add_skip("Bia".into(), "ach_1".into(), 0, SkipDuration::Session, now);

        // Re-skipping o mesmo objetivo faz upsert em vez de duplicar.
        ctrl.add_skip("Ana".into(), "ach_1".into(), 0, SkipDuration::Session, now);
        assert_eq!(ctrl.view(now).skips.len(), 3);

        assert!(ctrl.remove_skip("Ana", "ach_1", 0));
        assert!(!ctrl.remove_skip("Ana", "ach_1", 0));

        let remaining = ctrl.active_skips(now);
        assert_eq!(
            remaining,
            vec![
                ("Ana".to_string(), "ach_1".to_string(), 1),
                ("Bia".to_string(), "ach_1".to_string(), 0),
            ]
        );
    }

    #[test]
    fn pin_pause_and_sibling_tmp_edge_cases() {
        let mut ctrl = Control::default();
        ctrl.set_pin("Ana".into(), "first".into(), 0);
        ctrl.set_pin("Ana".into(), "second".into(), 2);
        assert_eq!(ctrl.pin_of("Ana"), Some(("second", 2)));
        assert_eq!(ctrl.pins().len(), 1);

        assert!(ctrl.clear_pin("Ana"));
        assert!(!ctrl.clear_pin("Ana"));

        assert!(ctrl.set_paused("Ana".into(), true));
        assert_eq!(ctrl.paused().len(), 1);
        assert!(ctrl.set_paused("Ana".into(), false));
        assert!(!ctrl.set_paused("Ana".into(), false));

        assert_eq!(
            sibling_tmp_path(Path::new("control.json")).unwrap(),
            PathBuf::from(".control.json.tmp")
        );
        assert_eq!(
            sibling_tmp_path(Path::new("/var/bot/control.json")).unwrap(),
            PathBuf::from("/var/bot/.control.json.tmp")
        );
    }

    #[test]
    fn controle_corrompido_vira_aviso_estruturado() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        std::fs::write(&path, b"{ nada").unwrap();
        crate::logging::capture::start();
        Control::load_or_default(&path);
        let r = crate::logging::capture::take();
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].level, tracing::Level::WARN);
        assert_eq!(r[0].field("event"), Some(&serde_json::json!("control")));
        assert!(r[0].field("path").is_some() && r[0].field("error").is_some(), "{r:?}");
    }
}
