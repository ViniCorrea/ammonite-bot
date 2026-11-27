// Estado da economia no live_loop (slice 4, Task 5): o snapshot de mercado e tudo que precisa
// sobreviver entre ticks — ordens próprias, gasto do dia, compras recentes, skip-list de mercado.
//
// A L1 (brain::utility) continua SEM estado: lê `market()`, `own_orders()`, `stale_order()`,
// `recently_bought()` e `spent_today()` daqui a cada tick, pelo WorldState. Este módulo é o único
// que fala com a API de DADOS do mercado, e com cadência controlada (rate limit: dados 200/min):
//   - book do GE: 1 GET paginado a cada MARKET_REFRESH_TICKS (ou 1 extra depois de uma compra /
//     ordem sumida — o book mudou);
//   - ordens próprias (GET /my/grandexchange/orders): junto com o book;
//   - itens de NPC: 1 vez por sessão (tabela estática; repete só se falhou);
//   - histórico: só itens da cadeia da meta + inventário que TÊM listagem no book, no máximo
//     MAX_HISTORY_CALLS por refresh (e um complemento único quando a meta muda).
// Falha de leitura: mantém o snapshot anterior, loga uma vez, não conta no circuit-breaker.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};

use crate::brain::executor::Trade;
use crate::brain::step::Step;
use crate::client::{ActionClient, DataClient, GameError};
use crate::models::{InventorySlot, TASKS_COIN};
use crate::world::knowledge::Knowledge;
#[cfg(test)]
use crate::world::market::{may_spend, DAILY_SPEND_CAP, STALE_ORDER_TICKS};
use crate::world::market::{Market, MARKET_REFRESH_TICKS};
use crate::world::models::{GeHistoryEntry, GeOrder, NpcItem};

/// Um código comprado não é vendido nos próximos N ticks (anti compra → revenda).
pub(crate) const RECENT_BUY_TICKS: usize = 100;
/// Teto de GETs de histórico por refresh (rate limit de dados: 200/min por IP).
pub(crate) const MAX_HISTORY_CALLS: usize = 10;
/// Falha de mercado que NÃO é recusa de regra: a chave sai por esta janela de ticks.
pub(crate) const MARKET_SKIP_WINDOW: usize = 20;
/// Recusas no MESMO tick que pausam a economia por MARKET_SKIP_WINDOW ticks. Recusa não avança o
/// tick nem paga cooldown (o live_loop dá `continue`); sem este freio, uma série de chaves
/// diferentes recusadas (tile do GE errado, ouro lido errado...) giraria sem pausa contra o rate
/// limit de ações.
pub(crate) const MAX_REFUSALS_PER_TICK: u32 = 3;
/// Depois de cancelar uma ordem, o código fica este tanto sem ser relistado nem recancelado
/// (sem ciclo cancel → repost → cancel).
pub(crate) const CANCEL_COOLDOWN_TICKS: usize = 200;
/// Snapshot mais velho que isto (leituras do book falhando) é descartado: economia parada.
pub(crate) const MARKET_MAX_AGE_TICKS: usize = 3 * MARKET_REFRESH_TICKS;

/// Gasto do dia (UTC). Zera quando o dia vira PARA FRENTE; relógio voltando não zera (um ajuste
/// de relógio não pode liberar um teto novo). Custos negativos não descontam.
#[derive(Debug, Default)]
pub(crate) struct SpendLedger {
    day: Option<NaiveDate>,
    spent: i32,
}

impl SpendLedger {
    pub(crate) fn spent(&mut self, now: DateTime<Utc>) -> i32 {
        self.roll(now);
        self.spent
    }

    pub(crate) fn add(&mut self, now: DateTime<Utc>, cost: i32) {
        self.roll(now);
        self.spent = self.spent.saturating_add(cost.max(0));
    }

    fn roll(&mut self, now: DateTime<Utc>) {
        let d = now.date_naive();
        if self.day.is_none_or(|day| d > day) {
            self.day = Some(d);
            self.spent = 0;
        }
    }
}

/// Estado de economia que SOBREVIVE a um reinício do live_loop pelo supervisor (slice 5): gasto
/// do dia, maior custo pago por código e renda de vendas. Criado UMA vez por processo em `main`
/// e passado a cada execução — senão um circuit-breaker → reinício zeraria o teto diário.
/// A Task 2 troca isto pelo AccountHandle compartilhado completo, MANTENDO este ponto de criação
/// (main, fora da closure reiniciável). O lock nunca atravessa um `.await` (só métodos síncronos).
#[derive(Debug, Default)]
pub struct CarriedEconomy {
    ledger: SpendLedger,
    bought_cost: Vec<(String, i32)>,
    sales_income: i32,
}

pub type SharedEconomy = std::sync::Arc<std::sync::Mutex<CarriedEconomy>>;

pub fn new_shared_economy() -> SharedEconomy { SharedEconomy::default() }

// Lock tolerante a envenenamento: um pânico de outra task no meio de uma escrita não pode travar
// a contabilidade (os campos são somas/máximos — o pior caso é um valor já atualizado).
fn lock(c: &SharedEconomy) -> std::sync::MutexGuard<'_, CarriedEconomy> {
    c.lock().unwrap_or_else(|e| e.into_inner())
}

/// Chave do skip-list de mercado: o que exatamente falhou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MarketKey {
    Order(String),  // compra de uma ordem do GE
    NpcBuy(String), // compra de um item do NPC
    Sell(String),   // venda de um item (NPC ou GE)
    Cancel(String), // cancelamento de uma ordem própria
}

/// O passo é de mercado? Então a chave do skip-list dele.
pub(crate) fn market_key(step: &Step) -> Option<MarketKey> {
    match step {
        Step::GeBuy { id, .. } => Some(MarketKey::Order(id.clone())),
        Step::NpcBuy { code, .. } => Some(MarketKey::NpcBuy(code.clone())),
        Step::GeCreateSell { code, .. } | Step::NpcSell { code, .. } => Some(MarketKey::Sell(code.clone())),
        Step::GeCancel { id } => Some(MarketKey::Cancel(id.clone())),
        _ => None,
    }
}

/// Códigos cujo histórico interessa: a cadeia da meta de gear (o que pode ser COMPRADO; ordem
/// do BTreeMap = determinística) e depois o inventário (o que pode ser VENDIDO), sem tasks_coin,
/// sem repetição. O corte (só listados, no máximo MAX_HISTORY_CALLS) é feito no refresh.
// PERF: DFS da cadeia + varredura do inventário; 1x por tick, dezenas de códigos.
pub(crate) fn history_wanted(k: &Knowledge, goal_item: Option<&str>, inventory: &[InventorySlot]) -> Vec<String> {
    let mut out: Vec<String> = goal_item
        .map(|g| crate::brain::utility::chain_per_craft(k, g).into_keys().collect())
        .unwrap_or_default();
    let mut inv: Vec<&str> = inventory.iter()
        .filter(|s| s.quantity > 0 && !s.code.is_empty() && s.code != TASKS_COIN)
        .map(|s| s.code.as_str()).collect();
    inv.sort_unstable();
    for c in inv {
        if !out.iter().any(|o| o == c) {
            out.push(c.to_string());
        }
    }
    out
}

pub(crate) struct Economy {
    enabled: bool,
    account: String,
    ge_tile: Option<(i32, i32)>,
    npc_tiles: HashMap<String, (i32, i32)>,
    // Dados crus da última leitura bem-sucedida (o snapshot é reconstruído a partir deles).
    orders: Vec<GeOrder>,
    npc_items: Option<Vec<NpcItem>>,
    history: HashMap<String, Vec<GeHistoryEntry>>,
    market: Option<Market>,
    orders_read_at: Option<usize>,
    orders_due: bool,
    history_due: bool,
    history_goals: HashSet<String>,
    own_orders: Vec<GeOrder>,
    first_seen: HashMap<String, usize>,
    recent: Vec<(String, usize)>,
    // (chave, None = sessão inteira | Some(t) = até o tick t, exclusive).
    skips: Vec<(MarketKey, Option<usize>)>,
    // Ordens que ESTE processo criou: só elas podem ser canceladas (nunca as postas à mão, de
    // outro personagem ou de uma sessão anterior).
    created: HashSet<String>,
    // (código, até o tick): cooldown pós-cancelamento — nem recancela ordem desse código.
    cancel_cooldown: Vec<(String, usize)>,
    // Compras cujo item não apareceu no inventário: (código, quantidade antes, tick da compra).
    deliveries: Vec<(String, i32, usize)>,
    // Tick da última leitura bem-sucedida do book (idade do snapshot).
    last_ok_read: Option<usize>,
    // Ouro do BANCO (as vendas no GE caem aqui — Task 6). Lido a cada refresh e sobrescrito pela
    // resposta de cada saque. Velho só SUBESTIMA (preenchimentos só aumentam): seguro para gastar.
    bank_gold: i32,
    // A base é confiável para medir renda? false no início e depois de um saque que falhou.
    bank_known: bool,
    bank_due: bool,
    // Ouro que apareceu no banco sem ação do bot (vendas no GE) nesta sessão.
    // Cópia local de `carried.sales_income` (escrita nos dois a cada mudança).
    sales_income: i32,
    // Maior preço unitário pago por código nesta sessão (nunca vender abaixo dele).
    // Cópia local de `carried.bought_cost`: a L1 a empresta como `&[..]` (não dá através do lock).
    // PERF: a escrita duplica (local + compartilhado) — só em compras, cold path.
    bought_cost: Vec<(String, i32)>,
    // Gasto do dia (+ as cópias acima): sobrevive a reinícios do live_loop (ver CarriedEconomy).
    carried: SharedEconomy,
    failing: bool,
    has_data: bool,
    // (tick, recusas nesse tick) e a pausa vigente (market None até o tick dado).
    refusals: (usize, u32),
    paused_until: Option<usize>,
}

impl Economy {
    /// Ligada só com a conta conhecida (exclusão das ordens próprias) e algum tile de mercado.
    // Só testes: em produção o live_loop sempre passa o `carried` que sobrevive a reinícios.
    #[cfg(test)]
    pub(crate) fn new(k: &Knowledge, account: &str) -> Economy {
        Economy::with_carried(k, account, new_shared_economy())
    }

    /// Como `new`, continuando o estado que sobrevive a reinícios (`carried`).
    pub(crate) fn with_carried(k: &Knowledge, account: &str, carried: SharedEconomy) -> Economy {
        let (sales_income, bought_cost) = {
            let g = lock(&carried);
            (g.sales_income, g.bought_cost.clone())
        };
        let account = account.trim().to_string();
        let enabled = !account.is_empty() && (k.ge_tile().is_some() || !k.npc_tiles().is_empty());
        Economy {
            enabled, account, ge_tile: k.ge_tile(), npc_tiles: k.npc_tiles().clone(),
            orders: Vec::new(), npc_items: None, history: HashMap::new(), market: None,
            orders_read_at: None, orders_due: false, history_due: false, history_goals: HashSet::new(),
            own_orders: Vec::new(), first_seen: HashMap::new(), recent: Vec::new(), skips: Vec::new(),
            carried, failing: false, has_data: false,
            refusals: (0, 0), paused_until: None, created: HashSet::new(), cancel_cooldown: Vec::new(),
            deliveries: Vec::new(), last_ok_read: None, bank_gold: 0, bank_known: false, bank_due: false,
            sales_income, bought_cost,
        }
    }

    pub(crate) fn enabled(&self) -> bool { self.enabled }
    pub(crate) fn market(&self) -> Option<&Market> { self.market.as_ref() }
    pub(crate) fn own_orders(&self) -> &[GeOrder] { &self.own_orders }
    pub(crate) fn spent_today(&mut self, now: DateTime<Utc>) -> i32 { lock(&self.carried).ledger.spent(now) }
    pub(crate) fn bank_gold(&self) -> i32 { self.bank_gold }
    /// Ouro do banco que conta na riqueza (reserva/may_spend): o saldo lido SÓ se confiável.
    /// Nunca lido, ou incerto (saque falhou e ainda não houve releitura OK) → 0: um saque que
    /// chegou ao servidor com a resposta perdida já está na mão; contar o banco velho
    /// superestimaria a riqueza nesse valor (review). Subestimar é seguro.
    pub(crate) fn bank_for_wealth(&self) -> i32 { if self.bank_known { self.bank_gold } else { 0 } }
    pub(crate) fn sales_income(&self) -> i32 { self.sales_income }
    pub(crate) fn bought_cost(&self) -> &[(String, i32)] { &self.bought_cost }

    /// Trecho de economia do resumo final do live_loop ("" com a economia desligada). A renda de
    /// vendas serve à re-medição de GOLD_PER_ACTION.
    pub(crate) fn summary(&mut self, now: DateTime<Utc>) -> String {
        if !self.enabled {
            return String::new();
        }
        format!(" economia: banco={} vendas_creditadas_sessão={} gasto_hoje={}/{}",
            self.bank_gold(), self.sales_income(), self.spent_today(now), crate::world::market::DAILY_SPEND_CAP)
    }

    /// Saque de ouro (para uma compra) recusado/falhou: a COMPRA (`buy`) sai por uma janela de
    /// MARKET_SKIP_WINDOW ticks e o saldo do banco é relido no próximo refresh. Devolve se foi
    /// recusa (sem strike no breaker).
    pub(crate) fn on_withdraw_failure(&mut self, buy: Option<MarketKey>, err: &GameError, tick: usize) -> bool {
        self.bank_uncertain();
        if let Some(key) = buy {
            if let Some(m) = self.market.as_mut() {
                exclude(m, &key);
            }
            self.skips.retain(|(k, _)| *k != key);
            self.skips.push((key, Some(tick + MARKET_SKIP_WINDOW)));
        }
        err.is_market_refusal()
    }

    /// Saldo do banco informado pela resposta de um saque/depósito de ouro do PRÓPRIO bot: vira a
    /// nova base (não é renda).
    pub(crate) fn set_bank_gold_from_response(&mut self, quantity: i32) {
        self.bank_gold = quantity.max(0);
        self.bank_known = true;
    }

    /// Saque de ouro falhou: o saldo é incerto. Relê o banco no próximo refresh, como base nova.
    pub(crate) fn bank_uncertain(&mut self) {
        self.bank_known = false;
        self.bank_due = true;
    }

    // Leitura de GET /my/bank. Subiu sem ação do bot → venda creditada (renda da sessão).
    fn observe_bank(&mut self, gold: i32) {
        if self.bank_known && gold > self.bank_gold {
            let x = gold - self.bank_gold;
            self.sales_income += x;
            lock(&self.carried).sales_income = self.sales_income;
            crate::live_log::log_line(&format!("economia: vendas creditaram {x} ouro no banco (sessão: {})", self.sales_income));
        }
        self.bank_gold = gold.max(0);
        self.bank_known = true;
    }

    /// Meta de gear do tick. Meta NOVA (nunca vista nesta sessão) pede um complemento de histórico
    /// no próximo refresh — uma vez por meta, sem reler o book.
    pub(crate) fn note_goal(&mut self, item: Option<&str>) {
        if let Some(item) = item
            && self.enabled
            && self.history_goals.insert(item.to_string())
        {
            self.history_due = true;
        }
    }

    /// Lê o que estiver vencido (ver cabeçalho) e reconstrói o snapshot. Nunca falha: erro de
    /// leitura mantém os dados anteriores e só é logado na primeira vez de uma sequência.
    pub(crate) async fn refresh<C: ActionClient + DataClient>(&mut self, client: &C, tick: usize, wanted: &[String]) {
        if !self.enabled {
            return;
        }
        let scheduled = self.orders_read_at.is_none_or(|t| tick >= t + MARKET_REFRESH_TICKS);
        let pause_over = self.paused_until.is_some_and(|u| tick >= u);
        let too_old = self.market.is_some() && self.last_ok_read.is_some_and(|t| tick >= t + MARKET_MAX_AGE_TICKS);
        if !(scheduled || self.orders_due || self.history_due || pause_over || too_old || self.bank_due) {
            return;
        }
        // Ouro do banco: +1 leitura por refresh (ou quando um saque deixou o saldo incerto).
        // A pendência só sai com leitura OK: falhou → tenta de novo no próximo tick (1 por tick).
        if scheduled || self.bank_due {
            match client.get_bank_details().await {
                Ok(b) => { self.observe_bank(b.gold); self.bank_due = false; }
                Err(e) => self.log_failure("ouro do banco", &e),
            }
        }
        let mut changed = false;
        // Para a linha de log do refresh (verificação ao vivo: cadência e custo em leituras).
        let mut book_read: Option<usize> = None;
        let mut npc_read = false;
        let mut history_calls = 0usize;
        if scheduled || self.orders_due {
            // Falha também conta como leitura: não martela a API a cada tick.
            self.orders_read_at = Some(tick);
            self.orders_due = false;
            match client.get_ge_orders().await {
                Ok(o) => {
                    book_read = Some(o.len());
                    self.orders = o;
                    changed = true;
                    self.failing = false;
                    self.has_data = true;
                    self.last_ok_read = Some(tick);
                }
                Err(e) => self.log_failure("book do GE", &e),
            }
            if self.ge_tile.is_some() {
                match client.get_my_ge_orders().await {
                    Ok(mine) => {
                        for o in &mine {
                            self.first_seen.entry(o.id.clone()).or_insert(tick);
                        }
                        self.first_seen.retain(|id, _| mine.iter().any(|o| &o.id == id));
                        self.own_orders = mine;
                    }
                    Err(e) => self.log_failure("ordens próprias", &e),
                }
            }
            if self.npc_items.is_none() && !self.npc_tiles.is_empty() {
                match client.get_npc_items().await {
                    Ok(items) => { self.npc_items = Some(items); changed = true; self.has_data = true; npc_read = true; }
                    Err(e) => self.log_failure("itens de NPC", &e),
                }
            }
        }
        if scheduled || self.history_due {
            self.history_due = false;
            // Só códigos com listagem de OUTRA conta no book (sem listagem, a mediana não muda
            // nenhuma decisão de compra nem de venda no GE).
            let own = self.account.to_ascii_lowercase();
            let listed = |code: &str| self.orders.iter().any(|o| o.is_sell() && o.code == code
                && o.account.as_deref().is_none_or(|a| a.trim().to_ascii_lowercase() != own));
            let codes: Vec<String> = wanted.iter().filter(|c| listed(c)).take(MAX_HISTORY_CALLS).cloned().collect();
            for code in codes {
                history_calls += 1;
                match client.get_ge_history(&code).await {
                    Ok(h) => { self.history.insert(code, h); changed = true; }
                    Err(e) => { self.log_failure("histórico", &e); break; }
                }
            }
        }
        if book_read.is_some() || history_calls > 0 {
            self.log_refresh(tick, book_read, history_calls, npc_read);
        }
        self.skips.retain(|(_, until)| until.is_none_or(|u| tick < u));
        self.cancel_cooldown.retain(|(_, until)| tick < *until);
        if self.last_ok_read.is_some_and(|t| tick >= t + MARKET_MAX_AGE_TICKS) {
            // O book não é lido há 3 refreshes: preço velho demais para gastar/vender com ele.
            if self.market.is_some() {
                crate::live_log::log_line("economia: snapshot do mercado velho demais (leituras falhando) — economia parada até ler de novo");
            }
            self.market = None;
            return;
        }
        if self.paused_until.is_some_and(|u| tick < u) {
            self.market = None; // pausa vigente: os dados lidos ficam guardados para depois
            return;
        }
        self.paused_until = None;
        if changed || self.has_data {
            self.rebuild();
        }
    }

    // Linha de log de um refresh (cadência e custo em leituras de dados, limite 200/min por IP).
    // `book` = nº de ordens lidas (None = book não lido neste refresh); páginas de 100.
    fn log_refresh(&self, tick: usize, book: Option<usize>, history_calls: usize, npc_read: bool) {
        // tick + 1: mesma numeração das linhas "[n]" do live_loop.
        crate::live_log::log_line(&refresh_line(tick + 1, book, self.own_orders.len(), history_calls, npc_read));
    }

    fn log_failure(&mut self, what: &str, e: &GameError) {
        if !self.failing {
            crate::live_log::log_line(&format!("economia: falha lendo {what} (mantém o snapshot anterior): {e}"));
        }
        self.failing = true;
    }

    // Snapshot a partir dos dados crus + exclusões vigentes do skip-list.
    // PERF: Market::build O(ordens log ordens) — só quando algo foi lido (≤ 1x a cada ~20 ticks).
    fn rebuild(&mut self) {
        let npcs = self.npc_items.as_deref().unwrap_or(&[]);
        let mut m = Market::build(&self.orders, npcs, &self.history, &self.account, self.ge_tile, &self.npc_tiles);
        for (k, _) in &self.skips {
            exclude(&mut m, k);
        }
        self.market = Some(m);
    }

    /// Ordem de venda própria a cancelar agora (selling::stale_order), fora as que já falharam.
    pub(crate) fn stale_order(&self, tick: usize) -> Option<String> {
        let m = self.market.as_ref()?;
        let blocked = |id: &str| self.skips.iter().any(|(k, _)| matches!(k, MarketKey::Cancel(c) if c == id));
        let cooling = |code: &str| self.cancel_cooldown.iter().any(|(c, until)| c == code && tick < *until);
        // Só as criadas nesta sessão, sem falha de cancelamento e fora do cooldown do código.
        // PERF: clona as ordens próprias elegíveis (≤ 100) por tick; cold path.
        let open: Vec<GeOrder> = self.own_orders.iter()
            .filter(|o| self.created.contains(&o.id) && !blocked(&o.id) && !cooling(&o.code))
            .cloned().collect();
        crate::brain::selling::stale_order(&open, m, tick, &self.first_seen)
    }

    /// Códigos comprados nos últimos RECENT_BUY_TICKS ticks (esquece os mais velhos).
    pub(crate) fn recently_bought(&mut self, tick: usize) -> Vec<String> {
        self.recent.retain(|(_, t)| tick < t + RECENT_BUY_TICKS);
        let mut out: Vec<String> = self.recent.iter().map(|(c, _)| c.clone()).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Passo de mercado deu certo. Compra: contabiliza o custo (o MAIOR entre o total da
    /// resposta, o custo planejado e a queda de ouro — na dúvida conta mais, nunca menos), marca
    /// como comprado agora e, se foi no GE, relê o book no próximo tick. Venda no GE: a ordem
    /// criada entra nas ordens próprias (sem esperar o refresh: evita postar o mesmo item de novo).
    /// Cancelamento: sai das ordens próprias. Devolve o custo contabilizado (só compras).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_success(&mut self, step: &Step, trade: Option<&Trade>, planned_cost: i32,
        gold_before: i32, gold_after: i32, tick: usize, now: DateTime<Utc>) -> Option<i32>
    {
        match step {
            Step::GeBuy { .. } | Step::NpcBuy { .. } => {
                let reported = trade.map_or(0, |t| t.total_price);
                let cost = reported.max(planned_cost).max(gold_before.saturating_sub(gold_after)).max(0);
                lock(&self.carried).ledger.add(now, cost);
                let code = match (step, trade) {
                    (_, Some(t)) => Some(t.code.clone()),
                    (Step::NpcBuy { code, .. }, None) => Some(code.clone()),
                    _ => None,
                };
                if let Some(code) = code {
                    let qty = trade.map_or(0, |t| t.quantity);
                    if qty > 0 {
                        // Preço unitário arredondado para CIMA (nunca subestima o custo).
                        let unit = (cost + qty - 1) / qty;
                        match self.bought_cost.iter_mut().find(|(c, _)| *c == code) {
                            Some(e) => e.1 = e.1.max(unit),
                            None => self.bought_cost.push((code.clone(), unit)),
                        }
                        lock(&self.carried).bought_cost = self.bought_cost.clone();
                    }
                    self.recent.push((code, tick));
                }
                if matches!(step, Step::GeBuy { .. }) {
                    self.orders_due = true;
                }
                Some(cost)
            }
            Step::GeCreateSell { code, quantity, price } => {
                if let Some(id) = trade.and_then(|t| t.order_id.clone()) {
                    self.first_seen.insert(id.clone(), tick);
                    self.created.insert(id.clone());
                    self.own_orders.push(GeOrder {
                        id, type_: "sell".into(), account: Some(self.account.clone()), code: code.clone(),
                        quantity: *quantity, price: *price, created_at: String::new(),
                    });
                }
                None
            }
            Step::GeCancel { id } => {
                let code = self.own_orders.iter().find(|o| &o.id == id).map(|o| o.code.clone())
                    .or_else(|| trade.map(|t| t.code.clone()));
                self.own_orders.retain(|o| &o.id != id);
                self.first_seen.remove(id);
                // Cooldown do código: os itens voltaram, mas não são relistados (nem a próxima
                // ordem dele recancelada) por CANCEL_COOLDOWN_TICKS.
                if let Some(code) = code {
                    let until = tick + CANCEL_COOLDOWN_TICKS;
                    self.cancel_cooldown.push((code.clone(), until));
                    let key = MarketKey::Sell(code);
                    if let Some(m) = self.market.as_mut() {
                        exclude(m, &key);
                    }
                    self.skips.retain(|(k, _)| *k != key);
                    self.skips.push((key, Some(until)));
                }
                None
            }
            _ => None,
        }
    }

    /// Passo de mercado falhou. `None` = não é passo de mercado (o live_loop segue o caminho de
    /// sempre). `Some(true)` = recusa de regra (is_market_refusal): chave fora pela SESSÃO, sem
    /// strike no circuit-breaker. `Some(false)` = outro erro: chave fora por MARKET_SKIP_WINDOW
    /// ticks e o caminho normal de falha/breaker. Em ambos a exclusão vale já no snapshot atual.
    /// Compra no GE cuja ordem sumiu/esgotou (404 / quantidade insuficiente) → relê o book.
    pub(crate) fn on_failure(&mut self, step: &Step, err: &GameError, tick: usize) -> Option<bool> {
        let key = market_key(step)?;
        let refusal = err.is_market_refusal();
        let vanished = matches!(step, Step::GeBuy { .. })
            && matches!(err, GameError::Api { code: 404, .. } | GameError::GeNotEnoughInOrder { .. });
        if vanished {
            self.orders_due = true;
        }
        if let Some(m) = self.market.as_mut() {
            exclude(m, &key);
        }
        // Limite de ordens (433) é passageiro (ordens vendem/expiram): só janela, mesmo sendo recusa.
        let session = refusal && !matches!(err, GameError::GeOrderLimit { .. });
        if !self.skips.iter().any(|(k, _)| *k == key) {
            self.skips.push((key, if session { None } else { Some(tick + MARKET_SKIP_WINDOW) }));
        }
        if refusal {
            self.refusals = if self.refusals.0 == tick { (tick, self.refusals.1 + 1) } else { (tick, 1) };
            if self.refusals.1 >= MAX_REFUSALS_PER_TICK {
                self.paused_until = Some(tick + MARKET_SKIP_WINDOW);
                self.market = None;
                crate::live_log::log_line(&format!(
                    "economia: {} recusas seguidas no tick {} — mercado pausado por {} ticks", self.refusals.1, tick + 1, MARKET_SKIP_WINDOW
                ));
            }
        }
        Some(refusal)
    }
}

impl Economy {
    /// Passo de mercado FALHOU e o personagem foi relido: se o ouro caiu (`gold_before − gold_now`
    /// positivo), a ação provavelmente aconteceu no servidor e só a resposta se perdeu — o valor vai
    /// para o gasto do dia (na dúvida, conta) e, numa compra, o código entra em "comprado agora".
    /// Sempre relê o book no próximo tick (o snapshot pode não refletir o que houve).
    pub(crate) fn book_failed_market_step(&mut self, step: &Step, code: Option<&str>, gold_before: i32,
        gold_now: i32, tick: usize, now: DateTime<Utc>)
    {
        if market_key(step).is_none() {
            return;
        }
        self.orders_due = true;
        let drop = gold_before.saturating_sub(gold_now);
        if drop > 0 {
            lock(&self.carried).ledger.add(now, drop);
            crate::live_log::log_line(&format!(
                "economia: passo de mercado falhou mas o ouro caiu {drop} — contabilizado no gasto do dia"
            ));
            if let (Step::GeBuy { .. } | Step::NpcBuy { .. }, Some(code)) = (step, code) {
                self.recent.push((code.to_string(), tick));
            }
        }
    }

    /// Compra deu certo: o item chegou ao inventário (`after > before`)? Se não (ex.: foi para os
    /// pending items), bloqueia nova compra do código até a quantidade subir ou RECENT_BUY_TICKS.
    pub(crate) fn track_delivery(&mut self, code: &str, before: i32, after: i32, tick: usize) {
        self.deliveries.retain(|(c, _, _)| c != code);
        if after <= before {
            crate::live_log::log_line(&format!(
                "economia: compra nao refletiu no inventario ({code}: {before} → {after}); sem nova compra dele por enquanto"
            ));
            self.deliveries.push((code.to_string(), before, tick));
        }
    }

    /// Códigos bloqueados para compra neste tick (ver track_delivery); libera os que chegaram/expiraram.
    pub(crate) fn buy_blocked(&mut self, inventory: &[InventorySlot], tick: usize) -> Vec<String> {
        let qty = |code: &str| inventory.iter().filter(|s| s.code == code).map(|s| s.quantity).sum::<i32>();
        self.deliveries.retain(|(c, before, t)| qty(c) <= *before && tick < t + RECENT_BUY_TICKS);
        self.deliveries.iter().map(|(c, _, _)| c.clone()).collect()
    }
}

fn exclude(m: &mut Market, key: &MarketKey) {
    match key {
        MarketKey::Order(id) => m.exclude_order(id),
        MarketKey::NpcBuy(code) => m.exclude_npc_buy(code),
        MarketKey::Sell(code) => m.exclude_sell(code),
        MarketKey::Cancel(_) => {} // filtrado em stale_order
    }
}

/// Texto da linha de refresh. `book` None = book não lido; leituras = páginas do book (100 por
/// página) + ordens próprias (1, junto com o book) + itens de NPC + históricos.
// PERF: format! aloca; uma linha a cada ~20 ticks, irrelevante.
pub(crate) fn refresh_line(tick: usize, book: Option<usize>, own: usize, history_calls: usize, npc_read: bool) -> String {
    let (book_txt, book_calls) = match book {
        Some(n) => {
            let pages = n.div_ceil(100).max(1);
            (format!("book {n} ordens ({pages} pág.)"), pages + 1)
        }
        None => ("book não lido".to_string(), 0),
    };
    let npc_txt = if npc_read { ", itens de NPC 1" } else { "" };
    let calls = book_calls + history_calls + usize::from(npc_read);
    format!("economia: mercado lido no tick {tick} — {book_txt}, {own} próprias, {history_calls} históricos{npc_txt} — ~{calls} leituras")
}

#[cfg(test)]
mod tests {
    #[test]
    fn refresh_line_reports_orders_own_history_and_data_calls() {
        // Verificação ao vivo: sem linha de refresh no live.log não dá para conferir a cadência
        // nem o custo em chamadas de dados (limite 200/min por IP). Book de 645 ordens = 7 páginas.
        let l = super::refresh_line(40, Some(645), 1, 3, true);
        assert_eq!(l, "economia: mercado lido no tick 40 — book 645 ordens (7 pág.), 1 próprias, 3 históricos, itens de NPC 1 — ~12 leituras");
        // Sem leitura do book (só complemento de histórico): sem páginas.
        let l = super::refresh_line(41, None, 0, 2, false);
        assert_eq!(l, "economia: mercado lido no tick 41 — book não lido, 0 próprias, 2 históricos — ~2 leituras");
    }

    use super::*;
    use crate::client::{character_at, MockGameClient};
    use crate::models::InventorySlot;
    use crate::world::models::{GeHistoryEntry, MapContent, MapInteractions, MapTile, NpcItem};
    use chrono::TimeZone;

    const ACC: &str = "mock-account";

    fn tile(x: i32, y: i32, t: &str, c: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) } }
    }
    fn world() -> Knowledge {
        Knowledge::build(vec![], vec![tile(5, 1, "grand_exchange", "grand_exchange"), tile(2, 3, "npc", "merchant")], vec![], vec![])
    }
    fn order(id: &str, account: &str, code: &str, qty: i32, price: i32) -> GeOrder {
        GeOrder { id: id.into(), type_: "sell".into(), account: Some(account.into()), code: code.into(), quantity: qty, price, created_at: "t".into() }
    }
    fn hist(code: &str, price: i32) -> Vec<GeHistoryEntry> {
        (0..3).map(|i| GeHistoryEntry { order_id: format!("h{i}"), seller: "s".into(), buyer: "b".into(), code: code.into(),
            quantity: 1, price, sold_at: "t".into() }).collect()
    }
    fn count(mock: &MockGameClient, call: &str) -> usize {
        mock.data_calls().iter().filter(|c| c.as_str() == call).count()
    }
    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }
    fn wanted(codes: &[&str]) -> Vec<String> { codes.iter().map(|c| c.to_string()).collect() }
    // Book com 2 barras de outras contas (oferta válida sem histórico) + uma ordem PRÓPRIA barata.
    fn mock_with_book() -> MockGameClient {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_ge_book(vec![order("o1", "other", "copper_bar", 10, 3), order("o2", "other2", "copper_bar", 10, 4)]);
        mock.set_my_ge_orders(vec![order("mine", ACC, "copper_bar", 5, 1)]);
        mock
    }

    #[test]
    fn daily_cap_resets_at_utc_rollover() {
        let mut l = SpendLedger::default();
        l.add(utc(2026, 11, 18, 23, 50), 990);
        assert_eq!(l.spent(utc(2026, 11, 18, 23, 59)), 990);
        // Mesmo dia: 20 a mais estouraria o teto.
        assert!(!may_spend(5_000, 20, 1, l.spent(utc(2026, 11, 18, 23, 59))));
        // Virou o dia (UTC): zera e volta a poder gastar; o teto vale de novo para o dia novo.
        assert_eq!(l.spent(utc(2026, 11, 19, 0, 1)), 0);
        assert!(may_spend(5_000, 20, 1, l.spent(utc(2026, 11, 19, 0, 1))));
        l.add(utc(2026, 11, 19, 0, 2), DAILY_SPEND_CAP);
        assert!(!may_spend(5_000, 1, 1, l.spent(utc(2026, 11, 19, 12, 0))));
    }

    #[test]
    fn ledger_never_resets_when_clock_goes_backwards() {
        // Relógio que volta um dia (ajuste/skew) não pode "liberar" um teto novo.
        let mut l = SpendLedger::default();
        l.add(utc(2026, 11, 19, 0, 5), 700);
        assert_eq!(l.spent(utc(2026, 11, 18, 23, 59)), 700);
        l.add(utc(2026, 11, 19, 1, 0), -50); // custo negativo não desconta
        assert_eq!(l.spent(utc(2026, 11, 19, 1, 0)), 700);
    }

    #[test]
    fn disabled_without_account_or_market_tiles() {
        assert!(Economy::new(&world(), ACC).enabled());
        assert!(!Economy::new(&world(), "  ").enabled(), "sem conta não dá para excluir as próprias ordens");
        let no_tiles = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert!(!Economy::new(&no_tiles, ACC).enabled());
    }

    #[tokio::test]
    async fn refresh_reads_orders_every_n_ticks_and_npc_items_once() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        for tick in 0..45 {
            e.refresh(&mock, tick, &[]).await;
        }
        // Ticks 0, 20, 40: um GET paginado do book por refresh; NPC uma vez só (estático).
        assert_eq!(count(&mock, "get_ge_orders"), 3);
        assert_eq!(count(&mock, "get_npc_items"), 1);
        assert_eq!(mock.calls().iter().filter(|c| *c == "get_my_ge_orders()").count(), 3);
        // A ordem própria nunca vira oferta de compra; a mais barata de outra conta sim.
        let m = e.market().unwrap();
        let offer = m.buy_offer("copper_bar", 2).unwrap();
        assert_eq!(offer.source, crate::world::market::OfferSource::Ge { order_id: "o1".into(), available: 10 });
        assert_eq!(e.own_orders().len(), 1);
    }

    #[tokio::test]
    async fn disabled_economy_never_reads_the_market() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), "");
        for tick in 0..5 { e.refresh(&mock, tick, &[]).await; }
        assert!(mock.data_calls().is_empty());
        assert!(e.market().is_none());
    }

    #[tokio::test]
    async fn refresh_failure_keeps_previous_snapshot() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        assert!(e.market().unwrap().buy_offer("copper_bar", 1).is_some());
        mock.fail_market_reads(true);
        e.refresh(&mock, 20, &[]).await;
        e.refresh(&mock, 21, &[]).await; // falhou no 20: não martela a API no tick seguinte
        assert_eq!(count(&mock, "get_ge_orders"), 2);
        assert!(e.market().unwrap().buy_offer("copper_bar", 1).is_some(), "snapshot anterior mantido");
        assert_eq!(e.own_orders().len(), 1);
        // Falha desde o início: sem snapshot (economia parada, slice 3).
        let mut cold = Economy::new(&world(), ACC);
        cold.refresh(&mock, 0, &[]).await;
        assert!(cold.market().is_none());
    }

    #[tokio::test]
    async fn history_only_for_wanted_listed_codes_capped() {
        let mock = mock_with_book();
        mock.set_ge_history("copper_bar", hist("copper_bar", 2));
        let mut e = Economy::new(&world(), ACC);
        // "feather" e "ash_wood" não têm listagem: sem GET de histórico para eles.
        e.refresh(&mock, 0, &wanted(&["ash_wood", "copper_bar", "feather"])).await;
        let hist_calls: Vec<String> = mock.data_calls().into_iter().filter(|c| c.starts_with("get_ge_history")).collect();
        assert_eq!(hist_calls, vec!["get_ge_history(copper_bar)".to_string()]);
        // Mediana 2 → teto 3 (1,5×): a ordem a 3 ainda passa, a 4 não seria escolhida.
        assert_eq!(e.market().unwrap().median("copper_bar"), Some(2.0));
        // Teto de chamadas por refresh.
        let book: Vec<GeOrder> = (0..30).map(|i| order(&format!("x{i}"), "other", &format!("item{i:02}"), 1, 5)).collect();
        mock.set_ge_book(book);
        let many: Vec<String> = (0..30).map(|i| format!("item{i:02}")).collect();
        let mut e = Economy::new(&world(), ACC);
        let before = mock.data_calls().len();
        e.refresh(&mock, 0, &many).await;
        let n = mock.data_calls()[before..].iter().filter(|c| c.starts_with("get_ge_history")).count();
        assert_eq!(n, MAX_HISTORY_CALLS);
    }

    #[tokio::test]
    async fn new_goal_tops_up_history_once_without_rereading_the_book() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        e.note_goal(Some("copper_sword"));
        e.refresh(&mock, 1, &wanted(&["copper_bar"])).await;
        e.note_goal(Some("copper_sword")); // mesma meta: nada novo
        e.refresh(&mock, 2, &wanted(&["copper_bar"])).await;
        assert_eq!(count(&mock, "get_ge_history(copper_bar)"), 1);
        assert_eq!(count(&mock, "get_ge_orders"), 1);
    }

    #[test]
    fn market_key_maps_each_market_step() {
        assert_eq!(market_key(&Step::GeBuy { id: "o".into(), quantity: 1 }), Some(MarketKey::Order("o".into())));
        assert_eq!(market_key(&Step::NpcBuy { code: "a".into(), quantity: 1 }), Some(MarketKey::NpcBuy("a".into())));
        assert_eq!(market_key(&Step::NpcSell { code: "a".into(), quantity: 1 }), Some(MarketKey::Sell("a".into())));
        assert_eq!(market_key(&Step::GeCreateSell { code: "a".into(), quantity: 1, price: 1 }), Some(MarketKey::Sell("a".into())));
        assert_eq!(market_key(&Step::GeCancel { id: "o".into() }), Some(MarketKey::Cancel("o".into())));
        assert_eq!(market_key(&Step::Gather), None);
    }

    #[tokio::test]
    async fn refusal_skips_for_session_and_excludes_from_snapshot() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let step = Step::GeBuy { id: "o1".into(), quantity: 2 };
        let refused = GameError::NotOnTile { message: "x".into() };
        assert_eq!(e.on_failure(&step, &refused, 3), Some(true));
        // o1 sai já deste snapshot E de todos os seguintes (sessão).
        let pick = |e: &Economy| e.market().unwrap().buy_offer("copper_bar", 2).map(|o| o.source);
        assert_ne!(pick(&e), Some(crate::world::market::OfferSource::Ge { order_id: "o1".into(), available: 10 }));
        e.refresh(&mock, 500, &[]).await;
        assert_ne!(pick(&e), Some(crate::world::market::OfferSource::Ge { order_id: "o1".into(), available: 10 }));
        // Passo que não é de mercado: não é com a economia.
        assert_eq!(e.on_failure(&Step::Gather, &refused, 3), None);
    }

    #[tokio::test]
    async fn vanished_order_invalidates_snapshot() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let gone = GameError::Api { code: 404, message: "Order not found.".into() };
        assert_eq!(e.on_failure(&Step::GeBuy { id: "o1".into(), quantity: 2 }, &gone, 1), Some(true));
        // Fora da cadência (tick 2 < 20): o book é relido mesmo assim.
        e.refresh(&mock, 2, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 2);
        e.refresh(&mock, 3, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 2, "invalidação é de uma leitura só");
    }

    #[tokio::test]
    async fn non_refusal_failure_skips_only_for_a_window() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_npc_items(vec![NpcItem { code: "apple".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: Some(5), sell_price: None }]);
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let step = Step::NpcBuy { code: "apple".into(), quantity: 1 };
        let flaky = GameError::Api { code: 503, message: "x".into() };
        assert_eq!(e.on_failure(&step, &flaky, 0), Some(false));
        assert!(e.market().unwrap().buy_offer("apple", 1).is_none());
        e.refresh(&mock, 20, &[]).await; // janela de 20 ticks ainda vale no tick 19? começou no 0 → acaba no 20
        assert!(e.market().unwrap().buy_offer("apple", 1).is_some(), "janela expirou: a oferta volta");
    }

    #[tokio::test]
    async fn refusal_storm_pauses_the_market_for_a_window() {
        // Recusa não avança o tick nem paga cooldown: uma série de chaves diferentes recusadas no
        // MESMO tick (ex.: tile do GE errado) giraria sem freio. Com MAX_REFUSALS_PER_TICK recusas
        // no mesmo tick, a economia pausa (market None = slice 3) por MARKET_SKIP_WINDOW ticks.
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let refused = GameError::NotOnTile { message: "x".into() };
        for i in 0..MAX_REFUSALS_PER_TICK {
            assert!(e.market().is_some(), "ainda não pausou na recusa {i}");
            e.on_failure(&Step::GeBuy { id: format!("x{i}"), quantity: 1 }, &refused, 7);
        }
        assert!(e.market().is_none());
        e.refresh(&mock, 20, &[]).await;
        assert!(e.market().is_none(), "pausa ainda vale (até o tick 27)");
        e.refresh(&mock, 27, &[]).await;
        assert!(e.market().is_some(), "pausa acabou: snapshot volta");
        // Recusas espalhadas em ticks diferentes não pausam.
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        for t in 0..(MAX_REFUSALS_PER_TICK as usize * 2) {
            e.on_failure(&Step::GeBuy { id: format!("y{t}"), quantity: 1 }, &refused, t);
        }
        assert!(e.market().is_some());
    }

    #[test]
    fn buy_success_books_spend_and_marks_recent() {
        let mut e = Economy::new(&world(), ACC);
        let now = utc(2026, 11, 18, 12, 0);
        let step = Step::GeBuy { id: "o1".into(), quantity: 2 };
        let trade = Trade { code: "copper_bar".into(), quantity: 2, total_price: 6, order_id: Some("o1".into()) };
        // Custo contabilizado = o MAIOR entre resposta, plano e queda de ouro (na dúvida, conta mais).
        assert_eq!(e.on_success(&step, Some(&trade), 6, 1_000, 994, 5, now), Some(6));
        let weird = Trade { total_price: 0, ..trade.clone() };
        assert_eq!(e.on_success(&step, Some(&weird), 8, 994, 990, 6, now), Some(8));
        assert_eq!(e.spent_today(now), 14);
        // Custo unitário por código (o maior pago, arredondado para cima): 6/2 = 3, depois 8/2 = 4.
        assert_eq!(e.bought_cost(), &[("copper_bar".to_string(), 4)]);
        assert_eq!(e.recently_bought(6), vec!["copper_bar".to_string()]);
        assert!(e.recently_bought(6 + RECENT_BUY_TICKS).is_empty(), "esquece depois de N ticks");
        // Venda não é gasto.
        let sell = Step::NpcSell { code: "feather".into(), quantity: 3 };
        let t = Trade { code: "feather".into(), quantity: 3, total_price: 6, order_id: None };
        assert_eq!(e.on_success(&sell, Some(&t), 0, 990, 996, 7, now), None);
        assert_eq!(e.spent_today(now), 14);
    }

    #[test]
    fn observed_gold_drop_after_failed_buy_is_booked_and_marked_recent() {
        let mut e = Economy::new(&world(), ACC);
        let now = utc(2026, 11, 18, 12, 0);
        // Compra falhou (rede), mas o ouro caiu 40: foi comprado — conta no teto e em recentes.
        e.book_failed_market_step(&Step::GeBuy { id: "o1".into(), quantity: 2 }, Some("copper_bar"), 340, 300, 4, now);
        assert_eq!(e.spent_today(now), 40);
        assert_eq!(e.recently_bought(4), vec!["copper_bar".to_string()]);
        // Ouro não caiu (ou subiu, numa venda): nada contabilizado.
        e.book_failed_market_step(&Step::NpcSell { code: "f".into(), quantity: 2 }, Some("f"), 300, 310, 5, now);
        e.book_failed_market_step(&Step::NpcBuy { code: "f".into(), quantity: 2 }, Some("f"), 300, 300, 5, now);
        assert_eq!(e.spent_today(now), 40);
    }

    #[tokio::test]
    async fn failed_market_step_invalidates_snapshot() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let now = utc(2026, 11, 18, 12, 0);
        e.book_failed_market_step(&Step::GeBuy { id: "o1".into(), quantity: 2 }, Some("copper_bar"), 340, 336, 1, now);
        e.refresh(&mock, 2, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 2, "releu o book fora da cadência");
    }

    #[test]
    fn no_second_buy_when_first_did_not_land_in_inventory() {
        let mut e = Economy::new(&world(), ACC);
        let inv = |q: i32| vec![InventorySlot { slot: 0, code: "copper_bar".into(), quantity: q }];
        // Comprou, mas o inventário não subiu (ex.: foi para pending items): bloqueia a recompra.
        e.track_delivery("copper_bar", 0, 0, 10);
        assert_eq!(e.buy_blocked(&inv(0), 11), vec!["copper_bar".to_string()]);
        assert_eq!(e.buy_blocked(&inv(0), 50), vec!["copper_bar".to_string()]);
        // Chegou: libera.
        assert!(e.buy_blocked(&inv(2), 51).is_empty());
        // Nunca chegou: libera depois de RECENT_BUY_TICKS.
        e.track_delivery("copper_bar", 2, 2, 60);
        assert!(!e.buy_blocked(&inv(2), 61).is_empty());
        assert!(e.buy_blocked(&inv(2), 60 + RECENT_BUY_TICKS).is_empty());
        // Compra que entregou na hora: nem entra no bloqueio.
        e.track_delivery("feather", 0, 3, 70);
        assert!(e.buy_blocked(&[], 71).is_empty());
    }

    #[tokio::test]
    async fn only_orders_created_this_session_are_cancelled() {
        // Ordem própria vista no refresh mas não criada pelo bot (à mão, outro personagem, sessão
        // anterior): nunca é cancelada, nem velha.
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_my_ge_orders(vec![order("hand", ACC, "feather", 5, 9)]);
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        assert_eq!(e.own_orders().len(), 1);
        assert_eq!(e.stale_order(STALE_ORDER_TICKS * 5), None);
    }

    #[tokio::test]
    async fn cancelled_code_cools_down_before_relist_or_recancel() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_npc_items(vec![NpcItem { code: "feather".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: None, sell_price: Some(2) }]);
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let now = utc(2026, 11, 18, 12, 0);
        let sell = Step::GeCreateSell { code: "feather".into(), quantity: 5, price: 9 };
        let t1 = Trade { code: "feather".into(), quantity: 5, total_price: 45, order_id: Some("n1".into()) };
        e.on_success(&sell, Some(&t1), 0, 0, 0, 0, now);
        e.on_success(&Step::GeCancel { id: "n1".into() }, Some(&t1), 0, 0, 0, 70, now);
        // Não relista (nenhuma cotação de venda) durante o cooldown...
        assert_eq!(e.market().unwrap().sell_quote("feather", 1), None);
        e.refresh(&mock, 100, &[]).await;
        assert_eq!(e.market().unwrap().sell_quote("feather", 1), None);
        // ...nem recancela uma ordem nova do mesmo código.
        let t2 = Trade { order_id: Some("n2".into()), ..t1.clone() };
        e.on_success(&sell, Some(&t2), 0, 0, 0, 100, now);
        assert_eq!(e.stale_order(100 + STALE_ORDER_TICKS), None);
        // Depois de CANCEL_COOLDOWN_TICKS, volta ao normal (o book da conta mostra a n2).
        mock.set_my_ge_orders(vec![order("n2", ACC, "feather", 5, 9)]);
        e.refresh(&mock, 70 + CANCEL_COOLDOWN_TICKS, &[]).await;
        assert!(e.market().unwrap().sell_quote("feather", 1).is_some());
        assert_eq!(e.stale_order(70 + CANCEL_COOLDOWN_TICKS), Some("n2".to_string()));
    }

    #[tokio::test]
    async fn snapshot_dropped_when_reads_keep_failing() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        mock.fail_market_reads(true);
        for tick in 1..MARKET_MAX_AGE_TICKS {
            e.refresh(&mock, tick, &[]).await;
        }
        assert!(e.market().is_some(), "ainda dentro da idade máxima");
        e.refresh(&mock, MARKET_MAX_AGE_TICKS, &[]).await;
        assert!(e.market().is_none(), "snapshot velho demais: economia parada");
        mock.fail_market_reads(false);
        e.refresh(&mock, MARKET_MAX_AGE_TICKS + MARKET_REFRESH_TICKS, &[]).await;
        assert!(e.market().is_some(), "leitura voltou: snapshot volta");
    }

    #[tokio::test]
    async fn order_limit_on_sell_blocks_only_a_window() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_npc_items(vec![NpcItem { code: "feather".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: None, sell_price: Some(2) }]);
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let limit = GameError::GeOrderLimit { message: "x".into() };
        let sell = Step::GeCreateSell { code: "feather".into(), quantity: 5, price: 9 };
        assert_eq!(e.on_failure(&sell, &limit, 0), Some(true), "recusa: sem strike");
        assert_eq!(e.market().unwrap().sell_quote("feather", 1), None);
        e.refresh(&mock, MARKET_SKIP_WINDOW, &[]).await;
        assert!(e.market().unwrap().sell_quote("feather", 1).is_some(), "limite é passageiro: só janela");
    }

    // --- F1: ouro do banco ---

    #[tokio::test]
    async fn bank_gold_read_once_per_refresh() {
        let mock = mock_with_book();
        mock.set_bank_gold(1296);
        let mut e = Economy::new(&world(), ACC);
        assert_eq!(e.bank_gold(), 0, "desconhecido = 0 (subestima: seguro)");
        for tick in 0..45 { e.refresh(&mock, tick, &[]).await; }
        assert_eq!(count(&mock, "get_bank_details"), 3, "{:?}", mock.data_calls());
        assert_eq!(e.bank_gold(), 1296);
    }

    #[tokio::test]
    async fn carried_state_survives_a_new_economy() {
        // Reinício do live_loop = Economy nova com o MESMO `carried`: gasto do dia, custo pago
        // por código e renda de vendas continuam; uma Economy com `carried` novo começa do zero.
        let carried = new_shared_economy();
        let now = utc(2026, 11, 18, 12, 0);
        let mock = mock_with_book();
        mock.set_bank_gold(1000);
        let mut first = Economy::with_carried(&world(), ACC, carried.clone());
        let step = Step::GeBuy { id: "o1".into(), quantity: 2 };
        let trade = Trade { code: "copper_bar".into(), quantity: 2, total_price: 6, order_id: Some("o1".into()) };
        first.on_success(&step, Some(&trade), 6, 1_000, 994, 5, now);
        first.book_failed_market_step(&step, Some("copper_bar"), 994, 990, 6, now); // +4
        first.refresh(&mock, 0, &[]).await;
        mock.set_bank_gold(1100); // venda creditada: +100
        first.refresh(&mock, 20, &[]).await;
        assert_eq!(first.sales_income(), 100);

        let mut second = Economy::with_carried(&world(), ACC, carried.clone());
        assert_eq!(second.spent_today(now), 10);
        assert_eq!(second.bought_cost(), &[("copper_bar".to_string(), 3)]);
        assert_eq!(second.sales_income(), 100);
        // A renda segue acumulando a partir do valor carregado (base do banco é relida).
        second.refresh(&mock, 0, &[]).await;
        mock.set_bank_gold(1150);
        second.refresh(&mock, 20, &[]).await;
        assert_eq!(second.sales_income(), 150);
        assert_eq!(carried.lock().unwrap().sales_income, 150);

        let mut fresh = Economy::new(&world(), ACC);
        assert_eq!(fresh.spent_today(now), 0);
        assert!(fresh.bought_cost().is_empty());
    }

    #[tokio::test]
    async fn fill_increases_income_not_spent_today() {
        let mock = mock_with_book();
        mock.set_bank_gold(1056);
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        assert_eq!(e.sales_income(), 0, "1ª leitura é a base, não renda");
        mock.set_bank_gold(1296); // alguém preencheu nossa ordem: +240 no banco
        e.refresh(&mock, 20, &[]).await;
        assert_eq!(e.sales_income(), 240);
        assert_eq!(e.spent_today(utc(2026, 11, 18, 12, 0)), 0);
        // Saque do próprio bot (saldo vem da resposta) não é renda nem gasto.
        e.set_bank_gold_from_response(1196);
        mock.set_bank_gold(1196);
        e.refresh(&mock, 40, &[]).await;
        assert_eq!(e.sales_income(), 240);
        // Saque que falhou (saldo incerto): a próxima leitura é base nova, sem "renda" inventada.
        e.bank_uncertain();
        mock.set_bank_gold(1500);
        e.refresh(&mock, 41, &[]).await;
        assert_eq!(e.bank_gold(), 1500);
        assert_eq!(e.sales_income(), 240);
    }

    #[tokio::test]
    async fn bank_due_stays_set_when_bank_read_fails() {
        let mock = mock_with_book();
        mock.set_bank_gold(1_000);
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        e.bank_uncertain();
        mock.fail_market_reads(true);
        e.refresh(&mock, 1, &[]).await;
        e.refresh(&mock, 2, &[]).await;
        // Uma tentativa por tick enquanto falha (não desiste depois da 1ª falha).
        assert_eq!(count(&mock, "get_bank_details"), 3);
        mock.fail_market_reads(false);
        e.refresh(&mock, 3, &[]).await;
        e.refresh(&mock, 4, &[]).await;
        assert_eq!(count(&mock, "get_bank_details"), 4, "leu com sucesso: pendência limpa");
    }

    #[tokio::test]
    async fn wealth_counts_hand_only_while_bank_balance_uncertain() {
        let mock = mock_with_book();
        mock.set_bank_gold(1_000);
        let mut e = Economy::new(&world(), ACC);
        assert_eq!(e.bank_for_wealth(), 0, "nunca lido: não conta");
        e.refresh(&mock, 0, &[]).await;
        assert_eq!(e.bank_for_wealth(), 1_000);
        e.bank_uncertain();
        assert_eq!(e.bank_for_wealth(), 0, "saldo incerto: só a mão conta");
        mock.fail_market_reads(true);
        e.refresh(&mock, 1, &[]).await;
        assert_eq!(e.bank_for_wealth(), 0);
        mock.fail_market_reads(false);
        mock.set_bank_gold(990);
        e.refresh(&mock, 2, &[]).await;
        assert_eq!(e.bank_for_wealth(), 990);
    }

    #[tokio::test]
    async fn own_orders_tracked_locally_and_stale_after_n_ticks() {
        let mock = MockGameClient::new(character_at(0, 0));
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let now = utc(2026, 11, 18, 12, 0);
        let step = Step::GeCreateSell { code: "feather".into(), quantity: 5, price: 9 };
        let t = Trade { code: "feather".into(), quantity: 5, total_price: 45, order_id: Some("new1".into()) };
        e.on_success(&step, Some(&t), 0, 0, 0, 10, now);
        assert_eq!(e.own_orders().iter().map(|o| (o.id.as_str(), o.price)).collect::<Vec<_>>(), vec![("new1", 9)]);
        assert_eq!(e.stale_order(10 + STALE_ORDER_TICKS - 1), None);
        assert_eq!(e.stale_order(10 + STALE_ORDER_TICKS), Some("new1".to_string()));
        // Cancelamento recusado → essa ordem nunca mais é candidata (sem loop de cancel).
        let cancel = Step::GeCancel { id: "new1".into() };
        e.on_failure(&cancel, &GameError::GeNotOrderOwner { message: "x".into() }, 80);
        assert_eq!(e.stale_order(200), None);
        // Cancelamento bem-sucedido tira a ordem da lista local.
        let mut e2 = Economy::new(&world(), ACC);
        e2.refresh(&mock, 0, &[]).await;
        e2.on_success(&step, Some(&t), 0, 0, 0, 10, now);
        e2.on_success(&cancel, Some(&t), 0, 0, 0, 80, now);
        assert!(e2.own_orders().is_empty());
    }

    #[test]
    fn history_wanted_puts_goal_chain_first_then_inventory() {
        use crate::world::models::{CraftInfo, Item, RecipeItem};
        let it = |code: &str, craft: Option<CraftInfo>| Item { conditions: vec![], effects: vec![], code: code.into(), name: code.into(),
            level: 1, type_: "weapon".into(), subtype: String::new(), craft };
        let sword = it("copper_sword", Some(CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "copper_bar".into(), quantity: 2 }] }));
        let k = Knowledge::build(vec![], vec![], vec![], vec![sword]);
        let inv = vec![InventorySlot { slot: 0, code: "feather".into(), quantity: 3 },
                       InventorySlot { slot: 1, code: crate::models::TASKS_COIN.into(), quantity: 2 },
                       InventorySlot { slot: 2, code: "copper_bar".into(), quantity: 1 }];
        assert_eq!(history_wanted(&k, Some("copper_sword"), &inv), wanted(&["copper_bar", "copper_sword", "feather"]));
        assert_eq!(history_wanted(&k, None, &inv), wanted(&["copper_bar", "feather"]));
    }
}
