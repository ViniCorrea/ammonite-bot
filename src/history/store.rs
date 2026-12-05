// SQLite do histórico: abrir, migrar e gravar um lote. Síncrono e sem threads (quem chama é a
// thread de gravação).

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection};

use crate::history::Record;
use crate::models::Skills;

/// Versão do esquema em `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 1;

const SCHEMA_V1: &str = "
    CREATE TABLE action (
        id INTEGER PRIMARY KEY, at_ms INTEGER NOT NULL, character TEXT NOT NULL, kind TEXT NOT NULL,
        target TEXT, ok INTEGER NOT NULL, error_code INTEGER, xp INTEGER, gold INTEGER,
        duration_ms INTEGER NOT NULL);
    CREATE TABLE item (action_id INTEGER NOT NULL REFERENCES action(id), code TEXT NOT NULL, quantity INTEGER NOT NULL);
    CREATE TABLE level (at_ms INTEGER NOT NULL, character TEXT NOT NULL, skill TEXT NOT NULL, level INTEGER NOT NULL);
    CREATE TABLE event (at_ms INTEGER NOT NULL, character TEXT NOT NULL, kind TEXT NOT NULL, detail TEXT NOT NULL);
    CREATE INDEX action_at ON action(at_ms);
    CREATE INDEX action_character_at ON action(character, at_ms);
    CREATE INDEX item_action ON item(action_id);
    CREATE INDEX item_code ON item(code);
    PRAGMA user_version = 1;
";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("banco de uma versão mais nova do bot (esquema {0})")]
    Newer(i64),
}

/// (personagem, skill) → último nível gravado. Skill "" = nível do personagem.
type LevelMap = HashMap<(String, &'static str), i32>;

pub struct Store {
    conn: Connection,
    levels: LevelMap,
}

fn known_skill(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("");
    }
    Skills::KNOWN.into_iter().find(|k| *k == name)
}

// Ordem de gravação (`rowid`; a tabela só recebe inserções), não `at_ms`: o relógio pode voltar.
// PERF: varre a tabela `level` inteira no boot; ela só cresce quando um nível muda (centenas de
// linhas por season).
fn load_levels(conn: &Connection) -> Result<LevelMap, rusqlite::Error> {
    let mut levels = LevelMap::new();
    let mut stmt = conn.prepare("SELECT character, skill, level FROM level ORDER BY rowid")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i32>(2)?)))?;
    for row in rows {
        let (character, skill, level) = row?;
        if let Some(skill) = known_skill(&skill) {
            levels.insert((character, skill), level);
        }
    }
    Ok(levels)
}

impl Store {
    /// Abre (ou cria) o banco. Um arquivo existente que não dá para usar fica como está.
    pub fn open(path: &Path, busy_timeout: Duration) -> Result<Store, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(busy_timeout)?;
        // Antes de qualquer pragma que escreva: arquivo corrompido ou mais novo sai intocado.
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::Newer(version));
        }
        // `journal_mode` devolve uma linha, por isso `query_row`.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        // NORMAL em WAL: queda de energia pode perder os últimos commits, nunca corromper.
        conn.execute_batch("PRAGMA synchronous = NORMAL")?;
        if version == 0 {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA_V1)?;
            tx.commit()?;
        }
        let levels = load_levels(&conn)?;
        Ok(Store { conn, levels })
    }

    /// Grava o lote numa transação: tudo ou nada.
    pub fn write(&mut self, batch: &[Record]) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        // Níveis novos deste lote: só passam a "conhecidos" depois do commit.
        let mut changed = LevelMap::new();
        {
            // PERF: `prepare_cached` compila cada SQL uma vez por conexão, não por linha.
            let mut action = tx.prepare_cached(
                "INSERT INTO action (at_ms, character, kind, target, ok, error_code, xp, gold, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?;
            let mut item = tx.prepare_cached("INSERT INTO item (action_id, code, quantity) VALUES (?1, ?2, ?3)")?;
            let mut level = tx.prepare_cached("INSERT INTO level (at_ms, character, skill, level) VALUES (?1, ?2, ?3, ?4)")?;
            let mut event = tx.prepare_cached("INSERT INTO event (at_ms, character, kind, detail) VALUES (?1, ?2, ?3, ?4)")?;
            for record in batch {
                match record {
                    Record::Action(a) => {
                        let duration = i64::try_from(a.duration_ms).unwrap_or(i64::MAX);
                        let id = action.insert(params![a.at_ms, a.character, a.kind, a.target, a.ok, a.error_code, a.xp, a.gold, duration])?;
                        for stack in &a.items {
                            item.execute(params![id, stack.code, stack.quantity])?;
                        }
                    }
                    Record::Levels { at_ms, character, levels } => {
                        let all = std::iter::once(("", levels.character))
                            .chain(Skills::KNOWN.into_iter().map(|s| (s, levels.skills.level(s))));
                        for (skill, value) in all {
                            // PERF: aloca a chave (String) em cada uma das 9 consultas; um mapa
                            // aninhado evitaria, sem diferença neste volume.
                            let key = (character.clone(), skill);
                            if changed.get(&key).or_else(|| self.levels.get(&key)) != Some(&value) {
                                level.execute(params![at_ms, character, skill, value])?;
                                changed.insert(key, value);
                            }
                        }
                    }
                    Record::Event { at_ms, character, kind, detail } => {
                        event.execute(params![at_ms, character, kind.as_str(), detail])?;
                    }
                }
            }
        }
        tx.commit()?;
        self.levels.extend(changed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{ActionRecord, EventKind, Levels, Record};
    use crate::models::{ItemStack, Skills};
    use rusqlite::Connection;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const BUSY: Duration = Duration::from_millis(10);

    fn db(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("history-s9.db")
    }

    fn fight() -> Record {
        Record::Action(ActionRecord {
            at_ms: 1_000, character: "hero".into(), kind: "fight", target: Some("chicken".into()), ok: true,
            error_code: None, xp: Some(12), gold: Some(3), duration_ms: 40,
            items: vec![ItemStack { code: "feather".into(), quantity: 2 }, ItemStack { code: "egg".into(), quantity: 1 }],
        })
    }

    fn failure() -> Record {
        Record::Action(ActionRecord {
            at_ms: 2_000, character: "hero".into(), kind: "gather", target: None, ok: false,
            error_code: Some(497), xp: None, gold: None, duration_ms: 5, items: vec![],
        })
    }

    fn levels(mining: i32) -> Record {
        let skills = Skills { mining, woodcutting: 1, fishing: 1, cooking: 1, alchemy: 1, weaponcrafting: 1, gearcrafting: 1, jewelrycrafting: 1 };
        Record::Levels { at_ms: 3_000, character: "hero".into(), levels: Levels { character: 5, skills } }
    }

    fn count(path: &Path, sql: &str) -> i64 {
        Connection::open(path).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn abre_cria_esquema_e_versao() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(&db(&dir), BUSY).unwrap());
        drop(Store::open(&db(&dir), BUSY).unwrap());
        assert_eq!(count(&db(&dir), "PRAGMA user_version"), 1);
        let conn = Connection::open(db(&dir)).unwrap();
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
        let names = |kind: &str| -> Vec<String> {
            conn.prepare("SELECT name FROM sqlite_master WHERE type = ?1 AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
                .query_map([kind], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(names("table"), ["action", "event", "item", "level"]);
        assert_eq!(names("index"), ["action_at", "action_character_at", "item_action", "item_code"]);
    }

    #[test]
    fn grava_acao_com_itens() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        store.write(&[fight(), failure()]).unwrap();
        let p = db(&dir);
        assert_eq!(count(&p, "SELECT COUNT(*) FROM action"), 2);
        assert_eq!(count(&p, "SELECT COUNT(*) FROM action WHERE kind='fight' AND target='chicken' AND ok=1 AND xp=12 AND gold=3 AND duration_ms=40 AND at_ms=1000 AND character='hero'"), 1);
        assert_eq!(count(&p, "SELECT COUNT(*) FROM item i JOIN action a ON a.id = i.action_id WHERE a.kind='fight'"), 2);
        assert_eq!(count(&p, "SELECT quantity FROM item WHERE code='feather'"), 2);
        assert_eq!(count(&p, "SELECT COUNT(*) FROM action WHERE ok=0 AND error_code=497 AND xp IS NULL AND gold IS NULL AND target IS NULL"), 1);
    }

    #[test]
    fn grava_evento() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        let event = |kind| Record::Event { at_ms: 4_000, character: "hero".into(), kind, detail: "boom".into() };
        store.write(&[event(EventKind::Restart), event(EventKind::BreakerTrip)]).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM event WHERE kind IN ('restart','breaker_trip') AND detail='boom'"), 2);
    }

    #[test]
    fn nivel_so_na_primeira_vez_e_na_mudanca() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        store.write(&[levels(1)]).unwrap();
        store.write(&[levels(1)]).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level"), 9);
        assert_eq!(count(&db(&dir), "SELECT level FROM level WHERE skill=''"), 5);
        store.write(&[levels(2)]).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level"), 10);
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level WHERE skill='mining' AND level=2"), 1);
    }

    #[test]
    fn nivel_nao_repete_depois_de_reabrir() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        store.write(&[levels(1)]).unwrap();
        store.write(&[levels(2)]).unwrap();
        drop(store);
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        store.write(&[levels(2)]).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level"), 10);
    }

    // O relógio do WSL2 volta quando ressincroniza: vale a ordem de gravação, não o horário.
    #[test]
    fn relogio_que_volta_nao_repete_nivel_depois_de_reabrir() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        store.write(&[levels(1)]).unwrap();
        let Record::Levels { character, levels: newer, .. } = levels(2) else { unreachable!() };
        store.write(&[Record::Levels { at_ms: 1_000, character, levels: newer }]).unwrap();
        drop(store);
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        store.write(&[levels(2)]).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level"), 10);
    }

    #[test]
    fn lote_que_falha_nao_grava_nada_nem_esquece_o_nivel() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        let blocker = Connection::open(db(&dir)).unwrap();
        blocker.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let batch = [fight(), levels(1)];
        assert!(store.write(&batch).is_err());
        blocker.execute_batch("ROLLBACK").unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM action"), 0);
        store.write(&batch).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM action"), 1);
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level"), 9);
    }

    // Um erro no MEIO da transação (não só no BEGIN): o nível já inserido volta atrás e não pode
    // ficar marcado como conhecido.
    #[test]
    fn erro_no_meio_do_lote_desfaz_o_nivel() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&db(&dir), BUSY).unwrap();
        let other = Connection::open(db(&dir)).unwrap();
        other.execute_batch("CREATE TRIGGER boom BEFORE INSERT ON event BEGIN SELECT RAISE(ABORT, 'boom'); END").unwrap();
        let event = Record::Event { at_ms: 1, character: "hero".into(), kind: EventKind::Restart, detail: String::new() };
        assert!(store.write(&[levels(1), event]).is_err());
        store.write(&[levels(1)]).unwrap();
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM level"), 9);
    }

    #[test]
    fn arquivo_corrompido_fica_intacto() {
        let dir = tempfile::tempdir().unwrap();
        let junk = b"isto nao e um banco de dados SQLite, so texto qualquer. ".repeat(4);
        std::fs::write(db(&dir), &junk).unwrap();
        assert!(Store::open(&db(&dir), BUSY).is_err());
        assert_eq!(std::fs::read(db(&dir)).unwrap(), junk);
    }

    #[test]
    fn versao_mais_nova_fica_intacta() {
        let dir = tempfile::tempdir().unwrap();
        Connection::open(db(&dir)).unwrap().execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(matches!(Store::open(&db(&dir), BUSY), Err(StoreError::Newer(99))));
        assert_eq!(count(&db(&dir), "PRAGMA user_version"), 99);
        assert_eq!(count(&db(&dir), "SELECT COUNT(*) FROM sqlite_master"), 0);
    }
}
