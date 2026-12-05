//! Tipos do fio entre o bot e a UI: só dados, sem lógica e sem tokio.
//!
//! Inteiros são sempre `i32`/`u32`/`f64`, nunca `u64`/`i64`: no TypeScript estes
//! virariam `bigint`, que o `JSON.parse` não produz. Contadores que só crescem
//! (`seq`, `tick`, `generation`) usam `f64`, exato até 2^53.
//!
//! Depois de mudar um tipo, regenere os bindings com
//! `UPDATE_BINDINGS=1 cargo test -p artifactsmmo-protocol`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// PERF: todos os textos são `String` própria, então montar um snapshot clona cada
// nome e código. `Arc<str>` ou `Cow<'static, str>` evitariam as cópias, mas o
// volume é pequeno frente ao cooldown do jogo e `String` mantém o fio simples.

/// Versão do protocolo anunciada no `Hello`.
pub const PROTOCOL_VERSION: u32 = 9;

/// Mensagem do bot para a UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type")]
pub enum ServerMessage {
    Hello(Hello),
    // `Box` para o enum não ter o tamanho do snapshot em toda mensagem.
    Snapshot(Box<Snapshot>),
    // PERF: `Event` (com `EventPayload`) é a maior variante inline; as cargas
    // grandes já estão em `Box`, o resto não compensa a alocação extra.
    Event(Event),
}

/// Mensagem da UI para o bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type")]
pub enum ClientMessage {
    Resync,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Hello {
    pub protocol_version: u32,
    pub bot_version: String,
    pub started_at: String,
    pub server_time: String,
}

/// Estado completo num instante; `seq` é o último evento já refletido.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Snapshot {
    pub seq: f64,
    pub account: AccountView,
    pub characters: Vec<CharacterView>,
    pub planner: PlannerView,
    pub health: HealthView,
    pub control: ControlState,
    pub bot: BotView,
    pub economy: EconomyView,
    /// Estado da gravação do histórico; `None` = sem histórico.
    pub history: Option<HistoryStatus>,
    /// Só histórico de atividade (passos, logs, conquistas), do mais antigo ao mais novo. Os
    /// eventos de estado não entram aqui (o estado atual já está nos campos acima), então os
    /// `seq` têm buracos: não use esta lista para detectar evento perdido nem para reaplicar
    /// estado; o stream segue a partir de `Snapshot.seq`.
    pub recent_events: Vec<Event>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Event {
    pub seq: f64,
    pub at: String,
    pub payload: EventPayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind")]
pub enum EventPayload {
    CharacterUpdated {
        character: Box<CharacterView>,
    },
    AccountUpdated {
        account: AccountView,
    },
    PlanUpdated {
        planner: Box<PlannerView>,
    },
    HealthUpdated {
        health: HealthView,
    },
    ControlChanged {
        control: ControlState,
    },
    BotChanged {
        bot: BotView,
    },
    EconomyUpdated {
        economy: Box<EconomyView>,
    },
    HistoryChanged {
        status: Option<HistoryStatus>,
    },
    StepStarted {
        character: String,
        step: StepInfo,
    },
    StepFinished {
        character: String,
        step: StepInfo,
        ok: bool,
        /// `None` também em erro sem código da API.
        error_code: Option<u32>,
        message: Option<String>,
    },
    Log {
        character: Option<String>,
        line: String,
    },
    AchievementEarned {
        code: String,
        points: u32,
    },
    DecisionMade {
        character: String,
        decision: Box<DecisionView>,
    },
    DecisionFinished {
        character: String,
        id: f64,
        outcome: DecisionOutcome,
    },
}

/// Gravação do histórico em SQLite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HistoryStatus {
    Ok,
    /// A última gravação falhou, ou algum registro foi perdido desde o boot.
    Degraded,
    /// O banco não abriu.
    Unavailable,
}

/// Resposta de `GET /api/history`, já somada pelo bot. Instantes em ms desde a época.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HistoryView {
    pub from: f64,
    pub to: f64,
    /// Largura de cada intervalo: 1 h, ou 1 dia local na season.
    pub bucket_ms: f64,
    /// Fuso usado para alinhar os intervalos (somar ao UTC).
    pub tz_offset_ms: f64,
    pub details: HistoryDetails,
    pub xp: Vec<XpPoint>,
    pub errors: Vec<ErrorPoint>,
    /// Mudanças de nível; o nível que já valia no começo do período vem com `t == from`.
    pub levels: Vec<LevelPoint>,
    pub events: Vec<HistoryEvent>,
    pub drops: Vec<DropRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HistoryDetails {
    pub status: HistoryStatus,
    pub last_error: Option<String>,
    /// `None` = nada gravado desde o boot.
    pub last_write_at: Option<f64>,
    pub dropped: f64,
    pub size_bytes: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct XpPoint {
    /// Início do intervalo.
    pub t: f64,
    pub character: String,
    pub xp: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ErrorPoint {
    pub t: f64,
    /// `None` = erro sem código da API (rede, leitura da resposta).
    pub code: Option<u32>,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LevelPoint {
    pub t: f64,
    pub character: String,
    /// "" = nível do personagem.
    pub skill: String,
    pub level: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HistoryEvent {
    pub t: f64,
    pub character: String,
    /// "restart" ou "breaker_trip".
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DropRow {
    pub code: String,
    /// "fight" ou "gather".
    pub kind: String,
    /// Monstro ou recurso; `None` = tile sem alvo conhecido.
    pub source: Option<String>,
    pub quantity: f64,
    /// Ações bem-sucedidas naquela origem, com ou sem drop.
    pub actions: f64,
}

/// Aba Economia. `None` = ainda não lido (a UI mostra um traço, nunca zero).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct EconomyView {
    /// Última leitura do mercado que alimentou a vista.
    pub as_of: Option<String>,
    pub bank_gold: Option<i32>,
    pub hand_gold: Option<i32>,
    pub spent_today: i32,
    pub daily_cap: i32,
    pub bank_slots: Option<u32>,
    pub bank_slots_used: Option<u32>,
    pub next_expansion_cost: Option<i32>,
    pub sold_7d: i32,
    pub bought_7d: i32,
    /// Soma de preço × quantidade das ordens de venda abertas.
    pub listed_asking: f64,
    /// A mesma soma ao preço típico, só das ordens que têm preço típico.
    pub listed_typical: f64,
    /// Ordens fora de `listed_typical` por falta de vendas recentes.
    pub unpriced_orders: u32,
    /// Últimas 24 h, mais antigo → mais novo.
    pub gold_day: Vec<GoldPoint>,
    /// Toda a season, mais antigo → mais novo.
    pub gold_all: Vec<GoldPoint>,
    pub orders: Vec<OrderView>,
    /// Mais novo → mais antigo.
    pub trades: Vec<TradeView>,
    pub items: Vec<ItemTotals>,
    pub pending: Vec<PendingView>,
    pub merchants: Vec<MerchantView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GoldPoint {
    pub at: String,
    pub total: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct OrderView {
    pub id: String,
    pub code: String,
    pub quantity: i32,
    pub price: i32,
    pub rival: Option<i32>,
    pub typical: Option<f64>,
    pub created_at: String,
    pub overpriced: bool,
    pub undercut: bool,
    pub wont_cancel: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TradeKind {
    Sold,
    Bought,
    NpcSold,
    NpcBought,
    Cancelled,
    Withdrew,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TradeView {
    pub at: String,
    pub kind: TradeKind,
    pub code: Option<String>,
    pub quantity: i32,
    /// Por unidade.
    pub price: Option<i32>,
    pub total: i32,
    pub character: Option<String>,
    pub reason: Option<ReasonView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ReasonView {
    pub key: ReasonKey,
    pub item: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReasonKey {
    GearBuy,
    Purchase,
    Surplus,
    Undercut,
    Old,
    Withdraw,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ItemTotals {
    pub code: String,
    pub sold_qty: i32,
    pub sold_gold: i32,
    pub bought_qty: i32,
    pub bought_gold: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PendingView {
    pub id: String,
    pub source: String,
    pub description: String,
    pub gold: i32,
    pub items: Vec<ItemQty>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ItemQty {
    pub code: String,
    pub quantity: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MerchantView {
    pub code: String,
    pub expires_at: String,
}

/// De onde veio a ação: a disputa de scores da L1, a luta de prova ou uma espera forçada.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSource {
    #[default]
    Contest,
    Proof,
    Wait,
}

/// Uma opção que a L1 pontuou. `kind` é o nome estável do candidato (a UI traduz).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct OptionView {
    pub kind: String,
    pub target: String,
    pub score: f64,
    pub chosen: bool,
}

/// Um nó da cadeia (pré-ordem; `depth` dá a indentação). `kind` é estável (a UI traduz).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct ChainNode {
    pub depth: u32,
    pub kind: String,
    pub label: String,
    pub have: Option<i32>,
    pub need: Option<i32>,
    /// O nó em que a ação escolhida trabalha.
    pub active: bool,
    /// Pontos por hora da conquista (só no nó dela).
    pub rate: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DecisionOutcome {
    pub ok: bool,
    pub message: Option<String>,
}

/// O que um personagem decidiu num tick, como foi pontuado na hora.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct DecisionView {
    pub id: f64,
    pub tick: u32,
    pub at: String,
    pub label: String,
    pub source: DecisionSource,
    pub options: Vec<OptionView>,
    pub chain: Vec<ChainNode>,
    pub hp: i32,
    pub max_hp: i32,
    pub bag_used: i32,
    pub bag_max: i32,
    pub x: i32,
    pub y: i32,
    pub outcome: Option<DecisionOutcome>,
}

/// Estado da frota como um todo (o processo do bot pode estar no ar sem jogar).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BotRunState {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
}

/// Por que a frota terminou SEM o operador pedir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BotEndReason {
    /// Todos os personagens terminaram normalmente.
    Finished,
    /// Todos os personagens foram abandonados pelo supervisor.
    GaveUp,
    /// A própria execução da frota falhou (pânico).
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BotView {
    pub state: BotRunState,
    /// Quando entrou neste estado (RFC 3339).
    pub since: String,
    /// Só em `Stopped`, e só quando ninguém pediu a parada.
    pub ended: Option<BotEndReason>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct CharacterView {
    pub name: String,
    pub role: String,
    pub loaded: bool,
    pub level: i32,
    pub hp: i32,
    pub max_hp: i32,
    pub x: i32,
    pub y: i32,
    pub gold: i32,
    pub inventory_used: i32,
    pub inventory_max: i32,
    pub skills: Vec<SkillView>,
    pub equipment: Vec<EquipView>,
    pub cooldown: Option<CooldownView>,
    pub supervisor: SupervisorView,
    pub goal: Option<GoalView>,
    pub step: Option<StepInfo>,
    /// Motivo quando o personagem está travado sem progresso; `None` normal.
    pub stuck: Option<String>,
    /// Aparência (código do desenho no jogo); vazio até o personagem carregar.
    pub skin: String,
    /// Camada do mapa onde está (`overworld`, `underground`...).
    pub layer: String,
    /// Tile onde está; `None` sem desenho conhecido.
    pub tile: Option<TileView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TileView {
    pub skin: String,
    pub content: Option<TileContentView>,
}

/// O que há no tile: `kind` é o tipo da API (`monster`, `resource`, `bank`...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TileContentView {
    pub kind: String,
    pub code: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct SkillView {
    pub name: String,
    pub level: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct EquipView {
    pub slot: String,
    pub code: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct CooldownView {
    pub expires_at: String,
    pub total_seconds: u32,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct SupervisorView {
    pub state: RunState,
    pub restarts_last_hour: u32,
    pub next_restart_at: Option<String>,
    /// Por que não está rodando; `None` rodando ou terminado.
    pub reason: Option<SupervisorReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SupervisorReason {
    /// Sem nada a fazer: dorme e volta.
    Idle,
    /// Fim anormal: dorme o backoff antes de reiniciar.
    Failure,
    /// Teto de reinícios por hora batido.
    RestartCap,
    /// O personagem não existe na conta: parado de vez.
    NotFound,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    #[default]
    Running,
    Sleeping,
    Paused,
    GivenUp,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct StepInfo {
    pub tick: u32,
    pub kind: StepKind,
    pub label: String,
    pub decision: String,
    /// Item envolvido no passo (o primeiro, se for uma lista).
    pub item: Option<String>,
    /// Sentido de um passo de banco; `None` nos demais.
    pub flow: Option<BankFlow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BankFlow {
    Deposit,
    Withdraw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Fight,
    Gather,
    Craft,
    Bank,
    Move,
    Rest,
    Equip,
    Task,
    Market,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GoalSource {
    #[default]
    Auto,
    Pinned,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct GoalView {
    pub achievement: String,
    pub objective: u32,
    pub work: String,
    pub prerequisite: Option<String>,
    pub points: u32,
    pub done: i32,
    pub total: i32,
    /// `None` sem estimativa finita (igual a `RankedView.eta_seconds`).
    pub eta_seconds: Option<f64>,
    pub why: Option<GoalWhy>,
    pub source: GoalSource,
}

/// Por que este objetivo foi escolhido.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GoalWhy {
    pub points_per_hour: f64,
    pub runner_up: Option<RunnerUp>,
    pub decision: GoalDecision,
    pub sharers: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RunnerUp {
    pub achievement: String,
    pub points_per_hour: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GoalDecision {
    /// A melhor opção disponível.
    Best,
    /// Existe uma melhor, mas abaixo de `SWITCH_FACTOR`.
    Kept,
    /// Substituiu o objetivo anterior.
    Switched,
    /// As opções melhores estavam lotadas.
    SlotsTaken,
    /// Fixado pelo operador.
    Pinned,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct PlannerView {
    pub ranked: Vec<RankedView>,
    pub plan_ms: u32,
    pub generation: f64,
    pub next_refresh_tick: f64,
    /// Soma dos pontos/hora das conquistas com alguém designado (cada uma uma vez).
    pub planned_points_per_hour: f64,
    /// `planned_points_per_hour` dos últimos planos, do mais antigo ao mais novo.
    pub trend: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct RankedView {
    pub code: String,
    pub points: u32,
    pub points_per_hour: f64,
    pub eta_seconds: Option<f64>,
    pub assigned_to: Vec<String>,
    pub pinned_by: Vec<String>,
    pub blocked: Option<String>,
    pub objectives: Vec<ObjectiveView>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct ObjectiveView {
    pub index: u32,
    pub remaining: i32,
    pub total: i32,
    pub work: String,
    pub prerequisite: Option<String>,
    pub eta_seconds: Option<f64>,
    pub executors: Vec<String>,
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct AccountView {
    pub account: String,
    pub points_earned: u32,
    pub points_total: u32,
    /// Pontos concluídos no dia UTC corrente (o mesmo dia do teto de gasto).
    pub points_today: u32,
    pub bank_gold: i32,
    pub spent_today: i32,
    pub daily_cap: i32,
    pub tick: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct HealthView {
    pub errors_by_code: Vec<ErrorCount>,
    pub rate: Vec<RateView>,
    pub latency_ms: Option<u32>,
    /// Amostras periódicas (mais antiga → mais nova) para os gráficos de Saúde.
    pub samples: Vec<HealthSample>,
    /// Últimos disparos do circuit-breaker (mais antigo → mais novo).
    pub circuit_breaker_trips: Vec<CircuitBreakerTrip>,
    /// Total acumulado de disparos desde o início do bot.
    pub circuit_breaker_total: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HealthSample {
    pub at: String,
    pub rate: Vec<RateView>,
    pub latency_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct CircuitBreakerTrip {
    pub at: String,
    pub character: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ErrorCount {
    pub code: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct RateView {
    /// Id estável em ASCII (`"action"`, `"data"`), independente do rótulo dos logs.
    pub bucket: String,
    pub used: u32,
    pub limit: u32,
}

/// Estado de direção manual do operador (fixações, pulos e pausas ativas).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ControlState {
    pub pins: Vec<PinView>,
    pub skips: Vec<SkipView>,
    pub paused: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PinView {
    pub character: String,
    pub achievement: String,
    pub objective: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkipDuration {
    OneHour,
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SkipView {
    pub character: String,
    pub achievement: String,
    pub objective: u32,
    pub duration: SkipDuration,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PinRequest {
    pub character: String,
    pub achievement: String,
    pub objective: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct UnpinRequest {
    pub character: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SkipRequest {
    pub character: String,
    pub achievement: String,
    pub objective: u32,
    pub duration: SkipDuration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct UnskipRequest {
    pub character: String,
    pub achievement: String,
    pub objective: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CharacterRequest {
    pub character: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CommandResult {
    pub ok: bool,
    pub error: Option<CommandError>,
    pub control: ControlState,
}
