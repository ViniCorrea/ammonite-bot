// Economia no live_loop (slice 4, Task 5; dividida na slice 5, Task 2).
//
// O que é da CONTA (snapshot do mercado + cadência, ordens próprias e quem as criou, ouro do
// banco, gasto do dia, custo pago, renda de vendas) vive em `brain::account::AccountState`,
// compartilhado entre personagens. O que é de cada PERSONAGEM (skip-list de mercado, pausa por
// recusas, compras recentes, entregas pendentes, cooldown de cancelamento, metas já vistas) fica
// aqui em `CharacterEconomy`. `Economy` é a fachada com os nomes da slice 4: o live_loop e a L1
// continuam lendo `market()`, `own_orders()`, `stale_order()`, `recently_bought()`, `spent_today()`.
//
// Cadência das leituras (rate limit: dados 200/min por IP), agora por CONTA (ver account.rs para
// o relógio da conta):
//   - book do GE: 1 GET paginado a cada MARKET_REFRESH_TICKS (ou 1 extra depois de uma compra /
//     ordem sumida — o book mudou);
//   - ordens próprias (GET /my/grandexchange/orders): junto com o book;
//   - itens de NPC: 1 vez por sessão (tabela estática; repete só se falhou);
//   - histórico: só itens da cadeia da meta + inventário que TÊM listagem no book, no máximo
//     MAX_HISTORY_CALLS por refresh (e um complemento único quando a meta de um personagem muda).
// Só um personagem lê por vez (flag `refreshing`); a leitura HTTP acontece FORA do lock da conta.
// Falha de leitura: mantém o snapshot anterior, loga uma vez, não conta no circuit-breaker.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::brain::ledger::{NpcRec, Reason, ReasonRec};
use crate::brain::ledger_store::{Extras, Observed};
use crate::brain::ledger_view::stamp;
use crate::brain::account::{AccountHandle, AccountState, RefreshClaim, SpendToken};
use crate::brain::executor::Trade;
use crate::brain::step::Step;
use crate::client::{ActionClient, DataClient, GameError};
use crate::models::{InventorySlot, TASKS_COIN};
use crate::world::knowledge::Knowledge;
#[cfg(test)]
pub(crate) use crate::brain::account::SpendLedger;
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
/// Teto de tempo da fase de leituras HTTP de um refresh. Uma leitura pendurada (socket parado)
/// seguraria `refreshing` para sempre e pararia o mercado da CONTA inteira; estourou → as
/// leituras são abandonadas (o claim cai), loga uma vez e o snapshot anterior fica.
pub(crate) const REFRESH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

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

// Só códigos com listagem de OUTRA conta no book (sem listagem, a mediana não muda nenhuma
// decisão de compra nem de venda no GE), no máximo MAX_HISTORY_CALLS.
fn listed_codes(orders: &[GeOrder], own_account_lc: &str, wanted: &[String]) -> Vec<String> {
    let listed = |code: &str| orders.iter().any(|o| o.is_sell() && o.code == code
        && o.account.as_deref().is_none_or(|a| a.trim().to_ascii_lowercase() != own_account_lc));
    wanted.iter().filter(|c| listed(c)).take(MAX_HISTORY_CALLS).cloned().collect()
}

/// Estado de economia de UM personagem (não é compartilhado).
#[derive(Debug, Default)]
pub(crate) struct CharacterEconomy {
    // Vista do mercado deste personagem: o snapshot da conta + as exclusões do skip-list dele.
    // None = economia parada para ele (pausa, snapshot velho, nunca leu).
    view: Option<Arc<Market>>,
    // `market_gen` da conta quando a vista foi montada (muda → remonta).
    view_gen: u64,
    history_goals: HashSet<String>,
    history_due: bool,
    // Tick (deste personagem) em que cada ordem criada por ele foi vista pela 1ª vez.
    first_seen: HashMap<String, usize>,
    recent: Vec<(String, usize)>,
    // (chave, None = sessão inteira | Some(t) = até o tick t, exclusive).
    skips: Vec<(MarketKey, Option<usize>)>,
    // (código, até o tick): cooldown pós-cancelamento — nem recancela ordem desse código.
    cancel_cooldown: Vec<(String, usize)>,
    // Compras cujo item não apareceu no inventário: (código, quantidade antes, tick da compra).
    deliveries: Vec<(String, i32, usize)>,
    // (tick, recusas nesse tick) e a pausa vigente (market None até o tick dado).
    refusals: (usize, u32),
    paused_until: Option<usize>,
    // Reserva de gasto da compra em execução (no máx. 1: o personagem age em série).
    in_flight: Option<SpendToken>,
    // --- cópia do estado de conta para o tick (tirada sob o lock no refresh e mantida em dia
    // pelas mudanças deste personagem). A L1 empresta daqui (`&[..]`), sem segurar o lock.
    // PERF: clona as ordens próprias (≤ 100) e o custo pago (dezenas) por tick; cold path.
    own_orders: Vec<GeOrder>,
    // Ids das ordens que ESTE personagem criou: só elas podem ser canceladas por ele (nunca as
    // postas à mão, de outro personagem ou de uma sessão anterior).
    mine: HashSet<String>,
    bank_gold: i32,
    bank_known: bool,
    sales_income: i32,
    bought_cost: Vec<(String, i32)>,
    // Ouro prometido por reservas em voo de OUTROS personagens (sai da riqueza vista aqui).
    others_in_flight: i32,
}

// Copia o que a L1 lê da conta para o personagem `who`.
fn snapshot(l: &mut CharacterEconomy, a: &AccountState, who: &str) {
    l.own_orders.clone_from(&a.own_orders);
    l.mine = a.created_by(who);
    l.bank_gold = a.bank_gold;
    l.bank_known = a.bank_known;
    l.sales_income = a.sales_income;
    l.bought_cost.clone_from(&a.bought_cost);
    l.others_in_flight = a.in_flight_except(who);
}

// Vista do personagem: o snapshot da conta com as exclusões do skip-list dele.
// PERF: sem skips é só um incremento do Arc; com skips clona o Market (≤ 1x a cada ~20 ticks ou
// quando o skip-list muda).
fn view_with_skips(base: &Arc<Market>, skips: &[(MarketKey, Option<usize>)]) -> Arc<Market> {
    if skips.is_empty() {
        return base.clone();
    }
    let mut m = (**base).clone();
    for (k, _) in skips {
        exclude(&mut m, k);
    }
    Arc::new(m)
}

// O que um refresh vai ler (decidido sob o lock; lido fora dele).
struct ReadPlan {
    // Mantém `refreshing` ligado até o fim do refresh (Drop limpa, até em pânico/cancelamento).
    _claim: RefreshClaim,
    book: bool,
    bank: bool,
    hist: bool,
    npc: bool,
    bank_ver: u64,
    own_seq: u64,
    // Históricos a ler pelo book ATUAL (se o book for relido com sucesso, recalcula).
    codes: Vec<String>,
    // Pedidos sem histórico (para recalcular `codes` sobre o book recém-lido).
    unread: Vec<String>,
    // Leituras da aba Economia (só no refresh agendado); os códigos que o mercado já tem.
    extra: bool,
    known_history: HashSet<String>,
}

// Resultado de cada leitura, na ordem em que aconteceu (o log de falhas depende da ordem).
enum Read {
    Bank(Result<crate::models::BankDetails, GameError>),
    Book(Result<Vec<GeOrder>, GameError>),
    Own(Result<Vec<GeOrder>, GameError>),
    Npc(Result<Vec<NpcItem>, GameError>),
    History(String, Result<Vec<GeHistoryEntry>, GameError>),
}

fn log_failure(a: &mut AccountState, what: &str, e: &GameError, logs: &mut Vec<(tracing::Level, String)>) {
    if !a.failing {
        logs.push((tracing::Level::WARN, format!("economia: falha lendo {what} (mantém o snapshot anterior): {e}")));
    }
    a.failing = true;
}

pub(crate) struct Economy {
    enabled: bool,
    // Conta do jogo (exclusão das ordens próprias no book) e nome do personagem (dono das
    // ordens que cria e das reservas de gasto).
    account_name: String,
    name: String,
    ge_tile: Option<(i32, i32)>,
    npc_tiles: HashMap<String, (i32, i32)>,
    account: AccountHandle,
    local: CharacterEconomy,
}

impl Economy {
    /// Ligada só com a conta conhecida (exclusão das ordens próprias) e algum tile de mercado.
    // Só testes: conta nova, só deste personagem.
    #[cfg(test)]
    pub(crate) fn new(k: &Knowledge, account: &str) -> Economy {
        Economy::build(k, account, AccountHandle::new(), "solo")
    }

    fn build(k: &Knowledge, account: &str, handle: AccountHandle, name: &str) -> Economy {
        let account_name = account.trim().to_string();
        let enabled = !account_name.is_empty() && (k.ge_tile().is_some() || !k.npc_tiles().is_empty());
        Economy {
            enabled, account_name, name: name.to_string(), ge_tile: k.ge_tile(), npc_tiles: k.npc_tiles().clone(),
            account: handle, local: CharacterEconomy::default(),
        }
    }

    /// Economia do personagem `name` sobre o estado de conta `handle` (que sobrevive a reinícios
    /// e é o mesmo para todos os personagens). Uma nova execução realinha o relógio do
    /// personagem e larga reservas em voo da execução anterior (o custo delas fica no teto).
    pub(crate) async fn attach(k: &Knowledge, account: &str, handle: &AccountHandle, name: &str) -> Economy {
        let mut e = Economy::build(k, account, handle.clone(), name);
        let who = e.name.clone();
        if let Some(store) = e.account.economy_store().as_mut() {
            store.set_account(&e.account_name);
        }
        let l = &mut e.local;
        let stale = e.account.with(|a| {
            let stale = a.register_run(&who);
            snapshot(l, a, &who);
            stale
        }).await;
        if stale > 0 {
            tracing::warn!(event = "economy", stale_gold = stale,
                "economia: reserva de {stale} ouro da execução anterior largada (fica no gasto do dia: pode ter sido cobrada)");
        }
        e
    }

    pub(crate) fn enabled(&self) -> bool { self.enabled }
    pub(crate) fn market(&self) -> Option<&Market> { self.local.view.as_deref() }
    pub(crate) fn own_orders(&self) -> &[GeOrder] { &self.local.own_orders }
    pub(crate) async fn spent_today(&self, now: DateTime<Utc>) -> i32 { self.account.with(|a| a.spent(now)).await }
    pub(crate) fn bank_gold(&self) -> i32 { self.local.bank_gold }
    /// Ouro do banco que conta na riqueza (reserva/may_spend): o saldo lido SÓ se confiável.
    /// Nunca lido, ou incerto (saque falhou e ainda não houve releitura OK) → 0: um saque que
    /// chegou ao servidor com a resposta perdida já está na mão; contar o banco velho
    /// superestimaria a riqueza nesse valor (review). Subestimar é seguro. Menos o ouro já
    /// prometido por compras em voo de outros personagens (banco compartilhado).
    pub(crate) fn bank_for_wealth(&self) -> i32 {
        let bank = if self.local.bank_known { self.local.bank_gold } else { 0 };
        bank.saturating_sub(self.local.others_in_flight)
    }
    pub(crate) fn sales_income(&self) -> i32 { self.local.sales_income }
    pub(crate) fn bought_cost(&self) -> &[(String, i32)] { &self.local.bought_cost }

    /// Trecho de economia do resumo final do live_loop ("" com a economia desligada). A renda de
    /// vendas serve à re-medição de GOLD_PER_ACTION.
    pub(crate) async fn summary(&self, now: DateTime<Utc>) -> String {
        if !self.enabled {
            return String::new();
        }
        format!(" economia: banco={} vendas_creditadas_sessão={} gasto_hoje={}/{}",
            self.bank_gold(), self.sales_income(), self.spent_today(now).await, crate::world::market::DAILY_SPEND_CAP)
    }

    // Chave fora do mercado deste personagem até `until` (None = sessão), já na vista atual.
    fn skip(&mut self, key: MarketKey, until: Option<usize>, replace: bool) {
        if let Some(v) = self.local.view.as_mut() {
            // PERF: make_mut clona o Market se a vista ainda é o snapshot da conta (refcount > 1).
            exclude(Arc::make_mut(v), &key);
        }
        if replace {
            self.local.skips.retain(|(k, _)| *k != key);
        } else if self.local.skips.iter().any(|(k, _)| *k == key) {
            return;
        }
        self.local.skips.push((key, until));
    }

    // Conta uma recusa no tick; MAX_REFUSALS_PER_TICK no mesmo tick pausam o mercado.
    fn count_refusal(&mut self, tick: usize) {
        let l = &mut self.local;
        l.refusals = if l.refusals.0 == tick { (tick, l.refusals.1 + 1) } else { (tick, 1) };
        if l.refusals.1 >= MAX_REFUSALS_PER_TICK {
            l.paused_until = Some(tick + MARKET_SKIP_WINDOW);
            l.view = None;
            tracing::warn!(event = "economy", tick = tick + 1,
                "economia: {} recusas seguidas no tick {} — mercado pausado por {} ticks", l.refusals.1, tick + 1, MARKET_SKIP_WINDOW);
        }
    }

    /// Saque de ouro (para uma compra) recusado/falhou: a COMPRA (`buy`) sai por uma janela de
    /// MARKET_SKIP_WINDOW ticks e o saldo do banco é relido no próximo refresh. Devolve se foi
    /// recusa (sem strike no breaker).
    pub(crate) async fn on_withdraw_failure(&mut self, buy: Option<MarketKey>, err: &GameError, tick: usize) -> bool {
        self.bank_uncertain().await;
        if let Some(key) = buy {
            self.skip(key, Some(tick + MARKET_SKIP_WINDOW), true);
        }
        err.is_market_refusal()
    }

    /// Saldo do banco informado pela resposta de um saque/depósito de ouro do PRÓPRIO bot: vira a
    /// nova base (não é renda) — para todos os personagens.
    pub(crate) async fn set_bank_gold_from_response(&mut self, quantity: i32) {
        self.account.with(|a| a.set_bank_from_response(quantity)).await;
        self.local.bank_gold = quantity.max(0);
        self.local.bank_known = true;
    }

    /// Saque de ouro falhou: o saldo é incerto (para todos). Relê o banco no próximo refresh.
    pub(crate) async fn bank_uncertain(&mut self) {
        self.account.with(|a| a.bank_uncertain()).await;
        self.local.bank_known = false;
    }

    /// Meta de gear do tick. Meta NOVA (nunca vista por este personagem) pede um complemento de
    /// histórico no próximo refresh — uma vez por meta, sem reler o book.
    pub(crate) fn note_goal(&mut self, item: Option<&str>) {
        if let Some(item) = item
            && self.enabled
            && self.local.history_goals.insert(item.to_string())
        {
            self.local.history_due = true;
        }
    }

    /// Lê o que estiver vencido para a CONTA (ver cabeçalho), se nenhum outro personagem estiver
    /// lendo, e atualiza a vista deste personagem. Nunca falha: erro de leitura mantém os dados
    /// anteriores e só é logado na primeira vez de uma sequência.
    pub(crate) async fn refresh<C: ActionClient + DataClient>(&mut self, client: &C, tick: usize, wanted: &[String]) {
        if !self.enabled {
            return;
        }
        let who = self.name.as_str();
        let own_lc = self.account_name.to_ascii_lowercase();
        let has_npc = !self.npc_tiles.is_empty();
        let hist_due = self.local.history_due;
        // Orçamento de dados da hora quase no fim (< 10% da guarda): o refresh é opcional — pula a
        // rodada (sem marcar como lido: tenta de novo no próximo tick, só aritmética) e deixa a
        // folga para as leituras essenciais (estado, banco). Loga 1x por episódio.
        let throttled = client.rate_budget().is_some_and(|b| b.nearly_exhausted(crate::client::Bucket::Data));
        let tab = self.account.economy_store().is_some();
        // Fase 1 (lock): o que está vencido e, se ninguém estiver lendo, o direito de ler.
        let (at, plan, throttle_log) = self.account.with(|a| {
            let at = a.observe_tick(who, tick);
            let scheduled = a.orders_read_at.is_none_or(|t| at >= t + MARKET_REFRESH_TICKS);
            let (book, bank, hist) = (scheduled || a.orders_due, scheduled || a.bank_due, scheduled || hist_due);
            if scheduled {
                a.history_tried.clear();
            }
            // Itens pedidos cujo histórico nunca foi lido (entraram na mochila entre refreshes, ou
            // são de um personagem que não é o leitor): sem ele não há teto de preço.
            let unread: Vec<String> = wanted.iter()
                .filter(|c| !a.history.contains_key(*c) && !a.history_tried.contains(*c))
                .cloned()
                .collect();
            let top_up = listed_codes(&a.orders, &own_lc, &unread);
            if !(book || bank || hist) && top_up.is_empty() {
                return (at, None, false);
            }
            if throttled {
                let first = !a.data_throttled;
                a.data_throttled = true;
                return (at, None, first);
            }
            let Some(claim) = a.try_claim_refresh() else { return (at, None, false) };
            a.data_throttled = false;
            if book {
                // Falha também conta como leitura: não martela a API a cada tick.
                a.orders_read_at = Some(at);
                a.orders_due = false;
            }
            let codes = if hist { listed_codes(&a.orders, &own_lc, wanted) } else { top_up };
            let extra = tab && scheduled;
            let known_history = if extra { a.history.keys().cloned().collect() } else { HashSet::new() };
            (at, Some(ReadPlan { _claim: claim, book, bank, hist, npc: book && a.npc_items.is_none() && has_npc,
                bank_ver: a.bank_ver(), own_seq: a.own_seq(), codes, unread, extra, known_history }), false)
        }).await;
        if throttle_log {
            tracing::warn!(event = "economy", "economia: orçamento de dados da última hora quase no fim (< 10%) — refresh do mercado adiado até a janela andar");
        }

        // Fase 2 (SEM lock): as leituras HTTP. Outro personagem segue o tick dele enquanto isso.
        let claimed = plan.is_some();
        if let Some(mut p) = plan {
            if p.hist {
                self.local.history_due = false;
            }
            let mut reads: Vec<Read> = Vec::new();
            let mut extras = Extras::default();
            let (do_bank, do_book, do_npc, do_hist) = (p.bank, p.book, p.npc, p.hist);
            let codes = &mut p.codes;
            let ge_tile = self.ge_tile;
            let reading = async {
                // Ouro do banco: +1 leitura por refresh (ou quando um saque deixou o saldo incerto).
                if do_bank {
                    reads.push(Read::Bank(client.get_bank_details().await));
                }
                if do_book {
                    let r = client.get_ge_orders().await;
                    if let Ok(o) = &r {
                        *codes = listed_codes(o, &own_lc, if do_hist { wanted } else { &p.unread });
                    }
                    reads.push(Read::Book(r));
                    if ge_tile.is_some() {
                        reads.push(Read::Own(client.get_my_ge_orders().await));
                    }
                    if do_npc {
                        reads.push(Read::Npc(client.get_npc_items().await));
                    }
                }
                for code in std::mem::take(codes) {
                    let r = client.get_ge_history(&code).await;
                    let failed = r.is_err();
                    reads.push(Read::History(code, r));
                    if failed { break; }
                }
                // Aba Economia, DEPOIS das leituras que decidem: se o tempo estourar, perde-se
                // só a tela. Falha mantém o valor anterior, sem log por tick.
                if p.extra {
                    let mine: BTreeSet<String> = reads.iter()
                        .filter_map(|r| match r { Read::Own(Ok(o)) => Some(o), _ => None })
                        .flatten()
                        .map(|o| o.code.clone())
                        .filter(|c| !p.known_history.contains(c))
                        .collect();
                    extras.trades = client.get_my_ge_history().await.ok();
                    extras.pending = client.get_pending_items().await.ok();
                    extras.slots_used = client.get_bank_slots_used().await.ok();
                    extras.events = client.get_active_events().await.ok();
                    // PERF: em série e ≤ MAX_HISTORY_CALLS; paralelo gastaria a mesma cota.
                    for code in mine.into_iter().take(MAX_HISTORY_CALLS) {
                        if let Ok(h) = client.get_ge_history(&code).await {
                            extras.display.push((code, h));
                        }
                    }
                }
            };
            // Teto da fase inteira: leitura pendurada não segura `refreshing` para sempre. O que
            // já foi lido é aplicado; o resto fica para o próximo refresh (snapshot anterior fica).
            // O teto conta só o tempo FORA da fila do limitador de taxa: esperar a vez (balde de
            // dados cheio, Retry-After) não é leitura pendurada e não pode matar o refresh.
            let timed_out = crate::client::timeout_excluding_limiter(REFRESH_TIMEOUT, reading).await.is_err();
            if timed_out && do_hist {
                self.local.history_due = true;
            }
            let book_read_ok = reads.iter().any(|r| matches!(r, Read::Book(Ok(_))));
            let bank_details = reads.iter().find_map(|r| match r { Read::Bank(Ok(b)) => Some(b.clone()), _ => None });
            // Fase 3 (lock): aplica as leituras e troca o snapshot da conta.
            let (account_name, ge_tile, npc_tiles) = (&self.account_name, self.ge_tile, &self.npc_tiles);
            let logs = self.account.with(|a| {
                let mut logs = Vec::new();
                let (mut changed, mut book_read, mut npc_read, mut history_calls) = (false, None, false, 0usize);
                if timed_out {
                    if !a.failing {
                        logs.push((tracing::Level::WARN, format!("economia: leitura do mercado com tempo esgotado ({}s) — mantém o snapshot anterior",
                            REFRESH_TIMEOUT.as_secs())));
                    }
                    a.failing = true;
                }
                for r in reads {
                    match r {
                        Read::Bank(Ok(b)) => {
                            if let (true, Some(x)) = a.observe_bank_read(b.gold, p.bank_ver) {
                                logs.push((tracing::Level::INFO, format!("economia: vendas creditaram {x} ouro no banco (sessão: {})", a.sales_income)));
                            }
                        }
                        Read::Bank(Err(e)) => log_failure(a, "ouro do banco", &e, &mut logs),
                        Read::Book(Ok(o)) => {
                            book_read = Some(o.len());
                            a.orders = o;
                            changed = true;
                            a.failing = false;
                            a.has_data = true;
                            a.last_ok_read = Some(at);
                        }
                        Read::Book(Err(e)) => log_failure(a, "book do GE", &e, &mut logs),
                        Read::Own(Ok(mine)) => a.apply_own_read(mine, p.own_seq),
                        Read::Own(Err(e)) => log_failure(a, "ordens próprias", &e, &mut logs),
                        Read::Npc(Ok(items)) => { a.npc_items = Some(items); changed = true; a.has_data = true; npc_read = true; }
                        Read::Npc(Err(e)) => log_failure(a, "itens de NPC", &e, &mut logs),
                        Read::History(code, r) => {
                            history_calls += 1;
                            a.history_tried.insert(code.clone());
                            match r {
                                Ok(h) => { a.history.insert(code, h); changed = true; }
                                Err(e) => log_failure(a, "histórico", &e, &mut logs),
                            }
                        }
                    }
                }
                if book_read.is_some() || history_calls > 0 {
                    // tick + 1: mesma numeração das linhas "[n]" do live_loop deste personagem.
                    logs.push((tracing::Level::INFO, refresh_line(tick + 1, book_read, a.own_orders.len(), history_calls, npc_read)));
                }
                if changed {
                    // PERF: Market::build O(ordens log ordens) — só quando algo foi lido (≤ 1x a
                    // cada ~20 ticks da conta).
                    let npcs = a.npc_items.as_deref().unwrap_or(&[]);
                    let mut market = Market::build(&a.orders, npcs, &a.history, account_name, ge_tile, npc_tiles);
                    // Listado mas com histórico nunca lido: sem venda (GE nem NPC) até ele chegar.
                    // PERF: O(ordens) com um lookup por ordem; só quando algo foi lido.
                    // Só listagem de OUTRA conta (a nossa não vira preço, ver listed_codes).
                    for o in a.orders.iter().filter(|o| o.is_sell() && !a.history.contains_key(&o.code)
                        && o.account.as_deref().is_none_or(|x| !x.trim().eq_ignore_ascii_case(account_name))) {
                        market.exclude_sell(&o.code);
                    }
                    a.market = Some(Arc::new(market));
                    a.market_gen += 1;
                }
                logs
            }).await;
            if tab {
                self.publish_tab(book_read_ok, bank_details, extras).await;
            }
            // `p` (e o claim) sai de escopo aqui: `refreshing` volta a false.
            drop(p);
            for (level, l) in logs {
                match level {
                    tracing::Level::WARN => tracing::warn!(event = "economy", "{l}"),
                    _ => tracing::info!(event = "economy", "{l}"),
                };
            }
        }

        // Fase 4: cópia do estado de conta para o tick + vista deste personagem.
        let l = &mut self.local;
        let (base, market_gen, last_ok) = self.account.with(|a| {
            snapshot(l, a, who);
            (a.market.clone(), a.market_gen, a.last_ok_read)
        }).await;
        for o in &l.own_orders {
            if l.mine.contains(&o.id) {
                l.first_seen.entry(o.id.clone()).or_insert(tick);
            }
        }
        let own = &l.own_orders;
        l.first_seen.retain(|id, _| own.iter().any(|o| &o.id == id));

        let stale = last_ok.is_some_and(|t| at >= t + MARKET_MAX_AGE_TICKS);
        let pause_over = l.paused_until.is_some_and(|u| tick >= u);
        let too_old = l.view.is_some() && stale;
        if !(claimed || market_gen != l.view_gen || pause_over || too_old) {
            return;
        }
        l.view_gen = market_gen;
        l.skips.retain(|(_, until)| until.is_none_or(|u| tick < u));
        l.cancel_cooldown.retain(|(_, until)| tick < *until);
        if stale {
            // O book não é lido há 3 refreshes: preço velho demais para gastar/vender com ele.
            if l.view.is_some() {
                tracing::warn!(event = "economy", "economia: snapshot do mercado velho demais (leituras falhando) — economia parada até ler de novo");
            }
            l.view = None;
            return;
        }
        if l.paused_until.is_some_and(|u| tick < u) {
            l.view = None; // pausa vigente: os dados lidos ficam guardados para depois
            return;
        }
        l.paused_until = None;
        if let Some(base) = &base {
            l.view = Some(view_with_skips(base, &l.skips));
        }
    }

    /// Atualiza a aba Economia com o que a conta sabe agora e publica. Não muda nada que
    /// alimente decisão.
    // PERF: clona ordens próprias e ids (≤ 100) e varre o book (~1000) uma vez por refresh.
    async fn publish_tab(&self, book_read: bool, bank: Option<crate::models::BankDetails>, extras: Extras) {
        let own_name = self.account_name.as_str();
        let now = Utc::now();
        let observed = self.account.with(|a| {
            let own_orders = a.own_orders.clone();
            let codes: HashSet<&str> = own_orders.iter().map(|o| o.code.as_str()).collect();
            let mut rivals: HashMap<String, i32> = HashMap::new();
            for o in a.orders.iter().filter(|o| o.is_sell() && o.price > 0 && codes.contains(o.code.as_str())
                && o.account.as_deref().is_none_or(|x| !x.trim().eq_ignore_ascii_case(own_name)))
            {
                let best = rivals.entry(o.code.clone()).or_insert(o.price);
                *best = (*best).min(o.price);
            }
            let typical = codes.iter()
                .filter_map(|c| Some((c.to_string(), crate::world::market::typical_price(a.history.get(*c)?)?)))
                .collect();
            Observed {
                book_read,
                bank,
                bank_gold: a.bank_known.then_some(a.bank_gold),
                rivals,
                typical,
                mine: a.created_orders.keys().cloned().collect(),
                spent_today: a.spent(now),
                hands: a.hand_gold(),
                npcs: a.npc_items.iter().flatten().map(|n| n.npc.clone()).collect(),
                own_orders,
            }
        }).await;
        let view = self.account.economy_store().as_mut().map(|s| s.apply(observed, extras, now));
        if let Some(view) = view {
            self.account.telemetry().economy(view);
        }
    }

    /// Motivo de um negócio feito pelo bot (aba Economia). Chamado ANTES de `on_success`, que
    /// tira a ordem cancelada das próprias. `goal` = meta de gear do tick; `buying` = item cuja
    /// compra o saque de ouro paga. Sem a aba carregada, não faz nada.
    pub(crate) fn record_trade(&self, step: &Step, trade: Option<&Trade>, goal: Option<&str>,
        buying: Option<&str>, at: DateTime<Utc>)
    {
        let mut guard = self.account.economy_store();
        let Some(store) = guard.as_mut() else { return };
        let at = stamp(at);
        let bought = || goal.map_or(Reason::Purchase, |g| Reason::GearBuy { goal: g.to_string() });
        let qty = trade.map_or(0, |t| t.quantity);
        let total = trade.map_or(0, |t| t.total_price);
        let code_of = |fallback: &str| trade.map_or_else(|| fallback.to_string(), |t| t.code.clone());
        // (order_id, código, quantidade, ouro, motivo)
        let (order_id, code, quantity, gold, reason) = match step {
            Step::GeBuy { id, quantity } => (Some(id.clone()), code_of(buying.unwrap_or("")), *quantity, total, bought()),
            Step::GeCreateSell { code, quantity, price } => (
                trade.and_then(|t| t.order_id.clone()), code.clone(), *quantity, price.saturating_mul(*quantity), Reason::Surplus,
            ),
            Step::GeCancel { id } => {
                let order = self.local.own_orders.iter().find(|o| &o.id == id);
                let undercut = order.zip(self.market()).is_some_and(|(o, m)| m.cheapest_listing(&o.code).is_some_and(|p| p < o.price));
                (
                    Some(id.clone()),
                    order.map_or_else(|| code_of(""), |o| o.code.clone()),
                    order.map_or(qty, |o| o.quantity),
                    0,
                    if undercut { Reason::Undercut } else { Reason::Old },
                )
            }
            Step::NpcBuy { code, quantity } | Step::NpcSell { code, quantity } => {
                let buy = matches!(step, Step::NpcBuy { .. });
                store.ledger_mut().add_npc(NpcRec { at: at.clone(), character: self.name.clone(), code: code.clone(),
                    quantity: *quantity, total, buy });
                (None, code.clone(), *quantity, total, if buy { bought() } else { Reason::Surplus })
            }
            Step::WithdrawGold { quantity } => {
                let code = buying.unwrap_or("").to_string();
                (None, code.clone(), 0, *quantity, Reason::Withdraw { code })
            }
            _ => return,
        };
        store.ledger_mut().add_reason(ReasonRec { at, character: self.name.clone(), order_id, code, quantity, gold, reason });
        let view = store.view(Utc::now());
        drop(guard);
        self.account.telemetry().economy(view);
    }

    /// Ordem de venda própria a cancelar agora (selling::stale_order), fora as que já falharam.
    pub(crate) fn stale_order(&self, tick: usize) -> Option<String> {
        let l = &self.local;
        let m = l.view.as_deref()?;
        let blocked = |id: &str| l.skips.iter().any(|(k, _)| matches!(k, MarketKey::Cancel(c) if c == id));
        let cooling = |code: &str| l.cancel_cooldown.iter().any(|(c, until)| c == code && tick < *until);
        // Só as criadas por ESTE personagem, sem falha de cancelamento e fora do cooldown do código.
        // PERF: clona as ordens próprias elegíveis (≤ 100) por tick; cold path.
        let open: Vec<GeOrder> = l.own_orders.iter()
            .filter(|o| l.mine.contains(&o.id) && !blocked(&o.id) && !cooling(&o.code))
            .cloned().collect();
        crate::brain::selling::stale_order(&open, m, tick, &l.first_seen)
    }

    /// Códigos comprados nos últimos RECENT_BUY_TICKS ticks (esquece os mais velhos).
    pub(crate) fn recently_bought(&mut self, tick: usize) -> Vec<String> {
        self.local.recent.retain(|(_, t)| tick < t + RECENT_BUY_TICKS);
        let mut out: Vec<String> = self.local.recent.iter().map(|(c, _)| c.clone()).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Reserva atômica do gasto de uma compra, logo antes de executá-la (ver
    /// AccountState::try_reserve_spend). false = o teto/reserva COMPARTILHADOS não deixam mais
    /// (outro personagem gastou desde o início do tick): a compra não vai.
    pub(crate) async fn reserve_spend(&mut self, now: DateTime<Utc>, hand_gold: i32, unit_price: i32, qty: i32) -> bool {
        if !self.enabled {
            return true;
        }
        let who = self.name.as_str();
        let leaked = self.local.in_flight.take();
        let token = self.account.with(|a| {
            // Reserva anterior que nenhum caminho fechou: na dúvida, cobrada.
            if let Some(t) = leaked {
                let cost = t.cost;
                a.settle(t, now, cost);
            }
            a.try_reserve_spend(who, now, hand_gold, unit_price, qty)
        }).await;
        let ok = token.is_some();
        self.local.in_flight = token;
        ok
    }

    /// A reserva foi negada: a compra sai por uma janela de MARKET_SKIP_WINDOW ticks (o próximo
    /// tick re-decide com o gasto/riqueza atualizados) e conta como recusa (freio de recusas).
    pub(crate) fn on_reserve_refused(&mut self, step: &Step, tick: usize) {
        if let Some(key) = market_key(step) {
            self.skip(key, Some(tick + MARKET_SKIP_WINDOW), false);
        }
        self.count_refusal(tick);
    }

    /// Passo de mercado FALHOU e o personagem NÃO pôde ser relido: não dá para saber se cobrou.
    /// A reserva fecha pelo custo planejado (na dúvida, conta).
    pub(crate) async fn keep_unverified_spend(&mut self, now: DateTime<Utc>) {
        if let Some(t) = self.local.in_flight.take() {
            let cost = t.cost;
            self.account.with(|a| a.settle(t, now, cost)).await;
            tracing::warn!(event = "economy", planned_gold = cost,
                "economia: passo de mercado falhou sem releitura do personagem — {cost} ouro planejados ficam no gasto do dia");
        }
    }

    /// Passo de mercado deu certo. Compra: contabiliza o custo (o MAIOR entre o total da
    /// resposta, o custo planejado e a queda de ouro — na dúvida conta mais, nunca menos), marca
    /// como comprado agora e, se foi no GE, relê o book no próximo tick. Venda no GE: a ordem
    /// criada entra nas ordens próprias (sem esperar o refresh: evita postar o mesmo item de novo).
    /// Cancelamento: sai das ordens próprias. Devolve o custo contabilizado (só compras).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn on_success(&mut self, step: &Step, trade: Option<&Trade>, planned_cost: i32,
        gold_before: i32, gold_after: i32, tick: usize, now: DateTime<Utc>) -> Option<i32>
    {
        match step {
            Step::GeBuy { .. } | Step::NpcBuy { .. } => {
                let reported = trade.map_or(0, |t| t.total_price);
                let cost = reported.max(planned_cost).max(gold_before.saturating_sub(gold_after)).max(0);
                let code = match (step, trade) {
                    (_, Some(t)) => Some(t.code.clone()),
                    (Step::NpcBuy { code, .. }, None) => Some(code.clone()),
                    _ => None,
                };
                let qty = trade.map_or(0, |t| t.quantity);
                let token = self.local.in_flight.take();
                let ge = matches!(step, Step::GeBuy { .. });
                let unit_code = code.clone().filter(|_| qty > 0);
                let bought = self.account.with(|a| {
                    match token {
                        Some(t) => a.settle(t, now, cost),
                        None => a.book_spend(now, cost),
                    }
                    if let Some(code) = unit_code {
                        // Preço unitário arredondado para CIMA (nunca subestima o custo).
                        let unit = (cost + qty - 1) / qty;
                        match a.bought_cost.iter_mut().find(|(c, _)| *c == code) {
                            Some(e) => e.1 = e.1.max(unit),
                            None => a.bought_cost.push((code, unit)),
                        }
                    }
                    if ge {
                        a.orders_due = true;
                    }
                    a.bought_cost.clone()
                }).await;
                self.local.bought_cost = bought;
                if let Some(code) = code {
                    self.local.recent.push((code, tick));
                }
                Some(cost)
            }
            Step::GeCreateSell { code, quantity, price } => {
                if let Some(id) = trade.and_then(|t| t.order_id.clone()) {
                    let order = GeOrder {
                        id: id.clone(), type_: "sell".into(), account: Some(self.account_name.clone()), code: code.clone(),
                        quantity: *quantity, price: *price, created_at: String::new(),
                    };
                    let who = self.name.as_str();
                    let o = order.clone();
                    self.account.with(|a| a.add_own_order(o, who)).await;
                    self.local.first_seen.insert(id.clone(), tick);
                    self.local.mine.insert(id);
                    self.local.own_orders.push(order);
                }
                None
            }
            Step::GeCancel { id } => {
                let code = self.local.own_orders.iter().find(|o| &o.id == id).map(|o| o.code.clone())
                    .or_else(|| trade.map(|t| t.code.clone()));
                self.account.with(|a| a.remove_own_order(id)).await;
                self.local.own_orders.retain(|o| &o.id != id);
                self.local.first_seen.remove(id);
                // Cooldown do código: os itens voltaram, mas não são relistados (nem a próxima
                // ordem dele recancelada) por CANCEL_COOLDOWN_TICKS.
                if let Some(code) = code {
                    let until = tick + CANCEL_COOLDOWN_TICKS;
                    self.local.cancel_cooldown.push((code.clone(), until));
                    self.skip(MarketKey::Sell(code), Some(until), true);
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
    pub(crate) async fn on_failure(&mut self, step: &Step, err: &GameError, tick: usize) -> Option<bool> {
        let key = market_key(step)?;
        let refusal = err.is_market_refusal();
        let vanished = matches!(step, Step::GeBuy { .. })
            && matches!(err, GameError::Api { code: 404, .. } | GameError::GeNotEnoughInOrder { .. });
        if vanished {
            self.account.with(|a| a.orders_due = true).await;
        }
        // Limite de ordens (433) é passageiro (ordens vendem/expiram): só janela, mesmo sendo recusa.
        let session = refusal && !matches!(err, GameError::GeOrderLimit { .. });
        self.skip(key, if session { None } else { Some(tick + MARKET_SKIP_WINDOW) }, false);
        if refusal {
            self.count_refusal(tick);
        }
        Some(refusal)
    }

    /// Passo de mercado FALHOU e o personagem foi relido: se o ouro caiu (`gold_before − gold_now`
    /// positivo), a ação provavelmente aconteceu no servidor e só a resposta se perdeu — o valor vai
    /// para o gasto do dia (na dúvida, conta) e, numa compra, o código entra em "comprado agora".
    /// A reserva da compra (se houver) fecha pela queda observada; sem queda, a reserva é
    /// devolvida (comprovadamente não cobrou). Sempre relê o book no próximo tick.
    pub(crate) async fn book_failed_market_step(&mut self, step: &Step, code: Option<&str>, gold_before: i32,
        gold_now: i32, tick: usize, now: DateTime<Utc>)
    {
        if market_key(step).is_none() {
            return;
        }
        let drop = gold_before.saturating_sub(gold_now);
        let token = self.local.in_flight.take();
        self.account.with(|a| {
            a.orders_due = true;
            match (token, drop > 0) {
                (Some(t), true) => a.settle_observed(t, now, drop),
                (Some(t), false) => a.release(t),
                (None, true) => a.book_spend(now, drop),
                (None, false) => {}
            }
        }).await;
        if drop > 0 {
            tracing::warn!(event = "economy", spent_gold = drop,
                "economia: passo de mercado falhou mas o ouro caiu {drop} — contabilizado no gasto do dia");
            if let (Step::GeBuy { .. } | Step::NpcBuy { .. }, Some(code)) = (step, code) {
                self.local.recent.push((code.to_string(), tick));
            }
        }
    }

    /// Compra deu certo: o item chegou ao inventário (`after > before`)? Se não (ex.: foi para os
    /// pending items), bloqueia nova compra do código até a quantidade subir ou RECENT_BUY_TICKS.
    pub(crate) fn track_delivery(&mut self, code: &str, before: i32, after: i32, tick: usize) {
        self.local.deliveries.retain(|(c, _, _)| c != code);
        if after <= before {
            tracing::warn!(event = "economy", item = %code,
                "economia: compra nao refletiu no inventario ({code}: {before} → {after}); sem nova compra dele por enquanto");
            self.local.deliveries.push((code.to_string(), before, tick));
        }
    }

    /// Códigos bloqueados para compra neste tick (ver track_delivery); libera os que chegaram/expiraram.
    pub(crate) fn buy_blocked(&mut self, inventory: &[InventorySlot], tick: usize) -> Vec<String> {
        let qty = |code: &str| inventory.iter().filter(|s| s.code == code).map(|s| s.quantity).sum::<i32>();
        self.local.deliveries.retain(|(c, before, t)| qty(c) <= *before && tick < t + RECENT_BUY_TICKS);
        self.local.deliveries.iter().map(|(c, _, _)| c.clone()).collect()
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
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() }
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

    // Item que entrou na mochila entre dois refreshes (ou de um personagem que nunca é o leitor):
    // o histórico dele é lido antes de precificar, sem reler o book e só uma vez.
    #[tokio::test]
    async fn listed_item_without_history_is_fetched_before_the_next_refresh() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        e.refresh(&mock, 1, &wanted(&["copper_bar"])).await;
        e.refresh(&mock, 2, &wanted(&["copper_bar"])).await;
        assert_eq!(count(&mock, "get_ge_history(copper_bar)"), 1);
        assert_eq!(count(&mock, "get_ge_orders"), 1);
    }

    // Sem o histórico lido não há teto: o item não é cotado no GE até ele chegar.
    #[tokio::test]
    async fn unread_history_blocks_ge_pricing() {
        let mock = mock_with_book();
        let book: Vec<GeOrder> = (0..30).map(|i| order(&format!("x{i}"), ["a", "b", "c"][i % 3], &format!("item{:02}", i / 3), 1, 100)).collect();
        mock.set_ge_book(book.clone());
        let many: Vec<String> = (0..10).map(|i| format!("item{i:02}")).collect();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &many[..9]).await;
        assert!(e.market().unwrap().ge_sell_price("item00").is_some(), "histórico lido (vazio) → cotável");
        assert!(e.market().unwrap().ge_sell_price("item09").is_none(), "histórico nunca lido → não cotável");
        e.refresh(&mock, 1, &many).await;
        assert!(e.market().unwrap().ge_sell_price("item09").is_some());
    }

    // ---- aba Economia ----

    async fn tab(dir: &std::path::Path, roster: &[&str]) -> (AccountHandle, Economy) {
        let handle = AccountHandle::with_telemetry(crate::telemetry::Telemetry::enabled(&[]));
        let roster: Vec<String> = roster.iter().map(|s| s.to_string()).collect();
        handle.load_economy(dir, Some(9), &roster);
        let e = Economy::attach(&world(), ACC, &handle, "a").await;
        (handle, e)
    }

    fn view_of(h: &AccountHandle) -> protocol::EconomyView { h.telemetry().snapshot().unwrap().economy }

    fn tab_mock() -> MockGameClient {
        let mock = mock_with_book();
        mock.set_my_ge_history(vec![GeHistoryEntry { order_id: "s1".into(), seller: ACC.into(), buyer: "x".into(),
            code: "sap".into(), quantity: 2, price: 5, sold_at: chrono::Utc::now().to_rfc3339() }]);
        mock.set_pending_items(vec![crate::world::models::PendingItem { id: "p1".into(), source: "achievement".into(),
            ..Default::default() }]);
        mock.set_bank_slots_used(12);
        mock
    }

    #[tokio::test]
    async fn scheduled_refresh_feeds_the_tab_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut e) = tab(dir.path(), &["a"]).await;
        e.refresh(&tab_mock(), 0, &[]).await;
        let v = view_of(&handle);
        assert!(v.as_of.is_some());
        assert_eq!((v.sold_7d, v.pending.len(), v.bank_slots_used, v.orders.len()), (10, 1, Some(12), 1));
        assert_eq!(v.orders[0].rival, Some(3));
        let (handle, _) = tab(dir.path(), &["a"]).await;
        let again = view_of(&handle);
        assert_eq!((again.sold_7d, again.as_of, again.orders.len()), (10, v.as_of, 1));
    }

    #[tokio::test]
    async fn failed_extra_read_keeps_previous_values_and_the_others_apply() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut e) = tab(dir.path(), &["a"]).await;
        let mock = tab_mock();
        mock.set_npc_items(vec![NpcItem { code: "feather".into(), npc: "herbal_merchant".into(), currency: "gold".into(),
            buy_price: Some(2), sell_price: None }]);
        let event = |code: &str| crate::world::models::ActiveEvent { code: code.into(), expiration: "2999-01-01T00:00:00Z".into() };
        mock.set_active_events(vec![event("herbal_merchant"), event("corrupted_ogre")]);
        e.refresh(&mock, 0, &[]).await;
        assert_eq!(view_of(&handle).merchants.iter().map(|m| m.code.clone()).collect::<Vec<_>>(), vec!["herbal_merchant"]);
        mock.fail_events(true);
        mock.set_bank_slots_used(13);
        e.refresh(&mock, MARKET_REFRESH_TICKS, &[]).await;
        assert_eq!((view_of(&handle).merchants.len(), view_of(&handle).bank_slots_used), (1, Some(13)));
    }

    #[tokio::test]
    async fn extra_reads_only_on_scheduled_refresh_and_only_with_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let (_h, mut e) = tab(dir.path(), &["a"]).await;
        let mock = tab_mock();
        for tick in 0..MARKET_REFRESH_TICKS {
            e.refresh(&mock, tick, &[]).await;
        }
        assert_eq!(count(&mock, "get_my_ge_history"), 1);
        let plain = tab_mock();
        Economy::new(&world(), ACC).refresh(&plain, 0, &[]).await;
        assert_eq!(count(&plain, "get_my_ge_history"), 0);
    }

    #[tokio::test]
    async fn display_data_does_not_change_decisions() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut with_tab) = tab(dir.path(), &["a"]).await;
        let mock = tab_mock();
        mock.set_ge_history("copper_bar", hist("copper_bar", 2));
        with_tab.refresh(&mock, 0, &[]).await;
        let mut plain = Economy::new(&world(), ACC);
        plain.refresh(&mock, 0, &[]).await;
        let (m, p) = (with_tab.market().unwrap(), plain.market().unwrap());
        assert_eq!(m.median("copper_bar"), None);
        assert_eq!(m.median("copper_bar"), p.median("copper_bar"));
        assert_eq!(m.sell_quote("copper_bar", 1), p.sell_quote("copper_bar", 1));
        assert_eq!(m.buy_offer("copper_bar", 1), p.buy_offer("copper_bar", 1));
        assert_eq!(view_of(&handle).orders[0].typical, Some(2.0));
    }

    #[tokio::test]
    async fn gold_is_sampled_only_with_every_character_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut e) = tab(dir.path(), &["a", "b"]).await;
        let mock = tab_mock();
        e.refresh(&mock, 0, &[]).await;
        assert!(view_of(&handle).gold_all.is_empty());
        assert_eq!(view_of(&handle).hand_gold, None);
        let mut c = character_at(0, 0);
        c.gold = 7;
        let (mut x, mut y) = (c.clone(), c.clone());
        x.name = "a".into();
        y.name = "b".into();
        handle.with(|a| { a.publish_character(&x); a.publish_character(&y); }).await;
        e.refresh(&mock, MARKET_REFRESH_TICKS, &[]).await;
        let v = view_of(&handle);
        assert_eq!((v.hand_gold, v.gold_all.len()), (Some(14), 1));
    }

    #[tokio::test]
    async fn each_market_step_records_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut e) = tab(dir.path(), &["a"]).await;
        let mock = mock_with_book();
        // A nossa a 1 está abaixo das concorrentes (3); a de feather não tem concorrente.
        mock.set_my_ge_orders(vec![order("cheap", ACC, "copper_bar", 5, 1), order("dear", ACC, "copper_bar", 5, 9)]);
        e.refresh(&mock, 0, &[]).await;
        let at = utc(2026, 12, 5, 12, 0);
        let t = |code: &str, id: Option<&str>| Trade { code: code.into(), quantity: 2, total_price: 8, order_id: id.map(str::to_string) };
        let buy = Step::GeBuy { id: "o1".into(), quantity: 2 };
        e.record_trade(&buy, Some(&t("copper_bar", None)), Some("copper_helmet"), Some("copper_bar"), at);
        e.record_trade(&buy, Some(&t("copper_bar", None)), None, Some("copper_bar"), at);
        e.record_trade(&Step::GeCreateSell { code: "sap".into(), quantity: 2, price: 4 }, Some(&t("sap", Some("n1"))), None, None, at);
        e.record_trade(&Step::GeCancel { id: "dear".into() }, None, None, None, at);
        e.record_trade(&Step::GeCancel { id: "cheap".into() }, None, None, None, at);
        e.record_trade(&Step::NpcSell { code: "egg".into(), quantity: 2 }, Some(&t("egg", None)), None, None, at);
        e.record_trade(&Step::WithdrawGold { quantity: 50 }, None, None, Some("helmet"), at);
        e.record_trade(&Step::Rest, None, None, None, at);
        let mut guard = handle.economy_store();
        let records = guard.as_mut().unwrap().ledger_mut().records().to_vec();
        drop(guard);
        let reasons: Vec<(Option<String>, Reason)> = records.iter().filter_map(|r| match r {
            crate::brain::ledger::Record::Reason(x) => Some((x.order_id.clone(), x.reason.clone())),
            _ => None,
        }).collect();
        assert_eq!(reasons, vec![
            (Some("o1".into()), Reason::GearBuy { goal: "copper_helmet".into() }),
            (Some("o1".into()), Reason::Purchase),
            (Some("n1".into()), Reason::Surplus),
            (Some("dear".into()), Reason::Undercut),
            (Some("cheap".into()), Reason::Old),
            (None, Reason::Surplus),
            (None, Reason::Withdraw { code: "helmet".into() }),
        ]);
        assert_eq!(records.iter().filter(|r| matches!(r, crate::brain::ledger::Record::Npc(_))).count(), 1);
        assert!(view_of(&handle).trades.iter().any(|x| x.kind == protocol::TradeKind::Withdrew));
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
        assert_eq!(e.on_failure(&step, &refused, 3).await, Some(true));
        // o1 sai já deste snapshot E de todos os seguintes (sessão).
        let pick = |e: &Economy| e.market().unwrap().buy_offer("copper_bar", 2).map(|o| o.source);
        assert_ne!(pick(&e), Some(crate::world::market::OfferSource::Ge { order_id: "o1".into(), available: 10 }));
        e.refresh(&mock, 500, &[]).await;
        assert_ne!(pick(&e), Some(crate::world::market::OfferSource::Ge { order_id: "o1".into(), available: 10 }));
        // Passo que não é de mercado: não é com a economia.
        assert_eq!(e.on_failure(&Step::Gather, &refused, 3).await, None);
    }

    #[tokio::test]
    async fn vanished_order_invalidates_snapshot() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let gone = GameError::Api { code: 404, message: "Order not found.".into() };
        assert_eq!(e.on_failure(&Step::GeBuy { id: "o1".into(), quantity: 2 }, &gone, 1).await, Some(true));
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
        assert_eq!(e.on_failure(&step, &flaky, 0).await, Some(false));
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
            e.on_failure(&Step::GeBuy { id: format!("x{i}"), quantity: 1 }, &refused, 7).await;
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
            e.on_failure(&Step::GeBuy { id: format!("y{t}"), quantity: 1 }, &refused, t).await;
        }
        assert!(e.market().is_some());
    }

    #[tokio::test]
    async fn buy_success_books_spend_and_marks_recent() {
        let mut e = Economy::new(&world(), ACC);
        let now = utc(2026, 11, 18, 12, 0);
        let step = Step::GeBuy { id: "o1".into(), quantity: 2 };
        let trade = Trade { code: "copper_bar".into(), quantity: 2, total_price: 6, order_id: Some("o1".into()) };
        // Custo contabilizado = o MAIOR entre resposta, plano e queda de ouro (na dúvida, conta mais).
        assert_eq!(e.on_success(&step, Some(&trade), 6, 1_000, 994, 5, now).await, Some(6));
        let weird = Trade { total_price: 0, ..trade.clone() };
        assert_eq!(e.on_success(&step, Some(&weird), 8, 994, 990, 6, now).await, Some(8));
        assert_eq!(e.spent_today(now).await, 14);
        // Custo unitário por código (o maior pago, arredondado para cima): 6/2 = 3, depois 8/2 = 4.
        assert_eq!(e.bought_cost(), &[("copper_bar".to_string(), 4)]);
        assert_eq!(e.recently_bought(6), vec!["copper_bar".to_string()]);
        assert!(e.recently_bought(6 + RECENT_BUY_TICKS).is_empty(), "esquece depois de N ticks");
        // Venda não é gasto.
        let sell = Step::NpcSell { code: "feather".into(), quantity: 3 };
        let t = Trade { code: "feather".into(), quantity: 3, total_price: 6, order_id: None };
        assert_eq!(e.on_success(&sell, Some(&t), 0, 990, 996, 7, now).await, None);
        assert_eq!(e.spent_today(now).await, 14);
    }

    #[tokio::test]
    async fn observed_gold_drop_after_failed_buy_is_booked_and_marked_recent() {
        let mut e = Economy::new(&world(), ACC);
        let now = utc(2026, 11, 18, 12, 0);
        // Compra falhou (rede), mas o ouro caiu 40: foi comprado — conta no teto e em recentes.
        e.book_failed_market_step(&Step::GeBuy { id: "o1".into(), quantity: 2 }, Some("copper_bar"), 340, 300, 4, now).await;
        assert_eq!(e.spent_today(now).await, 40);
        assert_eq!(e.recently_bought(4), vec!["copper_bar".to_string()]);
        // Ouro não caiu (ou subiu, numa venda): nada contabilizado.
        e.book_failed_market_step(&Step::NpcSell { code: "f".into(), quantity: 2 }, Some("f"), 300, 310, 5, now).await;
        e.book_failed_market_step(&Step::NpcBuy { code: "f".into(), quantity: 2 }, Some("f"), 300, 300, 5, now).await;
        assert_eq!(e.spent_today(now).await, 40);
    }

    #[tokio::test]
    async fn failed_market_step_invalidates_snapshot() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let now = utc(2026, 11, 18, 12, 0);
        e.book_failed_market_step(&Step::GeBuy { id: "o1".into(), quantity: 2 }, Some("copper_bar"), 340, 336, 1, now).await;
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
        e.on_success(&sell, Some(&t1), 0, 0, 0, 0, now).await;
        e.on_success(&Step::GeCancel { id: "n1".into() }, Some(&t1), 0, 0, 0, 70, now).await;
        // Não relista (nenhuma cotação de venda) durante o cooldown...
        assert_eq!(e.market().unwrap().sell_quote("feather", 1), None);
        e.refresh(&mock, 100, &[]).await;
        assert_eq!(e.market().unwrap().sell_quote("feather", 1), None);
        // ...nem recancela uma ordem nova do mesmo código.
        let t2 = Trade { order_id: Some("n2".into()), ..t1.clone() };
        e.on_success(&sell, Some(&t2), 0, 0, 0, 100, now).await;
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
        assert_eq!(e.on_failure(&sell, &limit, 0).await, Some(true), "recusa: sem strike");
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
    async fn restart_keeps_account_state() {
        // Reinício do live_loop = Economy nova sobre o MESMO AccountHandle: gasto do dia, custo
        // pago por código, renda de vendas e a base do banco continuam; uma conta nova começa do zero.
        let handle = AccountHandle::new();
        let now = utc(2026, 11, 18, 12, 0);
        let mock = mock_with_book();
        mock.set_bank_gold(1000);
        let mut first = Economy::attach(&world(), ACC, &handle, "hero").await;
        let step = Step::GeBuy { id: "o1".into(), quantity: 2 };
        let trade = Trade { code: "copper_bar".into(), quantity: 2, total_price: 6, order_id: Some("o1".into()) };
        first.on_success(&step, Some(&trade), 6, 1_000, 994, 5, now).await;
        first.book_failed_market_step(&step, Some("copper_bar"), 994, 990, 6, now).await; // +4
        first.refresh(&mock, 0, &[]).await;
        mock.set_bank_gold(1100); // venda creditada: +100
        first.refresh(&mock, 20, &[]).await;
        assert_eq!(first.sales_income(), 100);

        let mut second = Economy::attach(&world(), ACC, &handle, "hero").await;
        assert_eq!(second.spent_today(now).await, 10);
        assert_eq!(second.bought_cost(), &[("copper_bar".to_string(), 3)]);
        assert_eq!(second.sales_income(), 100);
        // O relógio da conta continua (tick 0 do reinício = tick 20 da conta): sem releitura
        // imediata; a próxima leitura agendada mede a renda a partir da base mantida.
        second.refresh(&mock, 0, &[]).await;
        assert_eq!(count(&mock, "get_bank_details"), 2);
        mock.set_bank_gold(1150);
        second.refresh(&mock, 20, &[]).await;
        assert_eq!(second.sales_income(), 150);
        assert_eq!(handle.with(|a| a.sales_income).await, 150);

        let fresh = Economy::new(&world(), ACC);
        assert_eq!(fresh.spent_today(now).await, 0);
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
        assert_eq!(e.spent_today(utc(2026, 11, 18, 12, 0)).await, 0);
        // Saque do próprio bot (saldo vem da resposta) não é renda nem gasto.
        e.set_bank_gold_from_response(1196).await;
        mock.set_bank_gold(1196);
        e.refresh(&mock, 40, &[]).await;
        assert_eq!(e.sales_income(), 240);
        // Saque que falhou (saldo incerto): a próxima leitura é base nova, sem "renda" inventada.
        e.bank_uncertain().await;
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
        e.bank_uncertain().await;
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
        e.bank_uncertain().await;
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
        e.on_success(&step, Some(&t), 0, 0, 0, 10, now).await;
        assert_eq!(e.own_orders().iter().map(|o| (o.id.as_str(), o.price)).collect::<Vec<_>>(), vec![("new1", 9)]);
        assert_eq!(e.stale_order(10 + STALE_ORDER_TICKS - 1), None);
        assert_eq!(e.stale_order(10 + STALE_ORDER_TICKS), Some("new1".to_string()));
        // Cancelamento recusado → essa ordem nunca mais é candidata (sem loop de cancel).
        let cancel = Step::GeCancel { id: "new1".into() };
        e.on_failure(&cancel, &GameError::GeNotOrderOwner { message: "x".into() }, 80).await;
        assert_eq!(e.stale_order(200), None);
        // Cancelamento bem-sucedido tira a ordem da lista local.
        let mut e2 = Economy::new(&world(), ACC);
        e2.refresh(&mock, 0, &[]).await;
        e2.on_success(&step, Some(&t), 0, 0, 0, 10, now).await;
        e2.on_success(&cancel, Some(&t), 0, 0, 0, 80, now).await;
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

    // --- Slice 5 (Task 2): conta compartilhada entre personagens ---

    async fn pair(handle: &AccountHandle) -> (Economy, Economy) {
        (Economy::attach(&world(), ACC, handle, "a").await, Economy::attach(&world(), ACC, handle, "b").await)
    }

    #[tokio::test]
    async fn bank_gold_withdraw_by_one_is_visible_to_other() {
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        mock.set_bank_gold(1_000);
        let (mut a, mut b) = pair(&handle).await;
        a.refresh(&mock, 0, &[]).await;
        b.refresh(&mock, 0, &[]).await;
        assert_eq!(count(&mock, "get_bank_details"), 1, "o banco é da conta: 1 leitura serve aos dois");
        assert_eq!(b.bank_for_wealth(), 1_000);
        // A saca 300: a resposta é a nova base para TODOS.
        a.set_bank_gold_from_response(700).await;
        b.refresh(&mock, 1, &[]).await;
        assert_eq!((b.bank_gold(), b.bank_for_wealth()), (700, 700));
        // Saque de A falhou (saldo incerto): B também para de contar o banco.
        a.bank_uncertain().await;
        mock.fail_market_reads(true);
        b.refresh(&mock, 2, &[]).await;
        assert_eq!(b.bank_for_wealth(), 0);
    }

    #[tokio::test]
    async fn cancel_only_orders_created_by_this_character() {
        let handle = AccountHandle::new();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_npc_items(vec![NpcItem { code: "feather".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: None, sell_price: Some(2) }]);
        let (mut a, mut b) = pair(&handle).await;
        a.refresh(&mock, 0, &[]).await;
        b.refresh(&mock, 0, &[]).await;
        let now = utc(2026, 11, 18, 12, 0);
        let sell = Step::GeCreateSell { code: "feather".into(), quantity: 5, price: 9 };
        let t = Trade { code: "feather".into(), quantity: 5, total_price: 45, order_id: Some("a1".into()) };
        a.on_success(&sell, Some(&t), 0, 0, 0, 1, now).await;
        mock.set_my_ge_orders(vec![order("a1", ACC, "feather", 5, 9)]); // o servidor também a lista
        // B vê a ordem (ordens próprias são da conta: não posta o mesmo de novo)...
        b.refresh(&mock, 1, &[]).await;
        assert_eq!(b.own_orders().iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), vec!["a1"]);
        // ...mas nunca a cancela; A sim, depois de STALE_ORDER_TICKS.
        let late = 1 + STALE_ORDER_TICKS * 5;
        b.refresh(&mock, late, &[]).await;
        assert_eq!(b.stale_order(late), None);
        a.refresh(&mock, late, &[]).await;
        assert_eq!(a.stale_order(late), Some("a1".to_string()));
    }

    #[tokio::test]
    async fn market_refresh_runs_once_per_period_across_characters() {
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        let mut es = Vec::new();
        for n in ["a", "b", "c"] { es.push(Economy::attach(&world(), ACC, &handle, n).await); }
        for tick in 0..45 {
            for e in es.iter_mut() { e.refresh(&mock, tick, &[]).await; }
        }
        // 3 personagens em passo = o relógio de 1: ticks 0, 20, 40 → 3 leituras do book (não 9).
        assert_eq!(count(&mock, "get_ge_orders"), 3, "{:?}", mock.data_calls());
        assert_eq!(count(&mock, "get_bank_details"), 3);
        assert_eq!(count(&mock, "get_npc_items"), 1);
        for e in &es { assert!(e.market().unwrap().buy_offer("copper_bar", 2).is_some(), "todos veem o snapshot"); }
    }

    #[tokio::test(start_paused = true)]
    async fn account_lock_not_held_during_http_refresh() {
        // A lê o mercado com latência de 10 s; B, no meio, faz o tick dele (pula o refresh — A
        // está lendo) e usa a conta (gasto do dia) sem esperar a leitura de A.
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        mock.set_read_delay(std::time::Duration::from_secs(10));
        let (mut a, mut b) = pair(&handle).await;
        let start = tokio::time::Instant::now();
        let now = utc(2026, 11, 18, 12, 0);
        let fa = async { a.refresh(&mock, 0, &[]).await; start.elapsed() };
        let fb = async {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            assert!(handle.with(|s| s.refreshing()).await, "A ainda está lendo");
            b.refresh(&mock, 0, &[]).await;
            let _ = b.spent_today(now).await;
            start.elapsed()
        };
        let (ta, tb) = tokio::join!(fa, fb);
        assert!(ta >= std::time::Duration::from_secs(30), "A leu banco + book + próprias + NPC com latência: {ta:?}");
        assert!(tb < std::time::Duration::from_secs(2), "B não esperou a leitura HTTP de A: {tb:?}");
        assert_eq!(count(&mock, "get_ge_orders"), 1, "B não leu em paralelo");
        assert!(!handle.with(|s| s.refreshing()).await);
        // No tick seguinte B pega o snapshot que A trouxe.
        b.refresh(&mock, 1, &[]).await;
        assert!(b.market().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn refreshing_flag_released_on_failure_and_on_panic_path() {
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        let (mut a, mut b) = pair(&handle).await;
        // Falha de leitura: a flag sai e a pendência (banco) fica para a próxima.
        mock.fail_market_reads(true);
        a.refresh(&mock, 0, &[]).await;
        assert!(!handle.with(|s| s.refreshing()).await);
        // Future cancelado no meio da leitura (timeout / task abortada): a flag sai no Drop.
        mock.fail_market_reads(false);
        mock.set_read_delay(std::time::Duration::from_secs(10));
        handle.with(|s| s.orders_due = true).await;
        let r = tokio::time::timeout(std::time::Duration::from_secs(1), a.refresh(&mock, 1, &[])).await;
        assert!(r.is_err(), "cancelado no meio");
        assert!(!handle.with(|s| s.refreshing()).await, "flag não pode ficar presa");
        // E outro personagem consegue ler depois (a leitura cancelada não travou a conta).
        let before = count(&mock, "get_ge_orders");
        handle.with(|s| s.orders_due = true).await;
        b.refresh(&mock, 2, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), before + 1);
    }

    #[tokio::test]
    async fn reservation_is_shared_and_finishes_once() {
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        mock.set_bank_gold(400);
        let (mut a, mut b) = pair(&handle).await;
        a.refresh(&mock, 0, &[]).await;
        b.refresh(&mock, 0, &[]).await;
        let now = utc(2026, 11, 18, 12, 0);
        // A reserva 4 × 20 = 80 (mão 0, banco 400 → sobra 320).
        assert!(a.reserve_spend(now, 0, 20, 4).await);
        // B, no mesmo instante: o gasto do dia já tem os 80 e o banco "prometido" sai da riqueza.
        b.refresh(&mock, 1, &[]).await;
        assert_eq!(b.spent_today(now).await, 80);
        assert_eq!(b.bank_for_wealth(), 320);
        assert!(!b.reserve_spend(now, 0, 20, 2).await, "320 − 40 < 300: a reserva compartilhada nega");
        // A compra de A foi recusada e o ouro não caiu: devolvida.
        let step = Step::GeBuy { id: "o1".into(), quantity: 4 };
        a.book_failed_market_step(&step, Some("copper_bar"), 0, 0, 1, now).await;
        assert_eq!(b.spent_today(now).await, 0);
        assert!(b.reserve_spend(now, 0, 20, 2).await, "liberado: 400 − 40 ≥ 300");
        // B: compra perdida e personagem não relido → o planejado fica.
        b.keep_unverified_spend(now).await;
        assert_eq!(a.spent_today(now).await, 40);
        // A: compra perdida com o ouro caindo 30 → fica a queda.
        assert!(a.reserve_spend(now, 1_000, 20, 2).await);
        a.book_failed_market_step(&step, Some("copper_bar"), 1_000, 970, 2, now).await;
        assert_eq!(a.spent_today(now).await, 70);
        // A: compra OK com resposta maior que o planejado → conta a resposta, uma vez.
        assert!(a.reserve_spend(now, 1_000, 5, 2).await);
        let trade = Trade { code: "copper_bar".into(), quantity: 2, total_price: 12, order_id: Some("o1".into()) };
        assert_eq!(a.on_success(&step, Some(&trade), 10, 1_000, 988, 3, now).await, Some(12));
        assert_eq!(a.spent_today(now).await, 82);
        assert_eq!(handle.with(|s| s.in_flight_total()).await, 0);
    }

    #[tokio::test]
    async fn reservation_refused_skips_buy_for_a_window_and_counts_refusal() {
        let mock = mock_with_book();
        let mut e = Economy::new(&world(), ACC);
        e.refresh(&mock, 0, &[]).await;
        let step = Step::GeBuy { id: "o1".into(), quantity: 2 };
        e.on_reserve_refused(&step, 3);
        let pick = |e: &Economy| e.market().unwrap().buy_offer("copper_bar", 2).map(|o| o.source);
        assert_ne!(pick(&e), Some(crate::world::market::OfferSource::Ge { order_id: "o1".into(), available: 10 }));
        for i in 1..MAX_REFUSALS_PER_TICK {
            e.on_reserve_refused(&Step::GeBuy { id: format!("z{i}"), quantity: 1 }, 3);
        }
        assert!(e.market().is_none(), "freio de recusas vale para reserva negada");
    }

    #[tokio::test(start_paused = true)]
    async fn hung_refresh_times_out_and_clears_refreshing_flag() {
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        let (mut a, _b) = pair(&handle).await;
        a.refresh(&mock, 0, &[]).await;
        assert!(a.market().unwrap().buy_offer("copper_bar", 1).is_some());
        crate::live_log::take_captured();
        // Socket parado: a leitura "nunca" volta.
        mock.set_read_delay(std::time::Duration::from_secs(1_000_000));
        handle.with(|s| s.orders_due = true).await;
        let start = tokio::time::Instant::now();
        a.refresh(&mock, 1, &[]).await;
        let took = start.elapsed();
        assert!(took >= REFRESH_TIMEOUT && took < REFRESH_TIMEOUT + std::time::Duration::from_secs(1), "{took:?}");
        assert!(!handle.with(|s| s.refreshing()).await, "flag solta no timeout");
        assert!(a.market().unwrap().buy_offer("copper_bar", 1).is_some(), "snapshot anterior mantido");
        let logs: Vec<String> = crate::live_log::take_captured().into_iter().filter(|l| l.contains("tempo esgotado")).collect();
        assert_eq!(logs.len(), 1, "{logs:?}");
        // Segundo timeout seguido: não loga de novo (mesma sequência de falhas).
        handle.with(|s| s.orders_due = true).await;
        a.refresh(&mock, 2, &[]).await;
        assert_eq!(crate::live_log::take_captured().into_iter().filter(|l| l.contains("tempo esgotado")).count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn other_character_can_refresh_after_a_hung_read_times_out() {
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        let (mut a, mut b) = pair(&handle).await;
        mock.set_read_delay(std::time::Duration::from_secs(1_000_000));
        let fa = a.refresh(&mock, 0, &[]);
        let fb = async {
            tokio::time::sleep(REFRESH_TIMEOUT + std::time::Duration::from_secs(1)).await;
            // A rede voltou; A desistiu da leitura pendurada: B lê no tick dele.
            mock.set_read_delay(std::time::Duration::ZERO);
            handle.with(|s| s.orders_due = true).await;
            let before = count(&mock, "get_ge_orders");
            b.refresh(&mock, 1, &[]).await;
            count(&mock, "get_ge_orders") - before
        };
        let ((), b_reads) = tokio::join!(fa, fb);
        assert_eq!(b_reads, 1, "B leu depois do timeout de A");
        assert!(b.market().is_some());
        assert!(!handle.with(|s| s.refreshing()).await);
    }

    // ---- Limitador de taxa x refresh (slice 5, Task 5 fix I2) ----

    #[tokio::test(start_paused = true)]
    async fn refresh_not_killed_by_limiter_wait() {
        // Balde de dados bloqueado 60 s (Retry-After) + 20 s por leitura de "HTTP": a fase passa
        // de 90 s no relógio, mas só ~40–60 s são HTTP. O teto conta só o HTTP: a leitura termina.
        use crate::client::{Bucket, RateBudget};
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        let budget = std::sync::Arc::new(RateBudget::new());
        mock.set_limiter(budget.clone());
        let (mut a, _b) = pair(&handle).await;
        crate::live_log::take_captured();
        budget.on_429_retry_after(Bucket::Data, Some(std::time::Duration::from_secs(60)));
        mock.set_read_delay(std::time::Duration::from_secs(20));
        let start = tokio::time::Instant::now();
        a.refresh(&mock, 0, &[]).await;
        let took = start.elapsed();
        assert!(took > REFRESH_TIMEOUT, "o cenário precisa passar de 90 s no relógio: {took:?}");
        assert!(a.market().unwrap().buy_offer("copper_bar", 1).is_some(), "leitura aplicada");
        let logs = crate::live_log::take_captured();
        assert!(!logs.iter().any(|l| l.contains("tempo esgotado")), "{logs:?}");
        assert!(!handle.with(|s| s.refreshing()).await);
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_skipped_when_hourly_data_budget_nearly_exhausted() {
        use crate::client::{Bucket, RateBudget};
        let handle = AccountHandle::new();
        let mock = mock_with_book();
        let budget = std::sync::Arc::new(RateBudget::new());
        mock.set_limiter(budget.clone());
        budget.record_hourly_for_test(Bucket::Data, 1500); // sobram 80 de 1580 (< 10%)
        let (mut a, _b) = pair(&handle).await;
        crate::live_log::take_captured();
        a.refresh(&mock, 0, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 0);
        assert!(a.market().is_none());
        a.refresh(&mock, 1, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 0);
        let skip = |l: Vec<String>| l.into_iter().filter(|x| x.contains("orçamento de dados")).count();
        assert_eq!(skip(crate::live_log::take_captured()), 1, "loga 1x por episódio");
        // A janela de 1 h andou: volta a ler, e um novo aperto loga de novo.
        tokio::time::advance(std::time::Duration::from_secs(3601)).await;
        a.refresh(&mock, 2, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 1);
        assert!(a.market().is_some());
        budget.record_hourly_for_test(Bucket::Data, 1500);
        handle.with(|s| s.orders_due = true).await;
        a.refresh(&mock, 3, &[]).await;
        assert_eq!(count(&mock, "get_ge_orders"), 1);
        assert_eq!(skip(crate::live_log::take_captured()), 1);
    }
}

