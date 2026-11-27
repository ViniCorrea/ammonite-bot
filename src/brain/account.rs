// Estado de CONTA compartilhado entre personagens (slice 5, Task 2).
//
// Vários personagens da mesma conta dividem: o banco (ouro e itens), as ordens do GE, o book do
// GE lido pela API de dados (rate limit por IP), o teto diário de gasto (DAILY_SPEND_CAP) e a
// reserva de ouro (GOLD_RESERVE). Tudo isso vive aqui, num único `AccountState` atrás de um lock;
// o que é de cada personagem (skip-lists, pausa por recusas, entregas, cooldown de cancelamento)
// fica em `brain::economy::CharacterEconomy`.
//
// Segurança do lock: `AccountHandle::with` recebe uma closure SÍNCRONA. O guard nunca sai daqui,
// então é impossível segurar o lock através de um `.await` (uma leitura HTTP lenta de um
// personagem não trava o tick de outro). Leituras do mercado acontecem FORA do lock: quem acha o
// refresh vencido marca `refreshing`, lê, e só a troca do snapshot volta a pegar o lock.
//
// Relógio da conta (cadência do refresh e idade do snapshot): cada personagem conta os próprios
// ticks. O "tick da conta" é a marca d'água dos ticks dos personagens, cada um deslocado para
// começar no tick da conta do momento em que entrou (ou reiniciou). Com 1 personagem é
// exatamente o tick dele (deslocamento 0) — a cadência da slice 4 fica idêntica; com N
// personagens o relógio anda no ritmo do mais rápido, ou seja, ~1 refresh a cada
// MARKET_REFRESH_TICKS ações de UM personagem (mesmo ritmo de parede da slice 4), não N vezes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};

use crate::world::market::{may_spend, Market};
use crate::world::models::{GeHistoryEntry, GeOrder, NpcItem};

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

    /// Devolve `amount` reservado no dia `day` — só se ainda for o mesmo dia (reserva de ontem
    /// já saiu do teto quando o dia virou; descontar do dia novo liberaria teto extra).
    fn refund(&mut self, day: Option<NaiveDate>, amount: i32) {
        if day.is_some() && self.day == day {
            self.spent = (self.spent - amount.max(0)).max(0);
        }
    }

    fn day(&self) -> Option<NaiveDate> { self.day }

    fn roll(&mut self, now: DateTime<Utc>) {
        let d = now.date_naive();
        if self.day.is_none_or(|day| d > day) {
            self.day = Some(d);
            self.spent = 0;
        }
    }
}

/// Reserva de gasto em voo: o custo planejado JÁ está no teto do dia (`try_reserve_spend`) e o
/// valor está "prometido" (sai da riqueza que os outros personagens veem). Não é Clone: cada
/// reserva termina exatamente uma vez, em `settle` (deu certo / pode ter cobrado) ou `release`
/// (comprovadamente não cobrou).
#[derive(Debug, PartialEq, Eq)]
pub struct SpendToken {
    id: u64,
    pub cost: i32,
    day: Option<NaiveDate>,
}

#[derive(Debug)]
struct InFlight {
    id: u64,
    owner: String,
    cost: i32,
    day: Option<NaiveDate>,
}

/// Quadro de pedidos entre personagens (Task 4). Só o lugar reservado por enquanto.
#[derive(Debug, Default)]
pub struct RequestBoard {}

// Mudança local nas ordens próprias (criada / cancelada) feita DURANTE um refresh em voo de
// outro personagem: reaplicada por cima da leitura (que pode ser anterior à mudança).
#[derive(Debug, Clone)]
pub(crate) enum OwnEvent {
    Added(GeOrder),
    Removed(String),
}

/// Direito exclusivo de ler o mercado agora. Enquanto existir, `refreshing()` é true e os outros
/// personagens pulam o refresh. Soltar (fim normal, erro, pânico ou future cancelado) limpa a
/// flag no Drop — sem lock, então funciona até no unwind.
#[derive(Debug)]
pub(crate) struct RefreshClaim(Arc<AtomicBool>);

impl Drop for RefreshClaim {
    fn drop(&mut self) { self.0.store(false, Ordering::Release); }
}

#[derive(Debug, Default)]
pub struct AccountState {
    // --- relógio da conta ---
    tick: usize,
    // personagem → (último tick dele visto, deslocamento para o tick da conta)
    char_ticks: HashMap<String, (usize, i64)>,
    // --- mercado (dados crus da última leitura OK + snapshot construído) ---
    pub(crate) orders: Vec<GeOrder>,
    pub(crate) npc_items: Option<Vec<NpcItem>>,
    pub(crate) history: HashMap<String, Vec<GeHistoryEntry>>,
    // PERF: Arc — cada personagem pega o snapshot do tick com um incremento de contador, sem
    // clonar o Market inteiro (só clona se tiver exclusões próprias de skip-list).
    pub(crate) market: Option<Arc<Market>>,
    // Sobe a cada snapshot novo: o personagem reconstrói a vista dele só quando muda.
    pub(crate) market_gen: u64,
    pub(crate) orders_read_at: Option<usize>,
    pub(crate) orders_due: bool,
    pub(crate) last_ok_read: Option<usize>,
    pub(crate) failing: bool,
    pub(crate) has_data: bool,
    refreshing: Arc<AtomicBool>,
    // --- ordens próprias (da CONTA) e quem criou cada uma ---
    pub(crate) own_orders: Vec<GeOrder>,
    own_seq: u64,
    own_events: Vec<(u64, OwnEvent)>,
    // id da ordem → nome do personagem que a criou neste processo. Só ele pode cancelá-la.
    pub(crate) created_orders: HashMap<String, String>,
    // --- banco (compartilhado: o saque de um muda o saldo que todos veem) ---
    pub(crate) bank_gold: i32,
    // A base é confiável? false no início e depois de um saque que falhou.
    pub(crate) bank_known: bool,
    pub(crate) bank_due: bool,
    // Sobe a cada escrita local do saldo: leitura HTTP que começou antes é descartada.
    bank_ver: u64,
    // --- gasto ---
    ledger: SpendLedger,
    in_flight: Vec<InFlight>,
    next_token: u64,
    // Maior preço unitário pago por código (nunca vender abaixo dele) e renda de vendas.
    pub(crate) bought_cost: Vec<(String, i32)>,
    pub(crate) sales_income: i32,
    // --- Task 4 ---
    #[allow(dead_code)] // preenchido na Task 4 (quadro de pedidos)
    pub(crate) requests: RequestBoard,
}

/// Handle do estado de conta: um por PROCESSO (criado em `main`, fora da closure reiniciável do
/// supervisor), clonado para cada personagem. Clone = incremento de contador.
#[derive(Debug, Clone, Default)]
pub struct AccountHandle(Arc<tokio::sync::Mutex<AccountState>>);

impl AccountHandle {
    pub fn new() -> AccountHandle { AccountHandle::default() }

    /// Roda `f` com o estado travado. A closure é síncrona: o lock é solto ao retornar e nunca
    /// atravessa um `.await`. Um pânico dentro de `f` solta o lock no unwind (o Mutex do tokio
    /// não envenena).
    pub async fn with<R>(&self, f: impl FnOnce(&mut AccountState) -> R) -> R {
        let mut g = self.0.lock().await;
        f(&mut g)
    }
}

impl AccountState {
    /// Tick da conta para o tick `char_tick` do personagem `who` (ver cabeçalho). Tick menor que
    /// o último visto = reinício: o personagem volta a contar a partir do tick da conta atual.
    pub(crate) fn observe_tick(&mut self, who: &str, char_tick: usize) -> usize {
        let now = self.tick as i64;
        let e = self.char_ticks.entry(who.to_string()).or_insert((char_tick, now - char_tick as i64));
        if char_tick < e.0 {
            *e = (char_tick, now - char_tick as i64);
        }
        e.0 = char_tick;
        let mapped = (char_tick as i64 + e.1).max(0) as usize;
        self.tick = self.tick.max(mapped);
        self.tick
    }

    /// Nova execução do personagem (início ou reinício pelo supervisor): o relógio dele é
    /// realinhado e reservas em voo da execução anterior saem da riqueza prometida. O custo
    /// delas FICA no teto do dia (pode ter sido cobrado — na dúvida, conta).
    pub(crate) fn register_run(&mut self, who: &str) -> i32 {
        self.char_ticks.remove(who);
        let stale: i32 = self.in_flight.iter().filter(|f| f.owner == who).map(|f| f.cost).sum();
        self.in_flight.retain(|f| f.owner != who);
        stale
    }

    /// O supervisor DESISTIU do personagem `who` (não volta nesta execução do processo): as
    /// reservas em voo dele fecham pelo custo planejado (já no teto: pode ter cobrado) e saem da
    /// riqueza prometida — senão ficariam como ouro "fantasma" travando os outros. Devolve o total.
    pub fn forget_character(&mut self, who: &str) -> i32 {
        self.char_ticks.remove(who);
        let lost: i32 = self.in_flight.iter().filter(|f| f.owner == who).map(|f| f.cost).sum();
        // O custo planejado já está no teto (lançado na reserva): fechar = só largar a promessa.
        self.in_flight.retain(|f| f.owner != who);
        lost
    }

    pub fn refreshing(&self) -> bool { self.refreshing.load(Ordering::Acquire) }

    /// Pega o direito de ler o mercado, se ninguém estiver lendo.
    pub(crate) fn try_claim_refresh(&mut self) -> Option<RefreshClaim> {
        self.refreshing.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        Some(RefreshClaim(self.refreshing.clone()))
    }

    // --- banco ---

    /// Saldo do banco que conta na riqueza: só se confiável (nunca lido / incerto → 0).
    pub(crate) fn bank_for_wealth(&self) -> i32 { if self.bank_known { self.bank_gold } else { 0 } }

    pub(crate) fn bank_ver(&self) -> u64 { self.bank_ver }

    /// Saldo informado pela resposta de um saque/depósito do PRÓPRIO bot: base nova (não é renda).
    pub(crate) fn set_bank_from_response(&mut self, gold: i32) {
        self.bank_gold = gold.max(0);
        self.bank_known = true;
        self.bank_ver += 1;
    }

    /// Saque falhou: saldo incerto até a próxima leitura OK.
    pub(crate) fn bank_uncertain(&mut self) {
        self.bank_known = false;
        self.bank_due = true;
        self.bank_ver += 1;
    }

    /// Leitura de GET /my/bank que começou na versão `ver`. Se houve escrita local depois
    /// (saque de outro personagem), a leitura é velha: descartada (devolve false). Subiu sem
    /// ação do bot → venda creditada (Some(renda)).
    pub(crate) fn observe_bank_read(&mut self, gold: i32, ver: u64) -> (bool, Option<i32>) {
        if ver != self.bank_ver {
            return (false, None);
        }
        let mut income = None;
        if self.bank_known && gold > self.bank_gold {
            let x = gold - self.bank_gold;
            self.sales_income += x;
            income = Some(x);
        }
        self.bank_gold = gold.max(0);
        self.bank_known = true;
        self.bank_due = false;
        (true, income)
    }

    // --- ordens próprias ---

    pub(crate) fn own_seq(&self) -> u64 { self.own_seq }

    pub(crate) fn add_own_order(&mut self, order: GeOrder, creator: &str) {
        self.created_orders.insert(order.id.clone(), creator.to_string());
        self.own_seq += 1;
        self.own_events.push((self.own_seq, OwnEvent::Added(order.clone())));
        self.own_orders.push(order);
    }

    pub(crate) fn remove_own_order(&mut self, id: &str) {
        self.own_seq += 1;
        self.own_events.push((self.own_seq, OwnEvent::Removed(id.to_string())));
        self.own_orders.retain(|o| o.id != id);
        self.created_orders.remove(id);
    }

    /// Ordens próprias lidas da API num refresh que começou em `seq`: substitui a lista e
    /// reaplica as mudanças locais feitas depois (a leitura pode não refleti-las).
    pub(crate) fn apply_own_read(&mut self, mine: Vec<GeOrder>, seq: u64) {
        self.own_orders = mine;
        for (s, ev) in &self.own_events {
            if *s <= seq { continue; }
            match ev {
                OwnEvent::Added(o) => if !self.own_orders.iter().any(|x| x.id == o.id) { self.own_orders.push(o.clone()) },
                OwnEvent::Removed(id) => self.own_orders.retain(|x| &x.id != id),
            }
        }
        self.own_events.retain(|(s, _)| *s > seq);
        // Ordem que sumiu da conta (vendida, expirada, cancelada) sai do registro de criadas.
        let own = &self.own_orders;
        self.created_orders.retain(|id, _| own.iter().any(|o| &o.id == id));
    }

    /// Ids das ordens criadas por `who` (as únicas que ele pode cancelar).
    pub(crate) fn created_by(&self, who: &str) -> std::collections::HashSet<String> {
        self.created_orders.iter().filter(|(_, c)| c.as_str() == who).map(|(id, _)| id.clone()).collect()
    }

    // --- gasto ---

    pub(crate) fn spent(&mut self, now: DateTime<Utc>) -> i32 {
        self.roll_day(now);
        self.ledger.spent(now)
    }

    // Dia virou: reserva de um dia anterior ainda em voo é fantasma (nenhuma compra dura um dia)
    // — sai da riqueza prometida. O custo dela ficou no teto daquele dia.
    fn roll_day(&mut self, now: DateTime<Utc>) {
        self.ledger.spent(now);
        let today = self.ledger.day();
        self.in_flight.retain(|f| f.day == today);
    }

    /// Contabiliza um gasto sem reserva (queda de ouro observada, compra sem token).
    pub(crate) fn book_spend(&mut self, now: DateTime<Utc>, cost: i32) { self.ledger.add(now, cost) }

    /// Ouro prometido por reservas em voo de OUTROS personagens.
    pub(crate) fn in_flight_except(&self, who: &str) -> i32 {
        self.in_flight.iter().filter(|f| f.owner != who).map(|f| f.cost).sum()
    }

    /// Reserva atômica: checa `may_spend` contra o teto COMPARTILHADO e a riqueza (mão deste
    /// personagem + banco confiável − o prometido por reservas em voo dos outros) e, se pode,
    /// JÁ lança o custo planejado no teto do dia. Dois personagens no mesmo instante nunca
    /// passam juntos do teto nem da reserva: o segundo vê o custo do primeiro.
    pub fn try_reserve_spend(&mut self, who: &str, now: DateTime<Utc>, hand_gold: i32, unit_price: i32, qty: i32) -> Option<SpendToken> {
        self.roll_day(now);
        let wealth = hand_gold.saturating_add(self.bank_for_wealth()).saturating_sub(self.in_flight_except(who));
        if !may_spend(wealth, unit_price, qty, self.ledger.spent(now)) {
            return None;
        }
        // may_spend já garantiu que o produto não estoura.
        let cost = unit_price * qty;
        self.ledger.add(now, cost);
        self.next_token += 1;
        let id = self.next_token;
        let day = self.ledger.day();
        self.in_flight.push(InFlight { id, owner: who.to_string(), cost, day });
        Some(SpendToken { id, cost, day })
    }

    /// Reserva terminou com o passo cobrado (ou possivelmente cobrado): o teto fica com o MAIOR
    /// entre o planejado (já lançado) e o real.
    pub fn settle(&mut self, token: SpendToken, now: DateTime<Utc>, actual_cost: i32) {
        self.in_flight.retain(|f| f.id != token.id);
        // O planejado já está lançado; só a diferença para cima entra (nunca desconta).
        self.ledger.add(now, actual_cost.saturating_sub(token.cost));
    }

    /// Reserva terminou SEM cobrança comprovada (passo recusado e o ouro não caiu): devolve.
    pub fn release(&mut self, token: SpendToken) {
        self.in_flight.retain(|f| f.id != token.id);
        self.ledger.refund(token.day, token.cost);
    }

    /// Passo falhou mas o ouro caiu `drop` (> 0): a queda observada é o que foi cobrado — o teto
    /// fica com exatamente ela (semântica de `book_failed_market_step` da slice 4).
    pub(crate) fn settle_observed(&mut self, token: SpendToken, now: DateTime<Utc>, drop: i32) {
        self.release(token);
        self.ledger.add(now, drop);
    }

    #[cfg(test)]
    pub(crate) fn in_flight_total(&self) -> i32 { self.in_flight.iter().map(|f| f.cost).sum() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use crate::world::market::{DAILY_SPEND_CAP, GOLD_RESERVE};

    fn now() -> DateTime<Utc> { Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap() }

    #[test]
    fn account_tick_with_one_character_is_its_own_tick() {
        let mut a = AccountState::default();
        for t in 0..50 { assert_eq!(a.observe_tick("solo", t), t); }
        // Reinício (tick volta a 0): o relógio da conta continua de onde estava.
        a.register_run("solo");
        assert_eq!(a.observe_tick("solo", 0), 49);
        assert_eq!(a.observe_tick("solo", 3), 52);
    }

    #[test]
    fn account_tick_follows_fastest_character_not_the_sum() {
        let mut a = AccountState::default();
        for t in 0..20 {
            a.observe_tick("a", t);
            a.observe_tick("b", t);
            a.observe_tick("c", t);
        }
        assert_eq!(a.tick, 19, "3 personagens em passo: o relógio anda como 1");
        // Personagem que entra tarde começa no tick atual da conta.
        assert_eq!(a.observe_tick("late", 0), 19);
        assert_eq!(a.observe_tick("late", 5), 24);
    }

    #[tokio::test]
    async fn two_characters_cannot_jointly_exceed_daily_cap() {
        // 5 compras de 60 ao mesmo tempo, cada uma: reserva → (cede: HTTP da compra) → settle.
        // Teto 200: só 3 cabem (180); a 4ª passaria de 200.
        let h = AccountHandle::new();
        let buy = |who: &'static str| {
            let h = h.clone();
            async move {
                let tok = h.with(|a| a.try_reserve_spend(who, now(), 100_000, 60, 1)).await;
                tokio::task::yield_now().await; // a compra "em voo"
                match tok {
                    Some(t) => { h.with(|a| a.settle(t, now(), 60)).await; true }
                    None => false,
                }
            }
        };
        let r = tokio::join!(buy("a"), buy("b"), buy("c"), buy("d"), buy("e"));
        let ok = [r.0, r.1, r.2, r.3, r.4].iter().filter(|x| **x).count();
        let spent = h.with(|a| a.spent(now())).await;
        assert_eq!(ok, 3, "só 3 de 60 cabem no teto de {DAILY_SPEND_CAP}");
        assert_eq!(spent, 180);
        assert!(spent <= DAILY_SPEND_CAP);
        assert_eq!(h.with(|a| a.in_flight_total()).await, 0);
    }

    #[tokio::test]
    async fn two_characters_cannot_jointly_breach_reserve() {
        // Banco compartilhado 600, mão 0 nos dois: cada um quer gastar 150 (cabe no teto). Visto
        // sozinho, 600 − 150 = 450 ≥ 300 para os dois; juntos o 2º veria 600 − 150 (prometido) −
        // 150 = 300... e um 3º não. Aqui: 3 personagens de 150 → só 2 passam (600 − 300 = 300).
        let h = AccountHandle::new();
        h.with(|a| a.set_bank_from_response(600)).await;
        let buy = |who: &'static str| {
            let h = h.clone();
            async move {
                let tok = h.with(|a| a.try_reserve_spend(who, now(), 0, 50, 3)).await;
                tokio::task::yield_now().await;
                tok
            }
        };
        let (a, b, c) = tokio::join!(buy("a"), buy("b"), buy("c"));
        let granted = [a.is_some(), b.is_some(), c.is_some()].iter().filter(|x| **x).count();
        assert_eq!(granted, 1, "teto 200: só 1 de 150 cabe");
        // Agora a reserva (bem dentro do teto): banco 420, 3 personagens de 60 cada.
        // a: 420 − 60 = 360; b: 420 − 60 (prometido) − 60 = 300; c: 420 − 120 − 60 = 240 < 300.
        let h = AccountHandle::new();
        h.with(|a| a.set_bank_from_response(420)).await;
        let buy = |who: &'static str| {
            let h = h.clone();
            async move {
                let tok = h.with(|a| a.try_reserve_spend(who, now(), 0, 60, 1)).await;
                tokio::task::yield_now().await;
                tok
            }
        };
        let (a, b, c) = tokio::join!(buy("a"), buy("b"), buy("c"));
        let tokens: Vec<SpendToken> = [a, b, c].into_iter().flatten().collect();
        assert_eq!(tokens.len(), 2, "a reserva de {GOLD_RESERVE} vale sobre o banco compartilhado menos o prometido");
        assert!(h.with(|a| a.spent(now())).await <= DAILY_SPEND_CAP);
        // O L1 de outro personagem também vê o prometido.
        assert_eq!(h.with(|a| a.in_flight_except("d")).await, 120);
    }

    #[tokio::test]
    async fn token_release_on_refused_step_refunds_ledger() {
        let h = AccountHandle::new();
        let t = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 4, 10)).await.unwrap();
        assert_eq!(h.with(|a| a.spent(now())).await, 40, "reserva já conta no teto");
        assert_eq!(h.with(|a| a.in_flight_except("b")).await, 40);
        h.with(|a| a.release(t)).await;
        assert_eq!(h.with(|a| a.spent(now())).await, 0);
        assert_eq!(h.with(|a| a.in_flight_total()).await, 0);
    }

    #[tokio::test]
    async fn token_not_released_when_gold_may_have_been_charged() {
        let h = AccountHandle::new();
        // Sucesso com custo real maior que o planejado: conta o real.
        let t = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 4, 10)).await.unwrap();
        h.with(|a| a.settle(t, now(), 44)).await;
        assert_eq!(h.with(|a| a.spent(now())).await, 44);
        // Falha com o ouro caindo 30: a queda observada fica no teto (não volta a 44 − 40).
        let t = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 4, 10)).await.unwrap();
        h.with(|a| a.settle_observed(t, now(), 30)).await;
        assert_eq!(h.with(|a| a.spent(now())).await, 74);
        // Não deu para verificar (releitura falhou): settle pelo planejado — continua contando.
        let t = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 2, 10)).await.unwrap();
        let cost = t.cost;
        h.with(|a| a.settle(t, now(), cost)).await;
        assert_eq!(h.with(|a| a.spent(now())).await, 94);
        assert_eq!(h.with(|a| a.in_flight_total()).await, 0);
    }

    #[tokio::test]
    async fn reservation_from_yesterday_never_refunds_today() {
        let h = AccountHandle::new();
        let t = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 4, 10)).await.unwrap();
        let tomorrow = now() + chrono::Duration::days(1);
        h.with(|a| a.book_spend(tomorrow, 15)).await;
        h.with(|a| a.release(t)).await;
        assert_eq!(h.with(|a| a.spent(tomorrow)).await, 15, "a devolução de ontem não libera teto hoje");
    }

    #[tokio::test]
    async fn restart_drops_stale_in_flight_but_keeps_it_in_the_cap() {
        let h = AccountHandle::new();
        let _lost = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 4, 10)).await.unwrap();
        assert_eq!(h.with(|a| a.register_run("a")).await, 40);
        assert_eq!(h.with(|a| a.in_flight_total()).await, 0);
        assert_eq!(h.with(|a| a.spent(now())).await, 40, "pode ter cobrado: continua no teto");
    }

    #[tokio::test]
    async fn refresh_claim_is_exclusive_and_released_on_drop_error_and_panic() {
        let h = AccountHandle::new();
        let c1 = h.with(|a| a.try_claim_refresh()).await;
        assert!(c1.is_some());
        assert!(h.with(|a| a.refreshing()).await);
        assert!(h.with(|a| a.try_claim_refresh()).await.is_none(), "outro personagem pula");
        drop(c1);
        assert!(!h.with(|a| a.refreshing()).await);
        // Pânico com o claim vivo (unwind roda o Drop).
        let c = h.with(|a| a.try_claim_refresh()).await.unwrap();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || { let _c = c; panic!("leitura explodiu") }));
        assert!(r.is_err());
        assert!(!h.with(|a| a.refreshing()).await);
        // Task que entra em pânico segurando o claim.
        let c = h.with(|a| a.try_claim_refresh()).await.unwrap();
        let j = tokio::spawn(async move { let _c = c; tokio::task::yield_now().await; panic!("x") }).await;
        assert!(j.is_err());
        assert!(!h.with(|a| a.refreshing()).await);
    }

    #[tokio::test]
    async fn stale_bank_read_never_overwrites_newer_withdraw_response() {
        let h = AccountHandle::new();
        h.with(|a| a.set_bank_from_response(1_000)).await;
        // A começa a ler o banco (versão v)...
        let v = h.with(|a| a.bank_ver()).await;
        // ...B saca 300 no meio: resposta diz 700.
        h.with(|a| a.set_bank_from_response(700)).await;
        // A leitura de A (feita antes do saque) chega com 1000: descartada, sem renda inventada.
        let (applied, income) = h.with(|a| a.observe_bank_read(1_000, v)).await;
        assert!(!applied);
        assert_eq!(income, None);
        assert_eq!(h.with(|a| (a.bank_gold, a.sales_income)).await, (700, 0));
    }

    #[tokio::test]
    async fn cancel_rights_follow_the_creator() {
        let h = AccountHandle::new();
        let o = |id: &str| GeOrder { id: id.into(), type_: "sell".into(), account: Some("acc".into()), code: "x".into(),
            quantity: 1, price: 1, created_at: String::new() };
        h.with(|a| { a.add_own_order(o("a1"), "a"); a.add_own_order(o("b1"), "b"); }).await;
        let (ca, cb) = h.with(|a| (a.created_by("a"), a.created_by("b"))).await;
        assert!(ca.contains("a1") && !ca.contains("b1"));
        assert!(cb.contains("b1") && !cb.contains("a1"));
    }

    #[test]
    fn own_read_replays_changes_made_during_the_read() {
        let mut a = AccountState::default();
        let o = |id: &str| GeOrder { id: id.into(), type_: "sell".into(), account: Some("acc".into()), code: "x".into(),
            quantity: 1, price: 1, created_at: String::new() };
        a.add_own_order(o("old"), "a");
        let seq = a.own_seq();
        // Durante a leitura: criou "new", cancelou "old". A leitura (anterior) só tem "old".
        a.add_own_order(o("new"), "a");
        a.remove_own_order("old");
        a.apply_own_read(vec![o("old")], seq);
        let ids: Vec<&str> = a.own_orders.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, vec!["new"]);
    }

    #[tokio::test]
    async fn forget_character_settles_outstanding_tokens_at_planned_cost() {
        let h = AccountHandle::new();
        let _lost = h.with(|a| a.try_reserve_spend("a", now(), 1_000, 4, 10)).await.unwrap();
        assert_eq!(h.with(|a| a.in_flight_except("b")).await, 40);
        assert_eq!(h.with(|a| a.forget_character("a")).await, 40);
        assert_eq!(h.with(|a| a.in_flight_except("b")).await, 0, "sem ouro fantasma para os outros");
        assert_eq!(h.with(|a| a.spent(now())).await, 40, "custo planejado fica no teto");
        assert_eq!(h.with(|a| a.forget_character("a")).await, 0);
    }

    #[test]
    fn in_flight_from_a_previous_utc_day_is_dropped_at_rollover() {
        let mut a = AccountState::default();
        let _lost = a.try_reserve_spend("a", now(), 1_000, 4, 10).unwrap();
        assert_eq!(a.in_flight_except("b"), 40);
        let tomorrow = now() + chrono::Duration::days(1);
        assert_eq!(a.spent(tomorrow), 0);
        assert_eq!(a.in_flight_except("b"), 0, "nenhuma compra fica em voo por um dia: é fantasma");
    }

    #[test]
    fn created_orders_pruned_when_order_leaves_the_account() {
        let mut a = AccountState::default();
        let o = |id: &str| GeOrder { id: id.into(), type_: "sell".into(), account: Some("acc".into()), code: "x".into(),
            quantity: 1, price: 1, created_at: String::new() };
        a.add_own_order(o("a1"), "a");
        a.add_own_order(o("a2"), "a");
        a.add_own_order(o("a3"), "a");
        // Leitura OK sem a2 (vendida/expirada): sai do registro de criadas.
        let seq = a.own_seq();
        a.apply_own_read(vec![o("a1"), o("a3")], seq);
        assert_eq!(a.created_orders.len(), 2);
        assert!(!a.created_orders.contains_key("a2"));
        // Cancelada: sai também.
        a.remove_own_order("a1");
        assert_eq!(a.created_orders.keys().collect::<Vec<_>>(), vec!["a3"]);
    }
}

