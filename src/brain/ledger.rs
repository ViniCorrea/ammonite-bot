// Registro de economia (aba Economy): arquivo JSON-lines só de acréscimo, um por season.
// Guarda o que a API só mantém por 7 dias (negócios) ou não guarda (ouro ao longo do tempo,
// motivo de cada negócio). Nunca derruba o bot: erro de disco vira um log e o dado fica em memória.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::world::models::GeHistoryEntry;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    GearBuy { goal: String },
    Purchase,
    Surplus,
    Undercut,
    Old,
    Withdraw { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeRec {
    pub order_id: String,
    pub seller: String,
    pub buyer: String,
    pub code: String,
    pub quantity: i32,
    pub price: i32, // por unidade
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasonRec {
    pub at: String,
    pub character: String,
    pub order_id: Option<String>,
    pub code: String,
    pub quantity: i32,
    pub gold: i32,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcRec {
    pub at: String,
    pub character: String,
    pub code: String,
    pub quantity: i32,
    pub total: i32,
    pub buy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldRec {
    pub at: String,
    pub bank: i32,
    pub hand: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "k")]
pub enum Record {
    Gold(GoldRec),
    Trade(TradeRec),
    Reason(ReasonRec),
    Npc(NpcRec),
}

pub fn file_name(season: Option<i64>) -> String {
    season.map_or_else(|| "economy.jsonl".to_string(), |n| format!("economy-s{n}.jsonl"))
}

/// Número da season no sufixo "#s{n}" da chave de versão do servidor.
pub fn season_of(server_key: &str) -> Option<i64> {
    server_key.rsplit_once("#s")?.1.parse().ok()
}

// Identidade de um negócio no histórico (a API não dá id por venda).
type TradeKey = (String, String, String, i32);

fn key_of(order_id: &str, at: &str, buyer: &str, quantity: i32) -> TradeKey {
    (order_id.to_string(), at.to_string(), buyer.to_string(), quantity)
}

#[derive(Debug, Default)]
pub struct Ledger {
    // PERF: todos os registros ficam em memória (centenas a milhares por season, ~100 B cada);
    // paginar/agregar em disco só valeria com ordens de grandeza a mais.
    records: Vec<Record>,
    path: Option<PathBuf>,
    account: String,
    roster: Vec<String>,
    // Ouro na mão por personagem (último informado).
    hand: HashMap<String, i32>,
    seen: HashSet<TradeKey>,
    last_gold: Option<(i32, i32)>,
    // O arquivo termina no meio de uma linha: o próximo acréscimo começa com '\n'.
    torn: bool,
    write_failed: bool,
}

impl Ledger {
    pub fn in_memory(account: &str, roster: &[String]) -> Ledger {
        Ledger { account: account.to_string(), roster: roster.to_vec(), ..Ledger::default() }
    }

    pub fn load(path: PathBuf, account: &str, roster: &[String]) -> Ledger {
        let mut l = Ledger::in_memory(account, roster);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let mut bad = 0usize;
                for line in text.lines().filter(|x| !x.trim().is_empty()) {
                    match serde_json::from_str::<Record>(line) {
                        Ok(r) => l.index(r),
                        Err(_) => bad += 1,
                    }
                }
                l.torn = !text.is_empty() && !text.ends_with('\n');
                if bad > 0 {
                    tracing::warn!(event = "economy", bad_lines = bad, "economia: {bad} linha(s) ilegível(is) no registro, ignoradas");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(event = "economy", error = %e, "economia: não consegui ler o registro: {e}"),
        }
        l.path = Some(path);
        l
    }

    pub fn account(&self) -> &str { &self.account }

    pub fn set_account(&mut self, account: &str) {
        if !account.is_empty() {
            self.account = account.to_string();
        }
    }

    pub fn records(&self) -> &[Record] { &self.records }

    // Guarda em memória mantendo os índices (dedupe, último ouro).
    fn index(&mut self, r: Record) {
        match &r {
            Record::Trade(t) => {
                self.seen.insert(key_of(&t.order_id, &t.at, &t.buyer, t.quantity));
            }
            Record::Gold(g) => self.last_gold = Some((g.bank, g.hand)),
            Record::Reason(_) | Record::Npc(_) => {}
        }
        self.records.push(r);
    }

    // PERF: abre o arquivo a cada linha; são poucas por refresh (I/O-bound), e assim nada fica
    // em buffer quando o processo morre.
    fn push(&mut self, r: Record) {
        if let Some(path) = &self.path {
            let mut line = String::new();
            if self.torn {
                line.push('\n');
            }
            line.push_str(&serde_json::to_string(&r).unwrap_or_default());
            line.push('\n');
            let written = std::fs::OpenOptions::new().create(true).append(true).open(path)
                .and_then(|mut f| f.write_all(line.as_bytes()));
            match written {
                Ok(()) => self.torn = false,
                Err(e) if !self.write_failed => {
                    self.write_failed = true;
                    tracing::error!(event = "economy", error = %e, "economia: não consegui gravar o registro: {e}");
                }
                Err(_) => {}
            }
        }
        self.index(r);
    }

    pub fn add_history(&mut self, entries: &[GeHistoryEntry]) {
        // Mais antigos primeiro: o arquivo fica em ordem de tempo.
        let mut entries: Vec<&GeHistoryEntry> = entries.iter().collect();
        entries.sort_by(|a, b| a.sold_at.cmp(&b.sold_at));
        for e in entries {
            if !self.seen.contains(&key_of(&e.order_id, &e.sold_at, &e.buyer, e.quantity)) {
                self.push(Record::Trade(TradeRec {
                    order_id: e.order_id.clone(), seller: e.seller.clone(), buyer: e.buyer.clone(),
                    code: e.code.clone(), quantity: e.quantity, price: e.price, at: e.sold_at.clone(),
                }));
            }
        }
    }

    pub fn add_reason(&mut self, r: ReasonRec) { self.push(Record::Reason(r)); }

    pub fn add_npc(&mut self, r: NpcRec) { self.push(Record::Npc(r)); }

    pub fn clear_hands(&mut self) { self.hand.clear(); }

    pub fn note_hand(&mut self, who: &str, gold: i32) { self.hand.insert(who.to_string(), gold); }

    /// Ouro na mão somado, só quando TODOS os personagens já informaram.
    pub fn hand_total(&self) -> Option<i32> {
        self.roster.iter().map(|n| self.hand.get(n).copied()).sum()
    }

    pub fn sample_gold(&mut self, bank: i32, at: DateTime<Utc>) {
        let Some(hand) = self.hand_total() else { return };
        if self.last_gold != Some((bank, hand)) {
            self.push(Record::Gold(GoldRec { at: at.to_rfc3339_opts(SecondsFormat::Secs, true), bank, hand }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::GeHistoryEntry;
    use chrono::{TimeZone, Utc};

    fn roster() -> Vec<String> { vec!["a".into(), "b".into()] }

    fn sale(order: &str, qty: i32) -> GeHistoryEntry {
        GeHistoryEntry { order_id: order.into(), seller: "me".into(), buyer: "x".into(), code: "sap".into(),
            quantity: qty, price: 2, sold_at: "2026-11-28T12:50:00Z".into() }
    }

    fn reason() -> ReasonRec {
        ReasonRec { at: "2026-12-05T00:00:00Z".into(), character: "a".into(), order_id: Some("o1".into()),
            code: "sap".into(), quantity: 1, gold: 2, reason: Reason::GearBuy { goal: "copper_helmet".into() } }
    }

    fn trades(l: &Ledger) -> usize { l.records().iter().filter(|r| matches!(r, Record::Trade(_))).count() }

    #[test]
    fn reload_returns_what_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("economy.jsonl");
        let mut l = Ledger::load(path.clone(), "me", &roster());
        l.add_history(&[sale("o1", 1)]);
        l.add_reason(reason());
        l.add_npc(NpcRec { at: "2026-12-05T00:00:00Z".into(), character: "a".into(), code: "egg".into(), quantity: 3, total: 6, buy: false });
        l.note_hand("a", 10);
        l.note_hand("b", 5);
        l.sample_gold(100, Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap());
        assert_eq!(l.records().len(), 4);
        assert_eq!(Ledger::load(path, "me", &roster()).records(), l.records());
    }

    #[test]
    fn history_is_deduplicated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("economy.jsonl");
        let mut l = Ledger::load(path.clone(), "me", &roster());
        l.add_history(&[sale("o1", 1), sale("o1", 2)]);
        l.add_history(&[sale("o1", 1), sale("o1", 2)]);
        assert_eq!(trades(&l), 2);
        let mut l = Ledger::load(path, "me", &roster());
        l.add_history(&[sale("o1", 1), sale("o1", 2)]);
        assert_eq!(trades(&l), 2);
    }

    #[test]
    fn corrupt_last_line_is_skipped_and_append_still_works() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("economy.jsonl");
        Ledger::load(path.clone(), "me", &roster()).add_history(&[sale("o1", 1)]);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("{\"k\":\"Tra");
        std::fs::write(&path, text).unwrap();
        let mut l = Ledger::load(path.clone(), "me", &roster());
        assert_eq!(trades(&l), 1);
        l.add_history(&[sale("o2", 1)]);
        assert_eq!(trades(&Ledger::load(path, "me", &roster())), 2);
    }

    #[test]
    fn gold_waits_for_every_character_and_skips_unchanged() {
        let mut l = Ledger::in_memory("me", &roster());
        let at = Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap();
        l.note_hand("a", 10);
        l.sample_gold(100, at);
        assert!(l.records().is_empty(), "falta o ouro de b");
        l.note_hand("b", 5);
        l.sample_gold(100, at);
        l.sample_gold(100, at);
        assert_eq!(l.records(), &[Record::Gold(GoldRec { at: "2026-12-05T00:00:00Z".into(), bank: 100, hand: 15 })]);
    }

    #[test]
    fn season_names_the_file() {
        assert_eq!(season_of("5.0#s9"), Some(9));
        assert_eq!(season_of("5.0"), None);
        assert_eq!(file_name(Some(9)), "economy-s9.jsonl");
        assert_eq!(file_name(None), "economy.jsonl");
    }

    #[test]
    fn unwritable_path_keeps_working() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Ledger::load(dir.path().to_path_buf(), "me", &roster());
        l.add_history(&[sale("o1", 1)]);
        assert_eq!(trades(&l), 1);
    }
}
