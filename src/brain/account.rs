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

use crate::models::Skills;
use crate::world::market::{may_spend, Market};
use crate::planner::rank::{Choice, Goal, Ranked};
use crate::world::models::{AccountAchievement, Achievement, GeHistoryEntry, GeOrder, NpcItem};
use crate::telemetry::Telemetry;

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

// ---------------------------------------------------------------------------------------------
// Quadro de pedidos entre personagens (slice 5, Task 4).
//
// Por quê: skills de craft são POR personagem. Quem tem a meta de gear (lutador/generalista) muitas
// vezes não tem a skill de craft de um nó da cadeia; um especialista (crafter/miner/woodcutter)
// pode fabricar esse nó e deixá-lo no banco COMPARTILHADO, onde o resolvedor do solicitante já o
// enxerga como estoque (Need::Withdraw). O quadro coordena isso sem nenhuma troca direta:
//   solicitante posta (item, qty) → UM produtor reivindica (claim) → produz → deposita no banco →
//   `mark_ready`/`deliver` reserva o item para o solicitante → o solicitante saca → `complete`.
//
// Unidade de tempo ("tick"): o TICK DA CONTA (`AccountState::observe_tick`, a marca d'água dos
// ticks dos personagens). Com N personagens em passo ele anda como UM personagem (~1 ação), então
// REQUEST_TTL = 200 ≈ 200 ações de um personagem, independente de quantos jogam. Com 1 personagem é
// exatamente o tick dele. `u64` só para não misturar com o `usize` dos ticks de personagem.
//
// Anti-loop / limites (spec: anti-goals de ping-pong e crescimento sem limite):
//   - dedupe por (item, solicitante): repostar devolve o MESMO id, não estende nada;
//   - teto por solicitante (MAX_OPEN_REQUESTS_PER_REQUESTER) e global (MAX_REQUESTS_GLOBAL);
//   - reserva NA ENTREGA: cada unidade que o produtor deposita já fica reservada para o solicitante
//     (Claimed: `delivered`; Ready: tudo) — ninguém mais a vê, nem o próprio produtor;
//   - Open expira em REQUEST_TTL desde o post; Ready expira em REQUEST_TTL desde que ficou pronto
//     (a reserva é largada e o item vira estoque comum); Claimed sem progresso por CLAIM_TTL volta a
//     Open (claim velho); expirar sem ficar pronto põe o item em cooldown de repostagem
//     (REPOST_COOLDOWN_TICKS) para AQUELE solicitante — a meta cai no comportamento antigo (treino);
//   - um produtor segura no máximo UM claim (nunca trabalha dois pedidos ao mesmo tempo);
//   - só o SAQUE do próprio solicitante consome a reserva (`on_withdrawn`).
// ---------------------------------------------------------------------------------------------

pub type RequestId = u64;

/// Slots do banco de uma conta sem expansões (a API: 50; cada expansão +20, custa ouro). Só para o log.
pub const BANK_BASE_SLOTS: usize = 50;
/// Intervalo mínimo entre linhas "banco cheio" da conta.
pub const BANK_FULL_LOG_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

/// Vida de um pedido Open (desde o post) e de um Ready (desde que ficou pronto), em ticks da conta.
pub const REQUEST_TTL: u64 = 200;
/// Claim sem progresso (nenhum passo do produtor) por isto → volta a Open para outro produtor.
pub const CLAIM_TTL: u64 = 150;
/// Pedido que expirou sem ficar pronto (ou recusado por teto): o mesmo solicitante só reposta o
/// mesmo item depois disto.
pub const REPOST_COOLDOWN_TICKS: u64 = 200;
/// Pedidos ativos (Open/Claimed/Ready) por solicitante.
pub const MAX_OPEN_REQUESTS_PER_REQUESTER: usize = 3;
/// Pedidos ativos no quadro inteiro (5 personagens × 3 = 15; 30 dá folga e ainda é pequeno).
pub const MAX_REQUESTS_GLOBAL: usize = 30;
/// Quantidade máxima por pedido (um saque/craft razoável; protege contra qty absurda).
pub const MAX_REQUEST_QTY: i32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestState {
    Open,
    Claimed { by: String },
    // Produto no banco, reservado para o solicitante (a reserva = qty restante deste pedido).
    Ready,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: RequestId,
    pub item: String,
    // Quantidade ainda pedida (no Ready: ainda reservada; o saque do solicitante desconta).
    pub qty: i32,
    pub requester: String,
    pub posted_tick: u64,
    pub state: RequestState,
    // Última mudança de estado / progresso do produtor (base do CLAIM_TTL e do TTL do Ready).
    pub touched_tick: u64,
    // Unidades já depositadas pelo produtor (Claimed): chega a `qty` → Ready.
    pub delivered: i32,
    // O solicitante tem papel Fighter (review final, I4): o produtor atende acima da própria meta de
    // conquista (utility::FULFILL_FIGHTER_SCORE) — gear do lutador destrava luta para a conta toda.
    pub for_fighter: bool,
}

impl Request {
    pub fn is_open(&self) -> bool { self.state == RequestState::Open }
    pub fn is_ready(&self) -> bool { self.state == RequestState::Ready }
    pub fn claimed_by(&self) -> Option<&str> {
        match &self.state { RequestState::Claimed { by } => Some(by.as_str()), _ => None }
    }
    /// Unidades reservadas para o solicitante: Ready → tudo o que resta; Claimed → o que o
    /// produtor JÁ depositou (reserva na entrega: unidade parcial no banco nunca fica solta — nem o
    /// próprio produtor a vê, senão a sacaria de volta e a contaria duas vezes); Open → 0.
    pub fn reserved_qty(&self) -> i32 {
        match self.state {
            RequestState::Ready => self.qty.max(0),
            RequestState::Claimed { .. } => self.delivered.clamp(0, self.qty.max(0)),
            RequestState::Open => 0,
        }
    }
}

/// O que aconteceu num `expire` (para log).
#[derive(Debug, Clone, PartialEq)]
pub enum BoardEvent {
    // Pedido Open/Ready saiu do quadro por TTL (Ready: a reserva foi largada).
    Expired { id: RequestId, item: String, requester: String, was_ready: bool },
    // Claim velho (sem progresso) largado: o pedido voltou a Open.
    ClaimReleased { id: RequestId, item: String, by: String },
}

/// Vista do quadro para UM personagem num tick (cópia: a L1 lê sem o lock).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardView {
    // OUTROS personagens produtores registrados (papel que produz) com as skills atuais.
    pub producers: Vec<(String, Skills)>,
    // Meus pedidos ativos (qualquer estado).
    pub mine: Vec<Request>,
    // Itens que eu não posso repostar agora (cooldown).
    pub cooldown: Vec<String>,
    // Pedidos Open de OUTROS (candidatos para eu produzir).
    pub open: Vec<Request>,
    // O pedido que eu seguro como produtor (ou o que escolhi tentativamente neste tick).
    pub claim: Option<Request>,
    // Códigos com alguma reserva (qualquer solicitante): nunca vendidos.
    pub reserved_codes: Vec<String>,
    // (item, produtor) que desistiram do item (skip de sessão ou janela ainda valendo): o solicitante
    // não espera por um produtor que não vai pegar o pedido.
    pub skipped: Vec<(String, String)>,
    // LOCAL (o live_loop preenche, o quadro nunca): o depósito do produto foi recusado por banco
    // cheio (462) há pouco — o passo de depósito do pedido fica suspenso pela janela.
    pub deposit_blocked: bool,
}

impl BoardView {
    pub fn mine_for(&self, item: &str) -> Option<&Request> { self.mine.iter().find(|r| r.item == item) }
    pub fn in_cooldown(&self, item: &str) -> bool { self.cooldown.iter().any(|c| c == item) }
}

#[derive(Debug, Default)]
pub struct RequestBoard {
    requests: Vec<Request>,
    next_id: RequestId,
    // (solicitante, item, até o tick): repostagem bloqueada.
    cooldowns: Vec<(String, String, u64)>,
    // Personagens produtores registrados (nome, skills do último tick).
    producers: Vec<(String, Skills)>,
    // (item, produtor, até o tick; None = sessão): o produtor pôs o item no skip dele.
    skipped: Vec<(String, String, Option<u64>)>,
}

impl RequestBoard {
    fn active_by(&self, requester: &str) -> usize { self.requests.iter().filter(|r| r.requester == requester).count() }

    fn set_cooldown(&mut self, requester: &str, item: &str, now: u64) {
        let until = now + REPOST_COOLDOWN_TICKS;
        match self.cooldowns.iter_mut().find(|(r, i, _)| r == requester && i == item) {
            Some(e) => e.2 = e.2.max(until),
            None => self.cooldowns.push((requester.to_string(), item.to_string(), until)),
        }
    }

    pub fn in_cooldown(&self, requester: &str, item: &str, now: u64) -> bool {
        self.cooldowns.iter().any(|(r, i, until)| r == requester && i == item && now < *until)
    }

    /// Posta (item, qty) para `requester`. Já existe pedido ativo do mesmo (item, solicitante) →
    /// devolve o MESMO id (não estende qty nem TTL). Em cooldown → None. Teto por solicitante ou
    /// global → None e o item entra em cooldown (a meta volta ao comportamento antigo).
    pub fn post(&mut self, item: &str, qty: i32, requester: &str, now: u64) -> Option<RequestId> {
        self.post_for(item, qty, requester, false, now)
    }

    /// `post` registrando se o solicitante é Fighter (`for_fighter`; só vale na criação — repostar
    /// devolve o pedido existente como está).
    pub fn post_for(&mut self, item: &str, qty: i32, requester: &str, for_fighter: bool, now: u64) -> Option<RequestId> {
        if let Some(r) = self.requests.iter().find(|r| r.item == item && r.requester == requester) {
            return Some(r.id);
        }
        if qty <= 0 || item.is_empty() || self.in_cooldown(requester, item, now) { return None; }
        if self.active_by(requester) >= MAX_OPEN_REQUESTS_PER_REQUESTER || self.requests.len() >= MAX_REQUESTS_GLOBAL {
            self.set_cooldown(requester, item, now);
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.requests.push(Request {
            id, item: item.to_string(), qty: qty.min(MAX_REQUEST_QTY), requester: requester.to_string(),
            posted_tick: now, state: RequestState::Open, touched_tick: now, delivered: 0, for_fighter,
        });
        Some(id)
    }

    /// `producer` reivindica `id`: só se Open, de OUTRO solicitante, e o produtor não segura
    /// nenhum outro claim. Um pedido tem no máximo um produtor.
    pub fn claim(&mut self, id: RequestId, producer: &str, now: u64) -> bool {
        if self.claim_of(producer).is_some() { return false; }
        let Some(r) = self.requests.iter_mut().find(|r| r.id == id) else { return false };
        if !r.is_open() || r.requester == producer { return false; }
        r.state = RequestState::Claimed { by: producer.to_string() };
        r.touched_tick = now;
        r.delivered = 0;
        true
    }

    /// Progresso do produtor (um passo dado): renova o CLAIM_TTL.
    pub fn touch(&mut self, id: RequestId, producer: &str, now: u64) {
        if let Some(r) = self.requests.iter_mut().find(|r| r.id == id && r.claimed_by() == Some(producer)) {
            r.touched_tick = now;
        }
    }

    /// O produtor depositou `qty` unidades do item no banco. Completou → Ready (reserva). Devolve
    /// true se o pedido ficou pronto agora.
    pub fn deliver(&mut self, id: RequestId, producer: &str, qty: i32, now: u64) -> bool {
        let Some(r) = self.requests.iter_mut().find(|r| r.id == id && r.claimed_by() == Some(producer)) else { return false };
        // Nunca passa do pedido: a sobra depositada é estoque comum (não reservado).
        r.delivered = (r.delivered + qty.max(0)).min(r.qty);
        r.touched_tick = now;
        if r.delivered >= r.qty {
            r.state = RequestState::Ready;
            return true;
        }
        false
    }

    /// Produto inteiro no banco: Ready e `qty` reservado para o solicitante.
    pub fn mark_ready(&mut self, id: RequestId, now: u64) {
        if let Some(r) = self.requests.iter_mut().find(|r| r.id == id && !r.is_ready()) {
            r.state = RequestState::Ready;
            r.delivered = r.qty;
            r.touched_tick = now;
        }
    }

    /// Larga o claim (orçamento estourado, falha, desistência): volta a Open.
    pub fn release(&mut self, id: RequestId) {
        if let Some(r) = self.requests.iter_mut().find(|r| r.id == id && r.claimed_by().is_some()) {
            r.state = RequestState::Open;
            r.delivered = 0;
        }
    }

    /// Remove o pedido (o solicitante sacou tudo, ou não o quer mais).
    pub fn complete(&mut self, id: RequestId) { self.requests.retain(|r| r.id != id); }

    /// Cancela os pedidos OPEN de `requester` cujo item não é `keep` (a meta mudou). Claimed/Ready
    /// ficam (não desperdiça o trabalho de um produtor; o Ready expira sozinho).
    pub fn cancel_open_except(&mut self, requester: &str, keep: Option<&str>) -> Vec<Request> {
        let (gone, stay): (Vec<Request>, Vec<Request>) = std::mem::take(&mut self.requests).into_iter()
            .partition(|r| r.requester == requester && r.is_open() && Some(r.item.as_str()) != keep);
        self.requests = stay;
        gone
    }

    /// TTLs (ver cabeçalho). Devolve o que mudou para o log.
    pub fn expire(&mut self, now: u64) -> Vec<BoardEvent> {
        let mut events = Vec::new();
        let mut cooldown: Vec<(String, String)> = Vec::new();
        for r in self.requests.iter_mut() {
            if let RequestState::Claimed { by } = &r.state
                && now >= r.touched_tick + CLAIM_TTL
            {
                events.push(BoardEvent::ClaimReleased { id: r.id, item: r.item.clone(), by: by.clone() });
                r.state = RequestState::Open;
                r.delivered = 0;
            }
        }
        self.requests.retain(|r| {
            let dead = match r.state {
                RequestState::Open => now >= r.posted_tick + REQUEST_TTL,
                RequestState::Ready => now >= r.touched_tick + REQUEST_TTL,
                RequestState::Claimed { .. } => false,
            };
            if dead {
                events.push(BoardEvent::Expired { id: r.id, item: r.item.clone(), requester: r.requester.clone(), was_ready: r.is_ready() });
                cooldown.push((r.requester.clone(), r.item.clone()));
            }
            !dead
        });
        for (req, item) in cooldown { self.set_cooldown(&req, &item, now); }
        self.cooldowns.retain(|(_, _, until)| now < *until);
        events
    }

    /// Saque bem-sucedido de `who` trouxe `qty` unidades de `item` ao inventário: desconta da
    /// reserva dos pedidos Ready DELE (só o solicitante consome a própria reserva); zerou →
    /// completo. Devolve os ids completados.
    pub fn on_withdrawn(&mut self, who: &str, item: &str, qty: i32) -> Vec<RequestId> {
        let mut left = qty.max(0);
        let mut done = Vec::new();
        // Ready primeiro (o que está todo no banco), depois as entregas parciais de um Claimed: o
        // saque do solicitante desconta da reserva E do pedido (a reserva nunca passa do estoque).
        let ready_first = |r: &Request| if r.is_ready() { 0 } else { 1 };
        let mut idx: Vec<usize> = (0..self.requests.len())
            .filter(|i| { let r = &self.requests[*i]; r.requester == who && r.item == item && r.reserved_qty() > 0 })
            .collect();
        idx.sort_by_key(|i| (ready_first(&self.requests[*i]), self.requests[*i].id));
        for i in idx {
            if left <= 0 { break; }
            let r = &mut self.requests[i];
            let take = left.min(r.reserved_qty());
            r.qty -= take;
            if !r.is_ready() { r.delivered -= take; }
            left -= take;
            if r.qty <= 0 { done.push(r.id); }
        }
        self.requests.retain(|r| !done.contains(&r.id));
        done
    }

    /// Pedidos Open de outros solicitantes que `producer` poderia pegar.
    pub fn open_for(&self, producer: &str) -> Vec<Request> {
        self.requests.iter().filter(|r| r.is_open() && r.requester != producer).cloned().collect()
    }

    pub fn claim_of(&self, producer: &str) -> Option<&Request> {
        self.requests.iter().find(|r| r.claimed_by() == Some(producer))
    }

    pub fn get(&self, id: RequestId) -> Option<&Request> { self.requests.iter().find(|r| r.id == id) }

    /// Quantidade de `item` reservada para OUTROS que não `who` (a reserva do próprio solicitante
    /// não conta contra ele: ele vê o estoque).
    pub fn reserved_for_others(&self, item: &str, who: &str) -> i32 {
        self.requests.iter().filter(|r| r.item == item && r.requester != who).map(|r| r.reserved_qty()).sum()
    }

    /// (código, quantidade reservada para OUTROS que não `who`) de todo código com reserva — o que o
    /// live_loop tira da vista do banco de `who` (inclui as entregas parciais de um Claimed: para o
    /// produtor, o solicitante é "outro").
    pub fn reservations_against(&self, who: &str) -> Vec<(String, i32)> {
        self.reserved_codes().into_iter()
            .map(|c| { let q = self.reserved_for_others(&c, who); (c, q) })
            .filter(|(_, q)| *q > 0).collect()
    }

    /// Códigos com alguma reserva (qualquer solicitante).
    pub fn reserved_codes(&self) -> Vec<String> {
        let mut v: Vec<String> = self.requests.iter().filter(|r| r.reserved_qty() > 0).map(|r| r.item.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    /// Registra (ou atualiza as skills de) um personagem produtor. Não-produtor → sai do registro.
    pub fn register(&mut self, who: &str, produces: bool, skills: Skills) {
        self.producers.retain(|(n, _)| n != who);
        if produces { self.producers.push((who.to_string(), skills)); }
        self.producers.sort_by(|a, b| a.0.cmp(&b.0));
    }

    /// `producer` pôs `item` no skip dele (até `until`, tick da conta; None = sessão). O solicitante
    /// usa isto para não esperar por quem não vai produzir (BoardView::skipped).
    pub fn note_skip(&mut self, item: &str, producer: &str, until: Option<u64>) {
        match self.skipped.iter_mut().find(|(i, p, _)| i == item && p == producer) {
            Some(e) => e.2 = match (e.2, until) { (None, _) | (_, None) => None, (Some(a), Some(b)) => Some(a.max(b)) },
            None => self.skipped.push((item.to_string(), producer.to_string(), until)),
        }
    }

    /// O supervisor desistiu de `who`: claims dele voltam a Open, pedidos dele saem (com a
    /// reserva), e ele sai do registro de produtores.
    pub fn forget_character(&mut self, who: &str) {
        for r in self.requests.iter_mut().filter(|r| r.claimed_by() == Some(who)) {
            r.state = RequestState::Open;
            r.delivered = 0;
        }
        self.requests.retain(|r| r.requester != who);
        self.cooldowns.retain(|(r, _, _)| r != who);
        self.producers.retain(|(n, _)| n != who);
        self.skipped.retain(|(_, p, _)| p != who);
    }

    /// Vista do quadro para `who` no tick `now` (cópia, para a L1 ler sem o lock).
    // PERF: clona ≤ MAX_REQUESTS_GLOBAL pedidos pequenos + ≤ 5 produtores por tick; irrelevante.
    pub fn view(&self, who: &str, now: u64) -> BoardView {
        BoardView {
            producers: self.producers.iter().filter(|(n, _)| n != who).cloned().collect(),
            mine: self.requests.iter().filter(|r| r.requester == who).cloned().collect(),
            cooldown: self.cooldowns.iter().filter(|(r, _, until)| r == who && now < *until).map(|(_, i, _)| i.clone()).collect(),
            open: self.open_for(who),
            claim: self.claim_of(who).cloned(),
            reserved_codes: self.reserved_codes(),
            skipped: self.skipped.iter().filter(|(_, _, until)| until.is_none_or(|u| now < u))
                .map(|(i, p, _)| (i.clone(), p.clone())).collect(),
            deposit_blocked: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize { self.requests.len() }
    // Quantos pedidos já foram criados (ids distintos) — prova de "sem repostagem".
    #[cfg(test)]
    pub(crate) fn posted_total(&self) -> u64 { self.next_id }
}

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

// Entradas copiadas sob o lock para o plano ser calculado fora dele.
struct PlanJob {
    market: Option<Arc<Market>>,
    npc_items: Option<Vec<NpcItem>>,
    chars: Vec<crate::models::Character>,
    bank: Arc<[crate::models::ItemStack]>,
    achievements: Arc<Vec<Achievement>>,
    progress: Arc<Vec<AccountAchievement>>,
    current: HashMap<String, Goal>,
    skips: Vec<(String, Goal)>,
    now: u64,
    rates: crate::planner::cost::RateTable,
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
    // Refresh adiado por falta de orçamento de dados (log 1x por episódio).
    pub(crate) data_throttled: bool,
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
    // --- itens do banco: snapshot da CONTA (slice 5, Task 5 fix) ---
    // Um GET paginado do banco inteiro serve a TODOS os personagens por BANK_SNAPSHOT_TICKS
    // ticks da conta; qualquer depósito/saque (de qualquer um) o suja e o próximo a pedir relê.
    bank_items: Vec<crate::models::ItemStack>,
    bank_items_read_at: Option<usize>,
    bank_items_dirty: bool,
    // Sobe a cada invalidação: leitura que começou antes fica suja ao ser aplicada.
    bank_items_ver: u64,
    bank_items_reading: Arc<AtomicBool>,
    bank_items_failing: bool,
    // --- conquistas (slice 6): catálogo e progresso da CONTA ---
    // PERF: Arc — o planejador de cada personagem pega o snapshot com um incremento de contador.
    // Catálogo: lido 1x por processo (não muda dentro de uma temporada).
    pub achievements: Arc<Vec<Achievement>>,
    pub progress: Arc<Vec<AccountAchievement>>,
    achievements_loaded: bool,
    // Tick da conta da última tentativa de leitura (falha também conta).
    progress_read_at: Option<usize>,
    progress_reading: Arc<AtomicBool>,
    progress_failing: bool,
    // Sobe a cada leitura de progresso aplicada com sucesso: o plano é refeito 1x por geração.
    progress_gen: u64,
    // --- planejador (slice 6, Task 4) ---
    // Último snapshot publicado por cada personagem (o live_loop publica 1x por tick). O plano usa
    // estes; quem ainda não publicou fica de fora do plano daquele período.
    // PERF: BTreeMap → ordem por nome determinística; 1 clone de Character por tick por personagem.
    chars_seen: std::collections::BTreeMap<String, crate::models::Character>,
    pub goals: HashMap<String, Goal>,
    /// Por que cada meta foi escolhida no último plano (para a UI).
    pub choices: HashMap<String, Choice>,
    pub ranked: Arc<Vec<Ranked>>,
    // Geração de progresso do último plano feito (None = nunca), pedido de replanejar (pulo de meta)
    // e o claim de quem está calculando agora.
    planned_gen: Option<u64>,
    plan_dirty: bool,
    planning: Arc<AtomicBool>,
    plans_run: u64,
    // Geração de progresso sobre a qual as metas em vigor foram calculadas (review final, I1): é a
    // `generation` da AssignedGoal. Um replanejamento por pulo usa o MESMO progresso, então as
    // unidades contadas localmente (usos, reciclagens, compras, vendas) continuam valendo; só
    // progresso novo (que já as inclui) zera a contagem.
    goals_gen: u64,
    // Calibração (planner::feedback): multiplicadores atuais, os usados no `ranked` em vigor e o
    // instante da última leitura de progresso aplicada.
    rates: crate::planner::cost::RateTable,
    ranked_rates: crate::planner::cost::RateTable,
    // Metas que valem desde o 1º plano da janela de medição (só quem a manteve a janela inteira).
    window_goals: Option<HashMap<String, Goal>>,
    progress_applied_at: Option<tokio::time::Instant>,
    // Metas puladas por personagem até um tick da conta (falha, travada, orçamento) — sempre por janela.
    goal_skips: Vec<(String, Goal, u64)>,
    // Unidades cumpridas localmente por chave de meta (goal_key) desde a geração de progresso em
    // vigor (Task 6): COMPARTILHADAS — dois Fighters na mesma meta de kill abatem os mesmos restantes.
    goal_units: HashMap<String, (u64, i32)>,
    // --- gasto ---
    ledger: SpendLedger,
    in_flight: Vec<InFlight>,
    next_token: u64,
    // Maior preço unitário pago por código (nunca vender abaixo dele) e renda de vendas.
    pub(crate) bought_cost: Vec<(String, i32)>,
    pub(crate) sales_income: i32,
    // --- quadro de pedidos entre personagens (Task 4) ---
    pub requests: RequestBoard,
    // Última linha "banco cheio" da conta (ver note_bank_full).
    bank_full_logged_at: Option<tokio::time::Instant>,
}

/// Handle do estado de conta: um por PROCESSO (criado em `main`, fora da closure reiniciável do
/// supervisor), clonado para cada personagem. Clone = incremento de contador.
/// A telemetria mora no handle (e não no estado travado) para quem a usa não precisar do lock.
#[derive(Debug, Clone, Default)]
pub struct AccountHandle(Arc<tokio::sync::Mutex<AccountState>>, Telemetry);

/// Ticks da CONTA entre leituras do banco inteiro (mesmo ritmo do antigo cache por personagem,
/// agora 1 leitura por período para todos).
pub(crate) const BANK_SNAPSHOT_TICKS: usize = 20;

/// Ticks da CONTA entre leituras do progresso das conquistas (e entre re-ordenações do plano).
pub const PLAN_REFRESH_TICKS: usize = 50;

impl AccountHandle {
    /// Telemetria desligada.
    pub fn new() -> AccountHandle { AccountHandle::default() }

    pub fn with_telemetry(t: Telemetry) -> AccountHandle { AccountHandle(Arc::default(), t) }

    pub fn telemetry(&self) -> &Telemetry { &self.1 }

    /// Itens do banco para o tick `char_tick` de `who`: se o snapshot da conta venceu e ninguém
    /// está lendo, ESTE personagem lê (fora do lock) e troca; senão usa o que houver (mesmo
    /// padrão sem bloqueio do refresh do mercado — quem não lê nunca espera quem lê).
    /// PERF: clona o snapshot (dezenas de ItemStack) por chamada, 1x por tick; cold path.
    pub async fn bank_items_snapshot<C: crate::client::ActionClient>(&self, client: &C, who: &str, char_tick: usize) -> Vec<crate::models::ItemStack> {
        let plan = self.with(|a| {
            let at = a.observe_tick(who, char_tick);
            a.begin_bank_read(at)
        }).await;
        if let Some((claim, ver)) = plan {
            let r = crate::game::bank_items(client, "").await;
            let log = self.with(|a| a.apply_bank_read(r, ver)).await;
            drop(claim);
            if let Some(l) = log { crate::live_log::log_line(&l); }
        }
        self.with(|a| a.bank_items.clone()).await
    }

    /// Progresso das conquistas para o tick `char_tick` de `who`: venceu (PLAN_REFRESH_TICKS) e
    /// ninguém está lendo → ESTE personagem lê (fora do lock) e troca o snapshot; os outros seguem
    /// sem esperar. Leva junto o catálogo enquanto ele não tiver sido lido com sucesso. Falha ou
    /// tempo esgotado mantêm o anterior (log só na 1ª de uma sequência) e o próximo período tenta
    /// de novo. Conta desconhecida ("") → nada a ler.
    pub async fn refresh_achievements<C: crate::client::DataClient>(&self, client: &C, who: &str, char_tick: usize, account: &str) {
        let account = account.trim();
        if account.is_empty() {
            return;
        }
        let plan = self.with(|a| {
            let at = a.observe_tick(who, char_tick);
            a.begin_progress_read(at)
        }).await;
        let Some((claim, need_catalog)) = plan else { return };
        let (mut catalog, mut progress) = (None, None);
        let reading = async {
            if need_catalog {
                catalog = Some(client.get_achievements().await);
            }
            progress = Some(client.get_account_achievements(account).await);
        };
        // Mesmo teto do refresh do mercado (não conta a fila do limitador): leitura pendurada não
        // segura o claim para sempre. O que já chegou é aplicado.
        let timed_out = crate::client::timeout_excluding_limiter(crate::brain::economy::REFRESH_TIMEOUT, reading).await.is_err();
        let log = self.with(|a| a.apply_progress_read(catalog, progress, timed_out, &self.1)).await;
        drop(claim);
        if let Some(l) = log { crate::live_log::log_line(&l); }
    }

    /// Plano de metas (slice 6, Task 4) para o tick `char_tick` de `who`: quando chega uma geração nova
    /// de progresso (1x por PLAN_REFRESH_TICKS) ou alguém pulou uma meta, UM personagem (claim, como o
    /// refresh do mercado) copia as entradas sob o lock, calcula rank + distribuição para TODOS os
    /// personagens publicados FORA do lock e troca as metas. Os outros seguem sem esperar.
    // PERF: o cálculo (~400 ms em debug, ~10× menos em release; ver planner::plan) roda síncrono na
    // thread do runtime de quem pegou o claim — a cada 50 ticks de conta, enquanto os outros estão
    // no cooldown do servidor. block_in_place/spawn_blocking evitariam segurar a thread, mas pedem
    // runtime multi-thread / dados 'static; não compensa para algo tão raro.
    pub async fn refresh_plan(&self, k: &crate::world::knowledge::Knowledge, who: &str, char_tick: usize) {
        let job = self.with(|a| {
            let at = a.observe_tick(who, char_tick);
            a.begin_plan(at)
        }).await;
        let Some((claim, job)) = job else { return };
        let started = std::time::Instant::now();
        let rates = job.rates;
        let out = crate::planner::plan(&crate::planner::PlanInputs {
            knowledge: k, market: job.market.as_deref(), npc_items: job.npc_items.as_deref().unwrap_or(&[]),
            chars: &job.chars, bank: job.bank, achievements: &job.achievements, progress: &job.progress,
            current: &job.current, skips: &job.skips, now_tick: job.now, rates: &rates,
        });
        let ms = started.elapsed().as_millis();
        let lines = self.with(|a| {
            let lines = a.apply_plan(out, ms, rates);
            // PERF: a vista (ranking inteiro, ~91 conquistas) só é montada com a telemetria ligada.
            if self.1.is_enabled() {
                self.1.planner(a.planner_view(ms));
            }
            lines
        }).await;
        drop(claim);
        for l in lines { crate::live_log::log_line(&l); }
    }

    /// UI: vistas da meta de `who` e da conta (ver `telemetry_views`), montadas E publicadas sob o
    /// lock da conta, como em `refresh_plan`. Publicar depois de soltar o lock deixaria dois
    /// personagens publicarem `AccountUpdated` fora da ordem em que leram o estado (a UI ficaria
    /// com a vista mais velha). Com a telemetria desligada não trava nada.
    // PERF: o lock da conta passa a cobrir também o lock curto da telemetria (ordem fixa conta →
    // telemetria; a telemetria nunca toma o da conta, então não há ciclo). 1x por tick, só ligada.
    pub async fn publish_views(
        &self, who: &str, assigned: Option<&crate::planner::AssignedGoal>, units: i32, account: &str, now: DateTime<Utc>,
    ) {
        if !self.1.is_enabled() { return; }
        self.with(|a| {
            let (goal, view) = a.telemetry_views(who, assigned, units, account, now);
            self.1.goal(who, goal);
            self.1.account(view);
        }).await;
    }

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
        // Planejador: sem snapshot nem meta (a vaga do grind volta para os outros no próximo plano).
        self.chars_seen.remove(who);
        self.goals.remove(who);
        self.choices.remove(who);
        if let Some(w) = &mut self.window_goals { w.remove(who); }
        // Quadro: claims dele voltam a Open, pedidos dele (e reservas) saem, sai dos produtores.
        self.requests.forget_character(who);
        let lost: i32 = self.in_flight.iter().filter(|f| f.owner == who).map(|f| f.cost).sum();
        // O custo planejado já está no teto (lançado na reserva): fechar = só largar a promessa.
        self.in_flight.retain(|f| f.owner != who);
        lost
    }

    /// Um personagem bateu em banco cheio (462). Devolve Some(códigos distintos no snapshot do banco)
    /// se a linha da CONTA deve ser logada agora: no máximo 1 a cada BANK_FULL_LOG_EVERY (o banco é
    /// um só; 5 personagens não precisam repetir a mesma notícia).
    pub fn note_bank_full(&mut self, now: tokio::time::Instant) -> Option<usize> {
        if self.bank_full_logged_at.is_some_and(|t| now < t + BANK_FULL_LOG_EVERY) { return None; }
        self.bank_full_logged_at = Some(now);
        let mut codes: Vec<&str> = self.bank_items.iter().filter(|b| b.quantity > 0).map(|b| b.code.as_str()).collect();
        codes.sort();
        codes.dedup();
        Some(codes.len())
    }

    /// Último tick (do próprio personagem) visto de cada personagem — para o relatório da frota.
    pub fn last_ticks(&self) -> HashMap<String, usize> {
        self.char_ticks.iter().map(|(n, (t, _))| (n.clone(), *t)).collect()
    }

    /// Tick da conta atual (unidade do quadro de pedidos).
    pub fn account_tick(&self) -> u64 { self.tick as u64 }

    pub fn refreshing(&self) -> bool { self.refreshing.load(Ordering::Acquire) }

    /// Pega o direito de ler o mercado, se ninguém estiver lendo.
    pub(crate) fn try_claim_refresh(&mut self) -> Option<RefreshClaim> {
        self.refreshing.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        Some(RefreshClaim(self.refreshing.clone()))
    }

    // --- conquistas (snapshot compartilhado) ---

    /// Venceu e ninguém lendo → o direito de ler + se o catálogo ainda falta.
    fn begin_progress_read(&mut self, at: usize) -> Option<(RefreshClaim, bool)> {
        if self.progress_read_at.is_some_and(|t| at < t + PLAN_REFRESH_TICKS) { return None; }
        self.progress_reading.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        self.progress_read_at = Some(at);
        Some((RefreshClaim(self.progress_reading.clone()), !self.achievements_loaded))
    }

    /// Aplica o que chegou (None = não pedido ou abandonado no tempo esgotado).
    fn apply_progress_read(
        &mut self,
        catalog: Option<Result<Vec<Achievement>, crate::client::GameError>>,
        progress: Option<Result<Vec<AccountAchievement>, crate::client::GameError>>,
        timed_out: bool,
        telemetry: &Telemetry,
    ) -> Option<String> {
        let mut error = timed_out.then(|| "tempo esgotado".to_string());
        match catalog {
            Some(Ok(c)) => { self.achievements = Arc::new(c); self.achievements_loaded = true; }
            Some(Err(e)) => error = Some(format!("catálogo: {e}")),
            None => {}
        }
        match progress {
            Some(Ok(p)) => {
                // Na 1ª carga tudo seria "novo": só anuncia a partir da 2ª leitura aplicada.
                if self.progress_gen > 0 && telemetry.is_enabled() {
                    self.announce_completed(&p, telemetry);
                }
                self.calibrate(&p);
                self.progress = Arc::new(p);
                self.progress_gen += 1;
            }
            Some(Err(e)) => error = Some(format!("progresso: {e}")),
            None => {}
        }
        let first = error.is_some() && !self.progress_failing;
        self.progress_failing = error.is_some();
        error.filter(|_| first).map(|e| format!("conquistas: falha na leitura (mantém o snapshot anterior): {e}"))
    }

    // Conquistas concluídas em `new` que não estavam no progresso anterior (chamado ANTES da troca).
    // PERF: O(n²) com busca linear no progresso anterior (~100 × ~100), 1x por leitura de progresso;
    // um HashSet dos códigos concluídos tornaria O(n), mas não compensa nessa frequência.
    fn announce_completed(&self, new: &[AccountAchievement], telemetry: &Telemetry) {
        for p in new.iter().filter(|p| p.completed_at.is_some()) {
            let was_done = self.progress.iter().any(|o| o.code == p.code && o.completed_at.is_some());
            if !was_done {
                telemetry.achievement(&p.code, self.achievement_points(&p.code).unwrap_or(p.points.max(0) as u32));
            }
        }
    }

    // Pontos de `code` segundo o catálogo (None se o catálogo não a conhece).
    fn achievement_points(&self, code: &str) -> Option<u32> {
        self.achievements.iter().find(|a| a.code == code).map(|a| a.points.max(0) as u32)
    }

    /// Vista do planejador para a UI (logo depois de `apply_plan`).
    fn planner_view(&self, ms: u128) -> protocol::PlannerView {
        // O plano seguinte vence quando a próxima leitura de progresso vencer.
        let next = self.progress_read_at.map_or(0, |t| t + PLAN_REFRESH_TICKS) as u64;
        crate::telemetry::convert::planner_view(
            &self.ranked,
            &self.goals,
            &HashMap::new(),
            u32::try_from(ms).unwrap_or(u32::MAX),
            self.goals_gen,
            next,
        )
    }

    /// Vistas da meta de `who` e da conta para a UI. `units` = unidades contadas localmente
    /// (`goal_units`), descontadas dos restantes como na L1; `account` = nome da conta.
    // PERF: varre o catálogo e o progresso (~100 cada) e aloca as Strings das vistas, 1x por tick;
    // só é chamada com a telemetria ligada.
    pub(crate) fn telemetry_views(
        &mut self, who: &str, assigned: Option<&crate::planner::AssignedGoal>, units: i32, account: &str, now: DateTime<Utc>,
    ) -> (Option<protocol::GoalView>, protocol::AccountView) {
        let goal = assigned.map(|g| {
            let a = self.achievements.iter().find(|a| a.code == g.goal.achievement);
            let total = a.and_then(|a| a.objectives.get(g.goal.objective)).map_or(0, |o| o.total);
            let points = a.map_or(0, |a| a.points.max(0) as u32);
            crate::telemetry::convert::goal_view(&g.goal, self.choices.get(who), g.remaining - units, total, points, g.seconds)
        });
        // Pontos do catálogo; sem a conquista lá, os do progresso.
        let (today, mut earned, mut earned_today) = (now.date_naive(), 0u32, 0u32);
        // PERF: reinterpreta o RFC 3339 de cada concluída a cada tick; guardar a data já
        // convertida ao aplicar o progresso evitaria, mas são ~100 textos curtos.
        for p in &self.progress[..] {
            let Some(at) = p.completed_at.as_deref() else { continue };
            let points = self.achievement_points(&p.code).unwrap_or(p.points.max(0) as u32);
            earned += points;
            // Data ilegível conta no total, mas não no dia.
            if DateTime::parse_from_rfc3339(at).is_ok_and(|at| at.with_timezone(&Utc).date_naive() == today) {
                earned_today += points;
            }
        }
        let total: u32 = self.achievements.iter().map(|a| a.points.max(0) as u32).sum();
        let view = protocol::AccountView {
            account: account.to_string(),
            points_earned: earned,
            points_total: total,
            points_today: earned_today,
            bank_gold: self.bank_gold,
            spent_today: self.spent(now),
            daily_cap: crate::world::market::DAILY_SPEND_CAP,
            tick: self.tick as f64,
        };
        (goal, view)
    }

    // --- planejador (slice 6, Task 4) ---

    // Mede o avanço desde a leitura anterior com as metas/ranking que valeram nesse intervalo
    // (chamado ANTES de trocar o progresso; o replanejamento vem depois).
    fn calibrate(&mut self, new: &[AccountAchievement]) {
        let now = tokio::time::Instant::now();
        let goals = self.window_goals.take().unwrap_or_default();
        if let Some(since) = self.progress_applied_at.replace(now) {
            crate::planner::feedback::observe(&mut self.rates, &crate::planner::feedback::Window {
                achievements: &self.achievements, before: &self.progress, after: new, goals: &goals,
                ranked: &self.ranked, used: &self.ranked_rates, elapsed_seconds: (now - since).as_secs_f64(),
            });
        }
    }

    /// Último estado do personagem (o live_loop chama 1x por tick, na closure do topo do tick).
    pub fn publish_character(&mut self, c: &crate::models::Character) {
        self.chars_seen.insert(c.name.clone(), c.clone());
    }

    /// Multiplicadores calibrados pelo progresso medido (planner::feedback).
    pub fn rates(&self) -> &crate::planner::cost::RateTable { &self.rates }

    /// Quantos planos foram calculados neste processo (testes e log).
    pub fn plans_run(&self) -> u64 { self.plans_run }

    /// Vencido → o claim + uma cópia das entradas. Sem dados (catálogo/progresso vazios, ninguém
    /// publicou) nunca vence. Tick 0 da conta espera: os personagens que começam juntos publicam
    /// no tick 0 e o 1º plano (tick ≥ 1) já vê todos.
    fn begin_plan(&mut self, at: usize) -> Option<(RefreshClaim, PlanJob)> {
        if at < 1 || self.achievements.is_empty() || self.progress.is_empty() || self.chars_seen.is_empty() { return None; }
        if self.planned_gen == Some(self.progress_gen) && !self.plan_dirty { return None; }
        self.planning.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        self.planned_gen = Some(self.progress_gen);
        self.plan_dirty = false;
        let now = at as u64;
        self.goal_skips.retain(|(_, _, until)| *until > now);
        // PERF: clones de ~5 Character, do mapa de metas e do banco (dezenas de pilhas) 1x por plano.
        let job = PlanJob {
            market: self.market.clone(),
            npc_items: self.npc_items.clone(),
            chars: self.chars_seen.values().cloned().collect(),
            bank: Arc::from(self.bank_items.clone()),
            achievements: self.achievements.clone(),
            progress: self.progress.clone(),
            current: self.goals.clone(),
            skips: self.goal_skips.iter().map(|(w, g, _)| (w.clone(), g.clone())).collect(),
            now,
            rates: self.rates.clone(),
        };
        Some((RefreshClaim(self.planning.clone()), job))
    }

    /// Troca as metas; devolve as linhas de log (uma por personagem cuja meta mudou + o resumo).
    fn apply_plan(&mut self, out: crate::planner::Plan, ms: u128, rates: crate::planner::cost::RateTable) -> Vec<String> {
        let mut lines = Vec::new();
        let mut names: Vec<&String> = out.goals.keys().chain(self.goals.keys()).collect();
        names.sort();
        names.dedup();
        for n in names {
            let (old, new) = (self.goals.get(n), out.goals.get(n));
            let same = match (old, new) {
                (Some(a), Some(b)) => crate::planner::same_goal(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                lines.push(match new {
                    Some(g) => format!("plano: {} → {} ({:.3} pt/h)", n, crate::planner::describe_goal(g), g.value),
                    None => format!("plano: {} sem meta de conquista", n),
                });
            }
        }
        lines.push(format!("plano: {} conquistas ranqueadas, {} metas, {} ms", out.ranked.len(), out.goals.len(), ms));
        let chars: Vec<&str> = self.chars_seen.keys().map(String::as_str).collect();
        lines.push(crate::planner::summary_line(&out, &chars, &rates));
        self.ranked_rates = rates;
        // Meta que mudou (ou surgiu) no meio da janela não é medida: não valeu a janela toda.
        match &mut self.window_goals {
            Some(w) => w.retain(|n, g| out.goals.get(n).is_some_and(|new| crate::planner::same_goal(g, new))),
            None => self.window_goals = Some(out.goals.clone()),
        }
        self.goals = out.goals;
        self.choices = out.choices;
        self.ranked = Arc::new(out.ranked);
        self.plans_run += 1;
        // O claim do plano fica preso até aqui: planned_gen ainda é a geração lida no begin_plan.
        self.goals_gen = self.planned_gen.unwrap_or(0);
        lines
    }

    /// A meta de `who` agora (None: sem meta ou pulada até depois de `now`), com os restantes e os
    /// segundos estimados do último ranking.
    pub fn goal_for(&self, who: &str, now: u64) -> Option<crate::planner::AssignedGoal> {
        let g = self.goals.get(who)?;
        if self.goal_skipped(who, g, now) { return None; }
        Some(crate::planner::AssignedGoal {
            goal: g.clone(),
            remaining: crate::planner::objective_of(&self.ranked, g).map_or(0, |o| o.remaining),
            seconds: crate::planner::goal_seconds(&self.ranked, g).unwrap_or(0.0),
            generation: self.goals_gen,
        })
    }

    /// `who` pulou a meta `g` até o tick da conta `until`? (mesma identidade da histerese).
    pub fn goal_skipped(&self, who: &str, g: &Goal, now: u64) -> bool {
        self.goal_skips.iter().any(|(w, sg, until)| w == who && *until > now && crate::planner::same_goal(sg, g))
    }

    /// Pede um replanejamento sobre o progresso atual (degrau de pré-requisito alcançado, review
    /// final M2). Seguro com a geração por progresso (I1): a contagem local não zera.
    pub fn request_replan(&mut self) { self.plan_dirty = true; }

    /// Pede a leitura de progresso no próximo tick, antes do período (Task 6: meta contada
    /// localmente zerada). A leitura bem-sucedida sobe a geração e o plano é refeito.
    pub fn request_progress_read(&mut self) { self.progress_read_at = None; }

    /// Soma `n` unidades cumpridas da meta `key` na geração `generation` (outra geração zera).
    pub fn add_goal_units(&mut self, key: &str, generation: u64, n: i32) {
        let e = self.goal_units.entry(key.to_string()).or_insert((generation, 0));
        if e.0 != generation { *e = (generation, 0); }
        e.1 += n;
    }

    /// Unidades cumpridas localmente da meta `key` na geração `generation` (0 se outra).
    pub fn goal_units(&self, key: &str, generation: u64) -> i32 {
        self.goal_units.get(key).filter(|(g, _)| *g == generation).map_or(0, |(_, n)| *n)
    }

    /// `who` desiste da meta `g` até `until` (falha, travada, orçamento): some já da vista dele e o
    /// próximo tick replaneja sem ela. Sempre por janela — o mundo muda, nada é permanente.
    pub fn skip_goal(&mut self, who: &str, g: Goal, until: u64) {
        match self.goal_skips.iter_mut().find(|(w, sg, _)| w == who && crate::planner::same_goal(sg, &g)) {
            Some(e) => e.2 = e.2.max(until),
            None => self.goal_skips.push((who.to_string(), g, until)),
        }
        self.plan_dirty = true;
    }

    // --- itens do banco (snapshot compartilhado) ---

    /// Depósito/saque (ou saque recusado: cache velho) por QUALQUER personagem: o snapshot não
    /// vale mais; o próximo personagem que precisar relê.
    pub fn invalidate_bank_items(&mut self) {
        self.bank_items_dirty = true;
        self.bank_items_ver += 1;
    }

    /// Snapshot atual (pode estar velho ou vazio se nunca lido). Só os testes leem direto.
    #[cfg(test)]
    pub(crate) fn bank_items(&self) -> &[crate::models::ItemStack] { &self.bank_items }

    /// Vencido (nunca lido, sujo ou ≥ BANK_SNAPSHOT_TICKS da conta) e ninguém lendo → o direito
    /// de ler + a versão do início. Marca como lido já (falha também conta: não martela a API).
    pub(crate) fn begin_bank_read(&mut self, at: usize) -> Option<(RefreshClaim, u64)> {
        let due = self.bank_items_dirty || self.bank_items_read_at.is_none_or(|t| at >= t + BANK_SNAPSHOT_TICKS);
        if !due { return None; }
        self.bank_items_reading.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        self.bank_items_read_at = Some(at);
        self.bank_items_dirty = false;
        Some((RefreshClaim(self.bank_items_reading.clone()), self.bank_items_ver))
    }

    /// Aplica a leitura. Invalidação durante a leitura (`ver` mudou) → aplica, mas fica sujo
    /// (o resultado pode ser anterior ao depósito). Erro mantém o anterior; devolve se deve logar
    /// (1ª falha de uma sequência).
    pub(crate) fn apply_bank_read(&mut self, r: Result<Vec<crate::models::ItemStack>, crate::client::GameError>, ver: u64) -> Option<String> {
        match r {
            Ok(items) => {
                self.bank_items = items;
                self.bank_items_failing = false;
                if ver != self.bank_items_ver { self.bank_items_dirty = true; }
                None
            }
            Err(e) => {
                let first = !self.bank_items_failing;
                self.bank_items_failing = true;
                first.then(|| format!("live: falha lendo o banco (mantém o snapshot da conta): {e}"))
            }
        }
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
    use crate::models::ItemStack;
    use crate::client::{character_at, MockGameClient};
    use crate::world::models::AccountObjective;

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

    // ---------------- quadro de pedidos (Task 4) ----------------

    fn sk(wc: i32) -> Skills { Skills { weaponcrafting: wc, ..Default::default() } }

    #[test]
    fn only_one_producer_claims_a_request() {
        let mut b = RequestBoard::default();
        let id = b.post("copper_dagger", 1, "fighter", 0).unwrap();
        assert!(b.claim(id, "smith", 1));
        assert!(!b.claim(id, "smith2", 1), "um pedido tem um produtor só");
        assert_eq!(b.get(id).unwrap().claimed_by(), Some("smith"));
        // O solicitante nunca reivindica o próprio pedido.
        let id2 = b.post("copper_ring", 1, "fighter", 0).unwrap();
        assert!(!b.claim(id2, "fighter", 1));
        // Pedido inexistente.
        assert!(!b.claim(999, "smith2", 1));
    }

    #[test]
    fn producer_holds_one_claim_at_a_time() {
        let mut b = RequestBoard::default();
        let a = b.post("a", 1, "f1", 0).unwrap();
        let c = b.post("c", 1, "f2", 0).unwrap();
        assert!(b.claim(a, "smith", 1));
        assert!(!b.claim(c, "smith", 1), "já segura um claim");
        assert!(b.open_for("smith").iter().any(|r| r.id == c));
        b.release(a);
        assert!(b.claim(c, "smith", 2), "largou: pode pegar outro");
        assert_eq!(b.claim_of("smith").unwrap().id, c);
    }

    #[test]
    fn post_dedupes_by_item_and_requester() {
        let mut b = RequestBoard::default();
        let id = b.post("x", 2, "f", 0).unwrap();
        assert_eq!(b.post("x", 5, "f", 10), Some(id), "repostar devolve o mesmo id");
        let r = b.get(id).unwrap();
        assert_eq!((r.qty, r.posted_tick), (2, 0), "não estende qty nem TTL");
        // Outro solicitante: pedido próprio.
        assert_ne!(b.post("x", 1, "g", 0), Some(id));
        assert_eq!(b.post("y", 0, "f", 0), None, "qty ≤ 0 não posta");
    }

    #[test]
    fn post_for_records_whether_the_requester_fights() {
        let mut b = RequestBoard::default();
        let f = b.post_for("x", 1, "fighter", true, 0).unwrap();
        let m = b.post("y", 1, "miner", 0).unwrap();
        assert!(b.get(f).unwrap().for_fighter);
        assert!(!b.get(m).unwrap().for_fighter, "post = solicitante que não é Fighter");
        assert!(b.view("smith", 0).open.iter().any(|r| r.id == f && r.for_fighter), "a vista do produtor carrega o papel");
    }

    #[test]
    fn board_growth_bounded_per_requester_and_global() {
        let mut b = RequestBoard::default();
        for i in 0..MAX_OPEN_REQUESTS_PER_REQUESTER { assert!(b.post(&format!("i{i}"), 1, "f", 0).is_some()); }
        assert_eq!(b.post("extra", 1, "f", 0), None, "teto por solicitante");
        assert!(b.in_cooldown("f", "extra", 1), "recusado por teto: cooldown (a meta cai no treino)");
        // Mil tentativas não crescem o quadro.
        for t in 0..1000u64 { b.post(&format!("z{}", t % 7), 1, "f", t); }
        assert_eq!(b.len(), MAX_OPEN_REQUESTS_PER_REQUESTER);
        // Teto global.
        let mut b = RequestBoard::default();
        for who in 0..20 { for i in 0..3 { b.post(&format!("i{i}"), 1, &format!("c{who}"), 0); } }
        assert_eq!(b.len(), MAX_REQUESTS_GLOBAL);
        assert_eq!(b.post("novo", 1, "outro", 0), None);
        assert_eq!(b.len(), MAX_REQUESTS_GLOBAL);
        assert_eq!(b.post("q", 1_000, "solo", 0).map(|id| id > 0), None);
        let mut b = RequestBoard::default();
        let id = b.post("q", 1_000, "solo", 0).unwrap();
        assert_eq!(b.get(id).unwrap().qty, MAX_REQUEST_QTY);
    }

    #[test]
    fn request_without_producer_expires_into_cooldown() {
        let mut b = RequestBoard::default();
        let id = b.post("x", 1, "f", 10).unwrap();
        assert!(b.expire(10 + REQUEST_TTL - 1).is_empty());
        let ev = b.expire(10 + REQUEST_TTL);
        assert_eq!(ev, vec![BoardEvent::Expired { id, item: "x".into(), requester: "f".into(), was_ready: false }]);
        assert_eq!(b.len(), 0);
        let now = 10 + REQUEST_TTL;
        assert!(b.in_cooldown("f", "x", now));
        assert_eq!(b.post("x", 1, "f", now + 1), None, "não reposta no cooldown");
        assert!(!b.in_cooldown("g", "x", now), "o cooldown é do solicitante");
        assert!(b.post("x", 1, "f", now + REPOST_COOLDOWN_TICKS).is_some(), "depois do cooldown pode repostar");
    }

    #[test]
    fn requester_does_not_repost_during_cooldown_on_board() {
        let mut b = RequestBoard::default();
        b.post("x", 1, "f", 0).unwrap();
        b.expire(REQUEST_TTL);
        for t in REQUEST_TTL..REQUEST_TTL + REPOST_COOLDOWN_TICKS {
            assert_eq!(b.post("x", 1, "f", t), None, "tick {t}");
        }
        let v = b.view("f", REQUEST_TTL + 5);
        assert_eq!(v.cooldown, vec!["x".to_string()]);
        assert!(v.in_cooldown("x"));
    }

    #[test]
    fn claim_released_when_producer_given_up_or_stale() {
        let mut b = RequestBoard::default();
        let id = b.post("x", 1, "f", 0).unwrap();
        assert!(b.claim(id, "smith", 0));
        // Progresso renova o TTL do claim.
        b.touch(id, "smith", 100);
        assert!(b.expire(100 + CLAIM_TTL - 1).is_empty());
        let ev = b.expire(100 + CLAIM_TTL);
        assert!(ev.contains(&BoardEvent::ClaimReleased { id, item: "x".into(), by: "smith".into() }), "{ev:?}");
        // Voltou a Open mas o post é velho (TTL do post passou): expira em seguida.
        assert!(b.get(id).is_none_or(|r| r.is_open()));
        // Desistência pelo supervisor.
        let mut b = RequestBoard::default();
        let id = b.post("x", 1, "f", 0).unwrap();
        let mine = b.post("y", 1, "smith", 0).unwrap();
        b.register("smith", true, sk(5));
        assert!(b.claim(id, "smith", 0));
        b.forget_character("smith");
        assert!(b.get(id).unwrap().is_open(), "claim do desistido volta a Open");
        assert!(b.get(mine).is_none(), "pedidos do desistido saem");
        assert!(b.view("f", 0).producers.is_empty(), "sai do registro de produtores");
        // Pelo AccountState (caminho do supervisor).
        let mut a = AccountState::default();
        let id = a.requests.post("x", 1, "f", 0).unwrap();
        assert!(a.requests.claim(id, "smith", 0));
        a.forget_character("smith");
        assert!(a.requests.get(id).unwrap().is_open());
    }

    #[test]
    fn ready_request_reserves_bank_stock_from_other_characters() {
        let mut b = RequestBoard::default();
        let id = b.post("bar", 3, "fighter", 0).unwrap();
        assert!(b.claim(id, "smith", 0));
        assert_eq!(b.reserved_for_others("bar", "miner"), 0, "Claimed ainda não reserva");
        assert!(!b.deliver(id, "smith", 2, 5));
        assert!(b.deliver(id, "smith", 1, 6), "completou: Ready");
        assert_eq!(b.reserved_for_others("bar", "miner"), 3);
        assert_eq!(b.reserved_for_others("bar", "smith"), 3, "nem o produtor vê o item reservado");
        assert_eq!(b.reserved_for_others("bar", "fighter"), 0, "a reserva do próprio solicitante não conta contra ele");
        assert_eq!(b.reserved_codes(), vec!["bar".to_string()]);
        assert!(b.claim_of("smith").is_none(), "Ready solta o produtor");
        // mark_ready direto também reserva.
        let id2 = b.post("ring", 1, "f2", 0).unwrap();
        b.mark_ready(id2, 7);
        assert_eq!(b.reserved_for_others("ring", "x"), 1);
    }

    #[test]
    fn requester_withdraws_ready_item_and_request_clears_on_board() {
        let mut b = RequestBoard::default();
        let id = b.post("bar", 3, "fighter", 0).unwrap();
        b.mark_ready(id, 1);
        // Saque de outro personagem não consome a reserva.
        assert!(b.on_withdrawn("miner", "bar", 3).is_empty());
        assert_eq!(b.reserved_for_others("bar", "miner"), 3);
        assert!(b.on_withdrawn("fighter", "bar", 2).is_empty());
        assert_eq!(b.reserved_for_others("bar", "miner"), 1);
        assert_eq!(b.on_withdrawn("fighter", "bar", 5), vec![id]);
        assert_eq!(b.len(), 0);
        assert_eq!(b.reserved_for_others("bar", "miner"), 0);
        assert!(!b.in_cooldown("fighter", "bar", 2), "completado não entra em cooldown");
    }

    #[test]
    fn expired_ready_request_releases_reservation() {
        let mut b = RequestBoard::default();
        let id = b.post("bar", 1, "fighter", 0).unwrap();
        b.mark_ready(id, 50);
        // TTL do Ready conta desde que ficou pronto, não do post.
        assert!(b.expire(REQUEST_TTL).is_empty());
        assert_eq!(b.reserved_for_others("bar", "x"), 1);
        let ev = b.expire(50 + REQUEST_TTL);
        assert_eq!(ev, vec![BoardEvent::Expired { id, item: "bar".into(), requester: "fighter".into(), was_ready: true }]);
        assert_eq!(b.reserved_for_others("bar", "x"), 0);
        assert!(b.reserved_codes().is_empty());
    }

    #[test]
    fn cancel_open_keeps_claimed_and_ready() {
        let mut b = RequestBoard::default();
        let a = b.post("a", 1, "f", 0).unwrap();
        let c = b.post("c", 1, "f", 0).unwrap();
        let d = b.post("d", 1, "f", 0).unwrap();
        b.claim(c, "smith", 0);
        b.mark_ready(d, 0);
        let gone = b.cancel_open_except("f", Some("zzz"));
        assert_eq!(gone.iter().map(|r| r.id).collect::<Vec<_>>(), vec![a]);
        assert!(b.get(c).is_some() && b.get(d).is_some());
        let e = b.post("e", 1, "f", 0).unwrap();
        assert!(b.cancel_open_except("f", Some("e")).is_empty(), "o item ainda desejado fica");
        assert!(b.get(e).is_some());
    }

    #[test]
    fn view_shows_only_other_producers_and_my_state() {
        let mut b = RequestBoard::default();
        b.register("smith", true, sk(5));
        b.register("fighter", false, sk(1));
        b.register("miner", true, sk(1));
        let id = b.post("x", 1, "fighter", 0).unwrap();
        let v = b.view("fighter", 0);
        assert_eq!(v.producers.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["miner", "smith"]);
        assert_eq!(v.mine.len(), 1);
        assert!(v.open.is_empty(), "o próprio pedido não é candidato para mim");
        let vs = b.view("smith", 0);
        assert_eq!(vs.open.iter().map(|r| r.id).collect::<Vec<_>>(), vec![id]);
        assert!(vs.producers.iter().all(|(n, _)| n != "smith"));
        // Re-registro troca as skills; papel que não produz sai.
        b.register("smith", true, sk(9));
        assert_eq!(b.view("fighter", 0).producers.iter().find(|(n, _)| n == "smith").unwrap().1.weaponcrafting, 9);
        b.register("smith", false, sk(9));
        assert!(b.view("fighter", 0).producers.iter().all(|(n, _)| n != "smith"));
    }

    // ---------------- fix da review: reserva na entrega ----------------

    #[test]
    fn partial_delivery_reserved_immediately() {
        let mut b = RequestBoard::default();
        let id = b.post("plate", 10, "fighter", 0).unwrap();
        assert!(b.claim(id, "smith", 0));
        assert!(!b.deliver(id, "smith", 4, 1));
        assert_eq!(b.reserved_for_others("plate", "miner"), 4, "entregue parcial já reservado");
        assert_eq!(b.reserved_for_others("plate", "smith"), 4, "nem o produtor vê as próprias unidades entregues");
        assert_eq!(b.reserved_for_others("plate", "fighter"), 0);
        assert_eq!(b.reserved_codes(), vec!["plate".to_string()]);
        // Nunca passa do pedido: entrega a mais não é reservada.
        assert!(b.deliver(id, "smith", 9, 2));
        assert_eq!(b.reserved_for_others("plate", "miner"), 10);
        assert_eq!(b.get(id).unwrap().delivered, 10);
    }

    #[test]
    fn other_character_cannot_take_partially_delivered_units() {
        let mut b = RequestBoard::default();
        let id = b.post("plate", 10, "fighter", 0).unwrap();
        b.claim(id, "smith", 0);
        b.deliver(id, "smith", 3, 1);
        let bank = vec![ItemStack { code: "plate".into(), quantity: 3 }];
        let others = |who: &str| crate::brain::requests::bank_minus_reserved(&bank, &[("plate".into(), b.reserved_for_others("plate", who))]);
        assert!(others("miner").is_empty());
        assert!(others("smith").is_empty());
        assert_eq!(others("fighter").len(), 1, "o solicitante vê o estoque");
        // O solicitante saca parcial: desconta da entrega e do pedido (reserva nunca > estoque).
        assert!(b.on_withdrawn("fighter", "plate", 3).is_empty());
        let r = b.get(id).unwrap();
        assert_eq!((r.qty, r.delivered), (7, 0));
        assert_eq!(b.reserved_for_others("plate", "miner"), 0);
        // Saque de outro personagem não mexe.
        b.deliver(id, "smith", 2, 2);
        assert!(b.on_withdrawn("miner", "plate", 2).is_empty());
        assert_eq!(b.get(id).unwrap().delivered, 2);
    }

    #[test]
    fn partial_reservation_released_on_expiry() {
        // Claim velho: volta a Open e larga a reserva parcial (as unidades viram estoque comum).
        let mut b = RequestBoard::default();
        let id = b.post("plate", 10, "fighter", 0).unwrap();
        b.claim(id, "smith", 0);
        b.deliver(id, "smith", 4, 0);
        b.expire(CLAIM_TTL);
        assert!(b.get(id).unwrap().is_open());
        assert_eq!(b.get(id).unwrap().delivered, 0);
        assert_eq!(b.reserved_for_others("plate", "miner"), 0);
        // Release explícito.
        b.claim(id, "smith", CLAIM_TTL);
        b.deliver(id, "smith", 4, CLAIM_TTL);
        b.release(id);
        assert_eq!(b.reserved_for_others("plate", "miner"), 0);
        // Produtor desistido.
        b.claim(id, "smith", CLAIM_TTL);
        b.deliver(id, "smith", 4, CLAIM_TTL);
        b.forget_character("smith");
        assert!(b.get(id).unwrap().is_open());
        assert_eq!(b.reserved_for_others("plate", "miner"), 0);
        // Ready expirado larga tudo.
        b.claim(id, "smith2", CLAIM_TTL);
        b.deliver(id, "smith2", 10, CLAIM_TTL);
        b.expire(CLAIM_TTL + REQUEST_TTL);
        assert!(b.get(id).is_none());
        assert_eq!(b.reserved_for_others("plate", "miner"), 0);
    }

    // ---- Snapshot do banco compartilhado (slice 5, Task 5 fix I2) ----

    #[tokio::test]
    async fn deposit_or_withdraw_by_any_character_invalidates_shared_bank_snapshot() {
        use crate::client::MockGameClient;
        let handle = AccountHandle::new();
        let ma = MockGameClient::new(crate::client::character_at(0, 0));
        let mb = MockGameClient::new(crate::client::character_at(0, 0));
        ma.set_bank_items(vec![ItemStack { code: "copper_ore".into(), quantity: 3 }]);
        mb.set_bank_items(vec![ItemStack { code: "copper_ore".into(), quantity: 9 }]);
        let reads = |m: &MockGameClient| m.calls().iter().filter(|c| c.starts_with("get_bank_items")).count();
        // A lê (1ª vez); B, no mesmo período, usa o snapshot de A sem ler.
        let sa = handle.bank_items_snapshot(&ma, "a", 0).await;
        let sb = handle.bank_items_snapshot(&mb, "b", 0).await;
        assert_eq!((reads(&ma), reads(&mb)), (1, 0));
        assert_eq!((sa.len(), sa[0].quantity), (sb.len(), sb[0].quantity));
        assert_eq!(sb[0].quantity, 3);
        // B depositou/sacou: o snapshot fica inválido para TODOS — o próximo a pedir relê.
        handle.with(|s| s.invalidate_bank_items()).await;
        let sa2 = handle.bank_items_snapshot(&mb, "a", 1).await;
        assert_eq!(reads(&mb), 1);
        assert_eq!(sa2[0].quantity, 9);
        let _ = handle.bank_items_snapshot(&ma, "b", 1).await;
        assert_eq!(reads(&ma), 1, "já relido: ninguém lê de novo no período");
        // Período vencido (tick da conta ≥ leitura + BANK_SNAPSHOT_TICKS): relê.
        let _ = handle.bank_items_snapshot(&ma, "a", 1 + BANK_SNAPSHOT_TICKS).await;
        assert_eq!(reads(&ma), 2);
    }

    #[test]
    fn bank_snapshot_read_that_overlaps_an_invalidation_stays_dirty() {
        let mut a = AccountState::default();
        let (claim, ver) = a.begin_bank_read(0).expect("nunca lido: vencido");
        assert!(a.begin_bank_read(0).is_none(), "um leitor por vez");
        // Depósito de outro personagem DURANTE a leitura: o resultado pode ser anterior a ele.
        a.invalidate_bank_items();
        a.apply_bank_read(Ok(vec![ItemStack { code: "x".into(), quantity: 1 }]), ver);
        drop(claim);
        assert_eq!(a.bank_items().len(), 1, "aplica o que leu (melhor que nada)");
        assert!(a.begin_bank_read(0).is_some(), "mas continua sujo: relê já");
    }

    #[tokio::test(start_paused = true)]
    async fn bank_full_logged_once_per_ten_minutes_account_wide() {
        let mut a = AccountState::default();
        let t0 = tokio::time::Instant::now();
        assert_eq!(a.note_bank_full(t0), Some(0));
        assert_eq!(a.note_bank_full(t0 + std::time::Duration::from_secs(599)), None, "outro personagem, mesma janela");
        assert!(a.note_bank_full(t0 + BANK_FULL_LOG_EVERY).is_some());
    }

    #[test]
    fn producer_skips_are_visible_to_requesters() {
        let mut b = RequestBoard::default();
        b.note_skip("sword", "smith", None);
        b.note_skip("ring", "smith", Some(20));
        let v = b.view("fighter", 10);
        assert!(v.skipped.contains(&("sword".into(), "smith".into())));
        assert!(v.skipped.contains(&("ring".into(), "smith".into())));
        assert!(!b.view("fighter", 20).skipped.contains(&("ring".into(), "smith".into())), "janela passou");
        b.forget_character("smith");
        assert!(b.view("fighter", 0).skipped.is_empty());
    }

    // --- conquistas (slice 6): catálogo e progresso compartilhados ---

    fn achievement(code: &str) -> Achievement {
        Achievement { code: code.into(), name: code.into(), points: 1, objectives: Vec::new() }
    }

    fn account_achievement(code: &str, progress: i32) -> AccountAchievement {
        AccountAchievement { code: code.into(), name: code.into(), points: 1, completed_at: None,
            objectives: vec![AccountObjective { type_: "combat_kill".into(), target: Some("chicken".into()), progress, total: 100 }] }
    }

    fn achievement_mock() -> MockGameClient {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_achievements(vec![achievement("a1")]);
        mock.set_account_achievements(vec![account_achievement("a1", 7)]);
        mock
    }

    fn n_calls(mock: &MockGameClient, call: &str) -> usize {
        mock.achievement_calls().iter().filter(|c| c.as_str() == call).count()
    }

    const PROGRESS_CALL: &str = "get_account_achievements(acc)";

    #[test]
    fn newly_completed_achievement_is_announced_once_and_not_on_first_load() {
        use protocol::EventPayload;
        let t = crate::telemetry::Telemetry::enabled(&[]);
        let earned = || -> Vec<(String, u32)> {
            t.snapshot().unwrap().recent_events.iter().filter_map(|e| match &e.payload {
                EventPayload::AchievementEarned { code, points } => Some((code.clone(), *points)),
                _ => None,
            }).collect()
        };
        let done = |code: &str| AccountAchievement { completed_at: Some("2026-11-28T00:00:00Z".into()), ..account_achievement(code, 100) };
        let mut cat = vec![achievement("old"), achievement("a1"), achievement("a2")];
        cat[1].points = 7;
        let mut a = AccountState::default();
        // 1ª carga: "old" já vinha concluída — não é novidade.
        a.apply_progress_read(Some(Ok(cat)), Some(Ok(vec![done("old"), account_achievement("a1", 7), account_achievement("a2", 0)])), false, &t);
        assert!(earned().is_empty());
        // a1 concluída agora: anunciada 1x, com os pontos do catálogo.
        a.apply_progress_read(None, Some(Ok(vec![done("old"), done("a1"), account_achievement("a2", 0)])), false, &t);
        assert_eq!(earned(), vec![("a1".to_string(), 7)]);
        // Mesma leitura de novo (e uma falha no meio): nada repetido.
        a.apply_progress_read(None, Some(Err(crate::client::network_error())), false, &t);
        a.apply_progress_read(None, Some(Ok(vec![done("old"), done("a1"), account_achievement("a2", 0)])), false, &t);
        assert_eq!(earned().len(), 1);
    }

    #[tokio::test]
    async fn progress_is_refreshed_once_per_period_across_characters() {
        let h = AccountHandle::new();
        let mock = achievement_mock();
        for t in 0..PLAN_REFRESH_TICKS {
            for who in ["a", "b", "c"] { h.refresh_achievements(&mock, who, t, "acc").await; }
        }
        assert_eq!(n_calls(&mock, "get_achievements"), 1);
        assert_eq!(n_calls(&mock, PROGRESS_CALL), 1);
        let (cat, prog) = h.with(|a| (a.achievements.clone(), a.progress.clone())).await;
        assert_eq!(cat[0].code, "a1");
        assert_eq!(prog[0].objectives[0].progress, 7);

        mock.set_account_achievements(vec![account_achievement("a1", 9)]);
        for who in ["a", "b", "c"] { h.refresh_achievements(&mock, who, PLAN_REFRESH_TICKS, "acc").await; }
        assert_eq!(n_calls(&mock, "get_achievements"), 1, "catálogo: 1x por processo");
        assert_eq!(n_calls(&mock, PROGRESS_CALL), 2);
        assert_eq!(h.with(|a| a.progress[0].objectives[0].progress).await, 9);
    }

    #[tokio::test(start_paused = true)]
    async fn only_one_character_reads_progress_and_the_others_do_not_wait() {
        let h = AccountHandle::new();
        let mock = achievement_mock();
        mock.set_achievement_delay(std::time::Duration::from_secs(5));
        let start = tokio::time::Instant::now();
        let other = async {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let t0 = tokio::time::Instant::now();
            // Mesmo com o período vencido de novo, a leitura em voo faz o outro pular.
            h.refresh_achievements(&mock, "b", 0, "acc").await;
            h.refresh_achievements(&mock, "b", PLAN_REFRESH_TICKS, "acc").await;
            // O lock não está preso durante o HTTP.
            h.with(|a| a.account_tick()).await;
            assert_eq!(t0.elapsed(), std::time::Duration::ZERO);
        };
        tokio::join!(h.refresh_achievements(&mock, "a", 0, "acc"), other);
        assert!(start.elapsed() >= std::time::Duration::from_secs(5));
        assert_eq!(n_calls(&mock, PROGRESS_CALL), 1);
    }

    #[tokio::test]
    async fn progress_failure_keeps_previous_and_retries_next_period() {
        let h = AccountHandle::new();
        let mock = achievement_mock();
        mock.fail_achievement_reads(true);
        h.refresh_achievements(&mock, "a", 0, "acc").await;
        assert!(h.with(|a| a.achievements.is_empty() && a.progress.is_empty()).await);
        h.refresh_achievements(&mock, "a", 1, "acc").await;
        assert_eq!(n_calls(&mock, "get_achievements"), 1, "falha não martela a API");

        mock.fail_achievement_reads(false);
        h.refresh_achievements(&mock, "a", PLAN_REFRESH_TICKS, "acc").await;
        assert_eq!(h.with(|a| (a.achievements.len(), a.progress.len())).await, (1, 1), "flag solta e catálogo relido");

        mock.fail_achievement_reads(true);
        h.refresh_achievements(&mock, "a", 2 * PLAN_REFRESH_TICKS, "acc").await;
        assert_eq!(h.with(|a| a.progress.len()).await, 1, "mantém o anterior");
    }

    #[tokio::test(start_paused = true)]
    async fn hung_progress_read_times_out_and_releases_the_claim() {
        let h = AccountHandle::new();
        let mock = achievement_mock();
        mock.set_achievement_delay(std::time::Duration::from_secs(100_000));
        let start = tokio::time::Instant::now();
        h.refresh_achievements(&mock, "a", 0, "acc").await;
        assert!(start.elapsed() < std::time::Duration::from_secs(100), "{:?}", start.elapsed());
        mock.set_achievement_delay(std::time::Duration::ZERO);
        h.refresh_achievements(&mock, "a", PLAN_REFRESH_TICKS, "acc").await;
        assert_eq!(h.with(|a| a.progress.len()).await, 1);
    }

    #[tokio::test]
    async fn early_progress_read_runs_before_the_period_once() {
        // Task 6: meta contada localmente zerada → leitura de progresso já (o plano refaz na geração nova).
        let h = AccountHandle::new();
        let mock = achievement_mock();
        h.refresh_achievements(&mock, "a", 0, "acc").await;
        h.refresh_achievements(&mock, "a", 1, "acc").await;
        assert_eq!(n_calls(&mock, PROGRESS_CALL), 1);
        h.with(|a| a.request_progress_read()).await;
        h.refresh_achievements(&mock, "a", 2, "acc").await;
        assert_eq!(n_calls(&mock, PROGRESS_CALL), 2);
        h.refresh_achievements(&mock, "a", 3, "acc").await;
        assert_eq!(n_calls(&mock, PROGRESS_CALL), 2, "volta à cadência normal");
    }

    #[tokio::test]
    async fn goal_units_are_shared_across_characters_per_generation() {
        // Dois Fighters na mesma meta de kill: as vitórias de ambos abatem os MESMOS restantes.
        let h = AccountHandle::new();
        h.with(|a| { a.add_goal_units("ach:x:0", 3, 2); a.add_goal_units("ach:x:0", 3, 1); }).await;
        assert_eq!(h.with(|a| a.goal_units("ach:x:0", 3)).await, 3);
        assert_eq!(h.with(|a| a.goal_units("ach:y:0", 3)).await, 0);
        // Progresso novo já inclui as unidades: a contagem zera.
        assert_eq!(h.with(|a| a.goal_units("ach:x:0", 4)).await, 0);
        h.with(|a| a.add_goal_units("ach:x:0", 4, 1)).await;
        assert_eq!(h.with(|a| a.goal_units("ach:x:0", 4)).await, 1);
    }

    #[tokio::test]
    async fn unknown_account_reads_nothing() {
        let h = AccountHandle::new();
        let mock = achievement_mock();
        h.refresh_achievements(&mock, "a", 0, "").await;
        assert!(mock.achievement_calls().is_empty());
    }

    // --- planejador compartilhado (slice 6, Task 4) ---

    fn plan_world() -> crate::world::knowledge::Knowledge {
        use crate::world::models::{DropRate, MapContent, MapInteractions, MapTile, Monster, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) } };
        crate::world::knowledge::Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(2, 0, "resource", "copper_rocks"), tile(5, 5, "bank", "bank")],
            vec![Monster { critical_strike: 0, initiative: 0, effects: vec![], code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
                attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0, res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
                min_gold: 0, max_gold: 0, drops: vec![] }],
            vec![],
        )
    }
    fn plan_char(name: &str) -> crate::models::Character {
        let mut c = character_at(0, 0);
        c.name = name.into();
        c.attack_earth = 60;
        c.mining_level = 1;
        c.account = "acc".into();
        c
    }
    fn plan_achievements() -> Vec<Achievement> {
        use crate::world::models::Objective;
        vec![
            Achievement { code: "chickens".into(), name: "chickens".into(), points: 2,
                objectives: vec![Objective { type_: "combat_kill".into(), target: Some("chicken".into()), total: 20 }] },
            Achievement { code: "ores".into(), name: "ores".into(), points: 1,
                objectives: vec![Objective { type_: "gathering".into(), target: Some("copper_ore".into()), total: 50 }] },
        ]
    }
    fn plan_progress(chickens: i32) -> Vec<AccountAchievement> {
        let one = |code: &str, t: &str, target: &str, progress: i32, total: i32| AccountAchievement {
            code: code.into(), name: code.into(), points: 1, completed_at: None,
            objectives: vec![AccountObjective { type_: t.into(), target: Some(target.into()), progress, total }] };
        vec![one("chickens", "combat_kill", "chicken", chickens, 20), one("ores", "gathering", "copper_ore", 0, 50)]
    }
    fn plan_mock(chickens: i32) -> MockGameClient {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_achievements(plan_achievements());
        mock.set_account_achievements(plan_progress(chickens));
        mock
    }
    // Um tick de `who`: publica o personagem, lê o progresso se vencido, refaz o plano se vencido.
    async fn plan_tick(h: &AccountHandle, mock: &MockGameClient, k: &crate::world::knowledge::Knowledge, who: &str, t: usize) {
        let c = plan_char(who);
        h.with(|a| { a.observe_tick(who, t); a.publish_character(&c); }).await;
        h.refresh_achievements(mock, who, t, "acc").await;
        h.refresh_plan(k, who, t).await;
    }

    #[tokio::test]
    async fn planner_computed_once_per_period_across_three_characters() {
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..PLAN_REFRESH_TICKS {
            for who in ["a", "b", "c"] { plan_tick(&h, &mock, &k, who, t).await; }
        }
        assert_eq!(h.with(|a| a.plans_run()).await, 1, "1 plano por período, por TODOS os personagens");
        let now = h.with(|a| a.account_tick()).await;
        for who in ["a", "b", "c"] {
            let g = h.with(|a| a.goal_for(who, now)).await.unwrap_or_else(|| panic!("{who} sem meta"));
            assert!(g.remaining > 0);
            assert!(g.seconds > 0.0);
            let value = h.with(|a| a.choices.get(who).map(|c| c.value)).await;
            assert_eq!(value, Some(g.goal.value), "apply_plan guarda o porquê junto da meta");
        }
        // Período seguinte: novo progresso → exatamente mais um plano.
        for t in PLAN_REFRESH_TICKS..PLAN_REFRESH_TICKS + 5 {
            for who in ["a", "b", "c"] { plan_tick(&h, &mock, &k, who, t).await; }
        }
        assert_eq!(h.with(|a| a.plans_run()).await, 2);
    }

    #[tokio::test]
    async fn plan_and_goal_views_reach_the_telemetry() {
        let t = Telemetry::enabled(&[("a".into(), "fighter".into())]);
        let (h, mock, k) = (AccountHandle::with_telemetry(t.clone()), plan_mock(0), plan_world());
        for tick in 0..2 { plan_tick(&h, &mock, &k, "a", tick).await; }
        let planner = t.snapshot().unwrap().planner;
        assert!(!planner.ranked.is_empty());
        assert!(planner.ranked.iter().any(|r| r.assigned_to == ["a".to_string()]));
        assert_eq!(planner.next_refresh_tick, PLAN_REFRESH_TICKS as f64, "progresso lido no tick 0");

        let now = h.with(|a| a.account_tick()).await;
        let g = h.with(|a| a.goal_for("a", now)).await.unwrap();
        let (goal, acct) = h.with(|a| a.telemetry_views("a", Some(&g), 0, "acc", now_utc())).await;
        let goal = goal.unwrap();
        assert_eq!(goal.achievement, g.goal.achievement);
        assert!(goal.total > 0 && goal.why.is_some(), "{goal:?}");
        assert_eq!((acct.account.as_str(), acct.daily_cap), ("acc", DAILY_SPEND_CAP));
        assert!(acct.points_total > 0);

        h.publish_views("a", Some(&g), 0, "acc", now_utc()).await;
        let snap = t.snapshot().unwrap();
        assert_eq!(snap.characters[0].goal.as_ref().map(|v| v.achievement.as_str()), Some(g.goal.achievement.as_str()));
        assert_eq!(snap.account, acct);
        // Sem telemetria ligada, nem trava a conta para montar as vistas.
        AccountHandle::new().publish_views("a", Some(&g), 0, "acc", now_utc()).await;
    }

    fn now_utc() -> DateTime<Utc> { Utc.with_ymd_and_hms(2026, 11, 28, 12, 0, 0).unwrap() }

    #[test]
    fn points_today_counts_only_achievements_completed_today_utc() {
        let done = |code: &str, at: &str| AccountAchievement { completed_at: Some(at.into()), ..account_achievement(code, 100) };
        let mut cat = vec![achievement("today"), achievement("yesterday"), achievement("broken")];
        (cat[0].points, cat[1].points, cat[2].points) = (5, 7, 11);
        let mut a = AccountState::default();
        let progress = vec![
            done("today", "2026-11-28T23:59:00Z"),
            done("yesterday", "2026-11-27T23:59:00Z"),
            done("broken", "sim"),
        ];
        a.apply_progress_read(Some(Ok(cat)), Some(Ok(progress)), false, &Telemetry::disabled());
        let (_, view) = a.telemetry_views("a", None, 0, "acc", now_utc());
        assert_eq!((view.points_today, view.points_earned), (5, 23));
    }

    #[tokio::test]
    async fn no_achievement_data_means_no_plan_and_no_goals() {
        let (h, k) = (AccountHandle::new(), plan_world());
        let mock = MockGameClient::new(character_at(0, 0)); // catálogo e progresso vazios
        for t in 0..5 {
            for who in ["a", "b"] { plan_tick(&h, &mock, &k, who, t).await; }
        }
        assert_eq!(h.with(|a| a.plans_run()).await, 0);
        assert!(h.with(|a| a.goal_for("a", 4)).await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn measured_progress_between_reads_calibrates_the_rates() {
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..3 { plan_tick(&h, &mock, &k, "a", t).await; }
        assert_eq!(h.with(|a| a.rates().clone()).await, crate::planner::cost::RateTable::default());
        let kind = h.with(|a| a.goal_for("a", 2)).await.unwrap().goal;
        assert_eq!(kind.achievement, "chickens");
        // 1 chicken em 1 h: muito mais lento que o estimado → multiplicador de combat_kill sobe.
        tokio::time::advance(std::time::Duration::from_secs(3600)).await;
        mock.set_account_achievements(plan_progress(1));
        h.refresh_achievements(&mock, "a", PLAN_REFRESH_TICKS, "acc").await;
        let m = h.with(|a| a.rates().multiplier("combat_kill")).await;
        assert!((m - 1.9).abs() < 1e-9, "1 × 0.7 + 4 (teto) × 0.3 = {m}");
        // O plano seguinte usa o multiplicador: o objetivo restante custa mais por unidade.
        let before = h.with(|a| a.goal_for("a", PLAN_REFRESH_TICKS as u64)).await.unwrap();
        h.refresh_plan(&k, "a", PLAN_REFRESH_TICKS).await;
        let after = h.with(|a| a.goal_for("a", PLAN_REFRESH_TICKS as u64)).await.unwrap();
        assert!(after.seconds / after.remaining as f64 > 1.5 * before.seconds / before.remaining as f64,
            "{after:?} vs {before:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn goal_assigned_mid_window_is_not_measured() {
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..3 { plan_tick(&h, &mock, &k, "a", t).await; }
        let g = h.with(|a| a.goal_for("a", 2)).await.unwrap().goal;
        assert_eq!(g.achievement, "chickens");
        // Pula a meta no meio da janela: o replanejamento dá "ores", que não valeu a janela toda.
        h.with(|a| a.skip_goal("a", g, 500)).await;
        plan_tick(&h, &mock, &k, "a", 3).await;
        assert_eq!(h.with(|a| a.goal_for("a", 3)).await.unwrap().goal.achievement, "ores");
        tokio::time::advance(std::time::Duration::from_secs(3600)).await;
        h.refresh_achievements(&mock, "a", PLAN_REFRESH_TICKS, "acc").await;
        assert_eq!(h.with(|a| a.rates().clone()).await, crate::planner::cost::RateTable::default());
    }

    #[tokio::test]
    async fn completed_objective_stops_after_progress_refresh() {
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..3 { plan_tick(&h, &mock, &k, "a", t).await; }
        let g = h.with(|a| a.goal_for("a", 2)).await.unwrap();
        assert_eq!(g.goal.achievement, "chickens");
        // O objetivo foi cumprido (por qualquer personagem da conta): no próximo período a meta some.
        mock.set_account_achievements(plan_progress(20));
        for t in 3..PLAN_REFRESH_TICKS + 2 { plan_tick(&h, &mock, &k, "a", t).await; }
        let now = h.with(|a| a.account_tick()).await;
        let g = h.with(|a| a.goal_for("a", now)).await.unwrap();
        assert_eq!(g.goal.achievement, "ores", "chickens cumprida → próxima meta");
    }

    #[tokio::test]
    async fn skipped_goal_is_hidden_and_triggers_a_replan_without_it() {
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..3 { plan_tick(&h, &mock, &k, "a", t).await; }
        let g = h.with(|a| a.goal_for("a", 2)).await.unwrap().goal;
        h.with(|a| a.skip_goal("a", g.clone(), 2 + 50)).await;
        assert!(h.with(|a| a.goal_for("a", 2)).await.is_none(), "pulada: some na hora");
        let runs = h.with(|a| a.plans_run()).await;
        plan_tick(&h, &mock, &k, "a", 3).await;
        assert_eq!(h.with(|a| a.plans_run()).await, runs + 1, "pulo pede um replanejamento");
        let other = h.with(|a| a.goal_for("a", 3)).await.unwrap().goal;
        assert_ne!(other.achievement, g.achievement, "o replanejamento não devolve a meta pulada");
        // A janela acaba: o pulo expira (nada permanente).
        assert!(!h.with(|a| a.goal_skipped("a", &g, 52)).await);
    }

    #[tokio::test]
    async fn requested_replan_runs_once_on_the_same_progress() {
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..3 { plan_tick(&h, &mock, &k, "a", t).await; }
        let runs = h.with(|a| a.plans_run()).await;
        h.with(|a| a.request_replan()).await;
        plan_tick(&h, &mock, &k, "a", 3).await;
        plan_tick(&h, &mock, &k, "a", 4).await;
        assert_eq!(h.with(|a| a.plans_run()).await, runs + 1, "um pedido → exatamente um plano");
    }

    #[tokio::test]
    async fn replan_without_fresh_progress_keeps_the_goal_generation() {
        // Review final, I1: o pulo de OUTRO personagem replaneja sobre o MESMO progresso; a geração
        // da meta (que zera as unidades contadas localmente) só muda com progresso novo.
        let (h, mock, k) = (AccountHandle::new(), plan_mock(0), plan_world());
        for t in 0..3 { for who in ["a", "b"] { plan_tick(&h, &mock, &k, who, t).await; } }
        let before = h.with(|a| a.goal_for("a", 2)).await.unwrap();
        let gb = h.with(|a| a.goal_for("b", 2)).await.unwrap().goal;
        h.with(|a| a.skip_goal("b", gb, 2 + 50)).await;
        let runs = h.with(|a| a.plans_run()).await;
        for who in ["a", "b"] { plan_tick(&h, &mock, &k, who, 3).await; }
        assert_eq!(h.with(|a| a.plans_run()).await, runs + 1, "o pulo replanejou");
        let after = h.with(|a| a.goal_for("a", 3)).await.unwrap();
        assert_eq!(after.generation, before.generation, "mesmo progresso → mesma geração (contagem local mantida)");
        // Progresso novo → geração nova.
        for t in PLAN_REFRESH_TICKS..PLAN_REFRESH_TICKS + 2 { for who in ["a", "b"] { plan_tick(&h, &mock, &k, who, t).await; } }
        let now = h.with(|a| a.account_tick()).await;
        assert_ne!(h.with(|a| a.goal_for("a", now)).await.unwrap().generation, before.generation);
    }
}

