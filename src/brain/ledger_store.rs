// Dados da aba Economia vivos no processo: o registro em disco, as últimas leituras (persistidas
// para a tela abrir com o bot parado) e o histórico de preço SÓ de exibição. Fica fora do
// `AccountState` de propósito: nada daqui alimenta decisão de compra/venda, e a escrita em disco
// não acontece sob o lock da conta.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use protocol::{EconomyView, ItemQty, MerchantView, PendingView};
use serde::{Deserialize, Serialize};

use crate::brain::ledger::{self, Ledger};
use crate::brain::ledger_view::{build_view, stamp, Readings};
use crate::models::BankDetails;
use crate::world::models::{ActiveEvent, GeHistoryEntry, GeOrder, PendingItem};

const LAST_FILE: &str = "economy-last.json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    account: String,
    readings: Readings,
}

/// O que o refresh do mercado já sabia (copiado do estado de conta).
#[derive(Debug, Default)]
pub struct Observed {
    pub book_read: bool,
    pub bank: Option<BankDetails>,
    /// Saldo confiável (leitura ou resposta de saque).
    pub bank_gold: Option<i32>,
    pub own_orders: Vec<GeOrder>,
    pub rivals: HashMap<String, i32>,
    /// Preço típico pelo histórico que o mercado já usa.
    pub typical: HashMap<String, f64>,
    pub mine: HashSet<String>,
    pub spent_today: i32,
    pub hands: Vec<(String, i32)>,
    pub npcs: HashSet<String>,
}

/// Leituras extras da aba; `None` = não lida ou falhou (mantém o valor anterior).
#[derive(Debug, Default)]
pub struct Extras {
    pub trades: Option<Vec<GeHistoryEntry>>,
    pub pending: Option<Vec<PendingItem>>,
    pub slots_used: Option<u32>,
    pub events: Option<Vec<ActiveEvent>>,
    pub display: Vec<(String, Vec<GeHistoryEntry>)>,
}

#[derive(Debug)]
pub struct EconomyStore {
    ledger: Ledger,
    readings: Readings,
    display_typical: HashMap<String, f64>,
    last_path: PathBuf,
    write_failed: bool,
}

// Sem a season (versão do servidor ilegível no boot): continua no arquivo da maior já gravada.
fn latest_season(dir: &Path) -> Option<i64> {
    std::fs::read_dir(dir).ok()?.filter_map(|e| {
        let name = e.ok()?.file_name().into_string().ok()?;
        name.strip_prefix("economy-s")?.strip_suffix(".jsonl")?.parse::<i64>().ok()
    }).max()
}

impl EconomyStore {
    pub fn load(dir: &Path, season: Option<i64>, roster: &[String], now: DateTime<Utc>) -> EconomyStore {
        let season = season.or_else(|| latest_season(dir));
        let last_path = dir.join(LAST_FILE);
        let mut saved: Saved = std::fs::read_to_string(&last_path).ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // O teto diário zera por dia UTC: gasto de ontem não é "hoje".
        let today = stamp(now);
        if saved.readings.as_of.as_deref().is_none_or(|at| at.get(..10) != today.get(..10)) {
            saved.readings.spent_today = 0;
        }
        // "mine" é por processo: depois de reiniciar o bot não cancela as ordens antigas.
        saved.readings.mine.clear();
        EconomyStore {
            ledger: Ledger::load(dir.join(ledger::file_name(season)), &saved.account, roster),
            readings: saved.readings,
            display_typical: HashMap::new(),
            last_path,
            write_failed: false,
        }
    }

    pub fn set_account(&mut self, account: &str) { self.ledger.set_account(account); }

    pub fn ledger_mut(&mut self) -> &mut Ledger { &mut self.ledger }

    pub fn view(&self, now: DateTime<Utc>) -> EconomyView {
        build_view(self.ledger.records(), &self.readings, self.ledger.account(), now)
    }

    /// Absorve um refresh, grava e devolve a vista nova.
    pub fn apply(&mut self, o: Observed, x: Extras, now: DateTime<Utc>) -> EconomyView {
        let r = &mut self.readings;
        if o.book_read {
            r.as_of = Some(stamp(now));
        }
        if let Some(bank) = o.bank {
            r.bank = Some(bank);
        }
        // Só o saldo confiável DESTA rodada entra no gráfico; o salvo serve só aos cartões.
        let sampled_bank = o.bank_gold;
        r.bank_gold = o.bank_gold.or(r.bank_gold);
        r.orders = o.own_orders;
        r.rivals = o.rivals;
        r.mine = o.mine;
        r.spent_today = o.spent_today;
        r.bank_slots_used = x.slots_used.or(r.bank_slots_used);

        for (code, entries) in x.display {
            match crate::world::market::typical_price(&entries) {
                Some(t) => self.display_typical.insert(code, t),
                None => self.display_typical.remove(&code),
            };
        }
        // O histórico do mercado ganha do de exibição; ordem sem nenhum dos dois fica sem preço.
        // PERF: reconstrói o mapa a cada refresh (≤ 100 ordens próprias).
        r.typical = r.orders.iter()
            .filter_map(|ord| {
                let t = o.typical.get(&ord.code).or_else(|| self.display_typical.get(&ord.code))?;
                Some((ord.code.clone(), *t))
            })
            .collect();

        if let Some(pending) = x.pending {
            r.pending = pending.into_iter().filter(|p| p.claimed_at.is_none()).map(|p| PendingView {
                id: p.id,
                source: p.source,
                description: p.description,
                gold: p.gold,
                items: p.items.into_iter().map(|i| ItemQty { code: i.code, quantity: i.quantity }).collect(),
            }).collect();
        }
        if let Some(events) = x.events {
            r.merchants = events.into_iter().filter(|e| o.npcs.contains(&e.code))
                .map(|e| MerchantView { code: e.code, expires_at: e.expiration })
                .collect();
        }

        if let Some(trades) = x.trades {
            self.ledger.add_history(&trades);
        }
        // `hands` traz quem já informou nesta rodada: o ouro de uma rodada anterior não vale.
        self.ledger.clear_hands();
        for (who, gold) in o.hands {
            self.ledger.note_hand(&who, gold);
        }
        if let Some(hand) = self.ledger.hand_total() {
            r.hand_gold = Some(hand);
        }
        if let Some(bank) = sampled_bank {
            self.ledger.sample_gold(bank, now);
        }
        self.save();
        self.view(now)
    }

    // PERF: regrava o JSON inteiro (poucos KB) a cada refresh; troca atômica por rename.
    fn save(&mut self) {
        let saved = serde_json::json!({ "account": self.ledger.account(), "readings": &self.readings });
        let tmp = self.last_path.with_extension("json.tmp");
        let written = std::fs::write(&tmp, saved.to_string()).and_then(|()| std::fs::rename(&tmp, &self.last_path));
        if let Err(e) = written
            && !self.write_failed
        {
            self.write_failed = true;
            tracing::error!(event = "economy", error = %e, "economia: não consegui gravar as últimas leituras: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(bank: Option<i32>, hands: &[(&str, i32)]) -> Observed {
        Observed {
            book_read: true,
            bank_gold: bank,
            hands: hands.iter().map(|(n, g)| (n.to_string(), *g)).collect(),
            ..Observed::default()
        }
    }

    #[test]
    fn an_untrusted_bank_balance_makes_no_gold_sample() {
        let dir = tempfile::tempdir().unwrap();
        let roster = vec!["a".to_string()];
        let mut s = EconomyStore::load(dir.path(), Some(8), &roster, Utc::now());
        s.apply(seen(Some(100), &[("a", 5)]), Extras::default(), Utc::now());
        // Reinício: o saldo salvo existe, mas esta rodada não leu o banco.
        let mut s = EconomyStore::load(dir.path(), Some(8), &roster, Utc::now());
        let v = s.apply(seen(None, &[("a", 50)]), Extras::default(), Utc::now());
        assert_eq!(v.gold_all.iter().map(|p| p.total).collect::<Vec<_>>(), vec![105]);
        assert_eq!((v.bank_gold, v.hand_gold), (Some(100), Some(50)), "os cartões seguem com o último dado");
    }

    #[test]
    fn hand_gold_from_an_earlier_run_makes_no_gold_sample() {
        let dir = tempfile::tempdir().unwrap();
        let roster = vec!["a".to_string(), "b".to_string()];
        let mut s = EconomyStore::load(dir.path(), Some(8), &roster, Utc::now());
        s.apply(seen(Some(100), &[("a", 5), ("b", 7)]), Extras::default(), Utc::now());
        // Stop + Start: só "a" informou nesta rodada; o ouro antigo de "b" não vale.
        let v = s.apply(seen(Some(200), &[("a", 5)]), Extras::default(), Utc::now());
        assert_eq!(v.gold_all.iter().map(|p| p.total).collect::<Vec<_>>(), vec![112]);
    }
}
