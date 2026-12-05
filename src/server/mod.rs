//! Servidor HTTP + WebSocket da UI: snapshot sob demanda e stream de eventos.
//!
//! Segurança: qualquer página aberta no navegador do usuário alcança `localhost`, e CORS não
//! protege WebSocket. Por isso toda rota passa por um guarda que recusa `Origin` fora da lista
//! (casamento exato) e, com bind em loopback, `Host` que não seja um nome de loopback (DNS
//! rebinding). A URL nunca é logada: no WebSocket ela carrega `?token=`.
//!
//! As rotas `/api/control/*` comandam o bot AO VIVO: além do guarda, exigem o Bearer antes de
//! olhar o corpo, só aceitam corpo JSON (o que força preflight num navegador) e com teto de tamanho.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use protocol::{HistoryDetails, HistoryView, CommandError, 
    CharacterRequest, ClientMessage, CommandResult, Hello, PROTOCOL_VERSION, PinRequest, ServerMessage, SkipRequest,
    Snapshot, UnpinRequest, UnskipRequest,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, MissedTickBehavior};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::brain::account::AccountHandle;
use crate::fleet::{BotSwitch, Refusal};
use crate::history::query::{self, Params, Range, Series};
use crate::history::store::StoreError;
use crate::history::{Details, Status};
use crate::telemetry::Telemetry;
use crate::world::knowledge::Knowledge;

/// Intervalo entre pings: detecta cliente morto sem depender do TCP keepalive.
const PING_EVERY: Duration = Duration::from_secs(20);
/// Envio mais lento que isso derruba a sessão (cliente travado ou rede parada).
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// No máximo uma reinscrição por sessão neste intervalo: `subscribe` clona o anel inteiro
/// segurando o lock dos produtores, então um cliente não pode forçá-la em laço.
const RESUBSCRIBE_EVERY: Duration = Duration::from_secs(1);
/// O cliente só manda `Resync`; nada legítimo chega perto disso.
const MAX_CLIENT_MESSAGE: usize = 4 * 1024;
/// Intervalo mínimo entre dois clones do estado no servidor inteiro (snapshot HTTP, conexão
/// WS, resync, lag): o limite por sessão sozinho não segura muitos clientes juntos.
const CLONE_EVERY: Duration = Duration::from_millis(200);
/// Sessões WS simultâneas; a UI usa uma, sobra folga para ui_watch e abas extras.
const MAX_SESSIONS: usize = 8;
/// Corpo máximo de um comando de controle; os pedidos reais têm menos de 200 bytes.
const MAX_CONTROL_BODY: usize = 16 * 1024;

pub const DEFAULT_ADDR: &str = "127.0.0.1:7878";
pub const DEFAULT_ORIGINS: [&str; 5] = [
    "http://localhost:5173",
    "http://127.0.0.1:5173",
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub addr: SocketAddr,
    pub token: Option<String>,
    pub extra_origins: Vec<String>,
}

impl ServerConfig {
    /// Err (texto para o log) se o endereço não for loopback e não houver token (vazio = sem).
    pub fn new(addr: &str, token: Option<String>, extra_origins: Vec<String>) -> Result<Self, String> {
        let addr: SocketAddr = addr.parse().map_err(|e| format!("endereço inválido {addr:?}: {e}"))?;
        let token = token.filter(|t| !t.is_empty());
        if !addr.ip().is_loopback() && token.is_none() {
            return Err(format!("bind em {addr} não é loopback e exige ARTIFACTSMMO_UI_TOKEN"));
        }
        let extra_origins: Vec<String> =
            extra_origins.into_iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
        // Validado aqui para o `CorsLayer` não ter de descartar nada calado depois.
        if let Some(bad) = extra_origins.iter().find(|o| HeaderValue::from_str(o).is_err()) {
            return Err(format!("origem inválida {bad:?}"));
        }
        Ok(Self { addr, token, extra_origins })
    }

    fn origins(&self) -> Vec<String> {
        DEFAULT_ORIGINS.iter().map(|o| o.to_string()).chain(self.extra_origins.iter().cloned()).collect()
    }
}

struct AppState {
    telemetry: Telemetry,
    token: Option<String>,
    // PERF: busca linear numa lista de ~5 strings por requisição; um `HashSet` só pagaria
    // com dezenas de origens.
    origins: Vec<String>,
    loopback: bool,
    started_at: String,
    clone_gate: CloneGate,
    sessions: Arc<Semaphore>,
    /// None = servidor sem conta (só observação): o controle responde 503.
    control: Option<ControlDeps>,
    /// Um comando por vez: a validação do pin e a aplicação não se intercalam com outro comando.
    // PERF: comandos são manuais e raros; a fila também limita uma rajada de `replan` (cálculo
    // síncrono) a UMA thread do runtime, sem roubar as outras dos loops dos personagens.
    command_gate: Arc<Mutex<()>>,
    // Uma consulta ao histórico por vez.
    // PERF: pedidos repetidos esperam em vez de empilhar varreduras do banco em threads.
    history_gate: Arc<Semaphore>,
}

/// Porta única para tudo que clona o estado: no máximo um clone a cada CLONE_EVERY, e quem
/// chega antes espera (assíncrono, sem ocupar thread). O clone em si segura o lock dos
/// produtores; sem esta porta, requisições hostis o repetiriam em laço.
struct CloneGate {
    // Mutex do tokio: é segurado através do `sleep`, enfileirando os chamadores em ordem.
    next: Mutex<Instant>,
}

impl CloneGate {
    fn new() -> Self {
        Self { next: Mutex::new(Instant::now()) }
    }

    async fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        let mut next = self.next.lock().await;
        tokio::time::sleep_until(*next).await;
        let out = f();
        // Contado do fim do clone: um clone lento não encurta o intervalo do seguinte.
        *next = Instant::now() + CLONE_EVERY;
        out
    }
}

pub fn router(t: Telemetry, cfg: &ServerConfig, started_at: String, control: Option<ControlDeps>) -> axum::Router {
    let origins = cfg.origins();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins.iter().filter_map(|o| HeaderValue::from_str(o).ok())))
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    let state = Arc::new(AppState {
        telemetry: t,
        token: cfg.token.clone(),
        origins,
        loopback: cfg.addr.ip().is_loopback(),
        started_at,
        clone_gate: CloneGate::new(),
        sessions: Arc::new(Semaphore::new(MAX_SESSIONS)),
        control,
        command_gate: Arc::default(),
        history_gate: Arc::new(Semaphore::new(1)),
    });
    // `route_layer`: o Bearer é conferido antes de o corpo ser lido, e só nas rotas que existem.
    let control_routes = Router::new()
        .route("/api/control/pin", post(pin))
        .route("/api/control/unpin", post(unpin))
        .route("/api/control/skip", post(skip))
        .route("/api/control/unskip", post(unskip))
        .route("/api/control/pause", post(pause))
        .route("/api/control/resume", post(resume))
        .route("/api/control/auto", post(auto))
        .route("/api/control/replan", post(replan))
        .route("/api/control/start", post(start_bot))
        .route("/api/control/stop", post(stop_bot))
        .route_layer(DefaultBodyLimit::max(MAX_CONTROL_BODY))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_bearer));
    // A última camada adicionada é a mais externa: o guarda roda antes do CORS, então nem o
    // preflight de uma origem estranha é respondido. O token não vai no guarda porque o
    // preflight (OPTIONS) não carrega `Authorization`: snapshot e WS o conferem no handler, e as
    // rotas de controle no `route_layer` acima.
    Router::new()
        .route("/api/health", get(health))
        .route("/api/snapshot", get(snapshot))
        .route("/api/decisions", get(decisions))
        .route("/api/history", get(history))
        .route("/api/ws", get(ws))
        .merge(control_routes)
        .layer(cors)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

/// O que as rotas de controle precisam: a conta (que recebe os comandos), o mundo e o
/// interruptor da frota.
pub type ControlDeps = (AccountHandle, Arc<Knowledge>, BotSwitch);

/// Faz o bind e serve em uma task. Err (texto) se o bind falhar.
pub async fn start(
    t: Telemetry,
    cfg: ServerConfig,
    control: Option<ControlDeps>,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), String> {
    let listener =
        tokio::net::TcpListener::bind(cfg.addr).await.map_err(|e| format!("bind em {} falhou: {e}", cfg.addr))?;
    let addr = listener.local_addr().map_err(|e| format!("endereço local indisponível: {e}"))?;
    // Só aviso: em loopback o token segue opcional.
    if cfg.token.is_none() {
        tracing::warn!(
            event = "ui",
            "ui: controle sem token — qualquer processo local comanda o bot; defina ARTIFACTSMMO_UI_TOKEN no .env"
        );
    }
    let app = router(t, &cfg, chrono::Utc::now().to_rfc3339(), control);
    let handle = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(event = "ui", error = %e, "ui: servidor parou: {e}");
        }
    });
    Ok((addr, handle))
}

/// Origem e host, para todas as rotas.
async fn guard(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    if let Some(origin) = headers.get(header::ORIGIN) {
        // Bytes crus contra a lista: sem normalizar, sem prefixo, "null" nunca casa.
        if !state.origins.iter().any(|o| o.as_bytes() == origin.as_bytes()) {
            return StatusCode::FORBIDDEN.into_response();
        }
    } else if is_cross_site_fetch(headers) {
        // Sem `Origin` mas o navegador diz que veio de outro site: `<img>`, `no-cors` e afins.
        // Com origem permitida (Vite, Tauri) a requisição é legítima mesmo sendo cross/same-site.
        return StatusCode::FORBIDDEN.into_response();
    }
    if state.loopback && !headers.get(header::HOST).is_some_and(is_loopback_host) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// `Sec-Fetch-Site` de outro site. Ausente (curl, ferramentas), `same-origin` e `none` passam.
fn is_cross_site_fetch(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .map(HeaderValue::as_bytes)
        .is_some_and(|v| v.eq_ignore_ascii_case(b"cross-site") || v.eq_ignore_ascii_case(b"same-site"))
}

/// `localhost`, `127.0.0.1` ou `[::1]`, com qualquer porta (ou nenhuma).
fn is_loopback_host(value: &HeaderValue) -> bool {
    let Ok(host) = value.to_str() else { return false };
    let name = match host.rsplit_once(':') {
        // IPv6 sem porta termina em `]`; aí o `:` é do endereço, não da porta.
        Some((name, port)) if !port.contains(']') => {
            if !port.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            name
        }
        _ => host,
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "[::1]"
}

/// Comparação em tempo constante no conteúdo: não vaza por timing quantos bytes acertaram.
fn token_eq(given: &str, expected: &str) -> bool {
    let (a, b) = (given.as_bytes(), expected.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn authorized(state: &AppState, given: Option<&str>) -> bool {
    match &state.token {
        None => true,
        Some(expected) => given.is_some_and(|g| token_eq(g, expected)),
    }
}

// Sempre 200 com `ok: true`: o bot joga sem o banco, e o app usa esta rota para diagnosticar a
// conexão. Sem autenticação, então só o estado: nada de mensagem, caminho ou contagem.
async fn health(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let mut body = serde_json::json!({"ok": true, "protocol_version": PROTOCOL_VERSION});
    if let Some(status) = state.control.as_ref().and_then(|(account, _, _)| account.history().status()) {
        body["history"] = status.as_str().into();
    }
    Json(body)
}

/// Token do cabeçalho `Authorization: Bearer`.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        // O esquema é case-insensitive (RFC 9110); o token, não.
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim_start_matches(' '))
}

async fn snapshot(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authorized(&state, bearer(&headers)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match state.clone_gate.run(|| state.telemetry.snapshot()).await {
        Some(snap) => Json(snap).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn require_bearer(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    if !authorized(&state, bearer(req.headers())) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

/// Executa um comando na conta e devolve o `CommandResult` (recusa de regra = 200 com `ok:false`).
///
/// O comando roda numa task própria: se o cliente desconectar, o axum descarta o future do
/// handler, e um comando cortado no meio ficaria aplicado em memória sem persistir nem replanejar.
// PERF: um `spawn` e dois clones de `Arc` por comando manual; irrelevante.
async fn command<F, Fut>(state: &AppState, run: F) -> Response
where
    F: FnOnce(AccountHandle, Arc<Knowledge>) -> Fut + Send + 'static,
    Fut: Future<Output = CommandResult> + Send,
{
    let Some((account, knowledge, _)) = state.control.clone() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let gate = state.command_gate.clone();
    let task = tokio::spawn(async move {
        let _one_at_a_time = gate.lock().await;
        run(account, knowledge).await
    });
    match task.await {
        Ok(result) => Json(result).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn pin(State(state): State<Arc<AppState>>, Json(req): Json<PinRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_pin(&k, req).await }).await
}

async fn unpin(State(state): State<Arc<AppState>>, Json(req): Json<UnpinRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_unpin(&k, req).await }).await
}

async fn skip(State(state): State<Arc<AppState>>, Json(req): Json<SkipRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_skip(&k, req).await }).await
}

async fn unskip(State(state): State<Arc<AppState>>, Json(req): Json<UnskipRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_unskip(&k, req).await }).await
}

async fn pause(State(state): State<Arc<AppState>>, Json(req): Json<CharacterRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_pause(&k, req).await }).await
}

async fn resume(State(state): State<Arc<AppState>>, Json(req): Json<CharacterRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_resume(&k, req).await }).await
}

async fn auto(State(state): State<Arc<AppState>>, Json(req): Json<CharacterRequest>) -> Response {
    command(&state, |a, k| async move { a.cmd_auto(&k, req).await }).await
}

async fn replan(State(state): State<Arc<AppState>>) -> Response {
    command(&state, |a, k| async move { a.cmd_replan(&k).await }).await
}

/// Start/Stop: só pedem a transição ao interruptor e respondem na hora (o progresso chega por
/// evento). Sem corpo, como o `replan`.
async fn switch_command(state: &AppState, request: fn(&BotSwitch) -> Result<(), Refusal>) -> Response {
    let Some((account, _, switch)) = state.control.clone() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let error = request(&switch).err().map(|r| CommandError {
        code: r.code().to_string(),
        message: match r {
            Refusal::AlreadyRunning => "o bot já está rodando",
            Refusal::Stopping => "o bot ainda está parando",
            Refusal::NotRunning => "o bot já está parado",
            Refusal::ShuttingDown => "o processo do bot está encerrando",
        }
        .to_string(),
    });
    Json(CommandResult { ok: error.is_none(), error, control: account.control_state().await }).into_response()
}

async fn start_bot(State(state): State<Arc<AppState>>) -> Response {
    switch_command(&state, BotSwitch::request_start).await
}

async fn stop_bot(State(state): State<Arc<AppState>>) -> Response {
    switch_command(&state, BotSwitch::request_stop).await
}

#[derive(serde::Deserialize)]
struct DecisionsQuery {
    character: String,
}

/// Histórico de decisões de um personagem. Mesma autenticação do snapshot.
async fn decisions(State(state): State<Arc<AppState>>, headers: HeaderMap, Query(q): Query<DecisionsQuery>) -> Response {
    if !authorized(&state, bearer(&headers)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !state.telemetry.is_enabled() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match state.clone_gate.run(|| state.telemetry.decisions(&q.character)).await {
        Some(list) => Json(list).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(serde::Deserialize)]
struct HistoryQuery {
    range: Option<String>,
    character: Option<String>,
    /// Minutos a leste de UTC.
    tz: Option<i32>,
}

// Fusos reais vão de -12 h a +14 h.
const MAX_TZ_MINUTES: i32 = 14 * 60;

async fn history(State(state): State<Arc<AppState>>, headers: HeaderMap, Query(q): Query<HistoryQuery>) -> Response {
    if !authorized(&state, bearer(&headers)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let tz_minutes = q.tz.unwrap_or(0);
    let (Some(range), true) = (q.range.as_deref().and_then(Range::parse), tz_minutes.abs() <= MAX_TZ_MINUTES) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(history) = state.control.as_ref().map(|(account, _, _)| account.history()) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (Some(details), Some(path)) = (history.details(), history.path()) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let character = q.character.filter(|c| !c.is_empty());
    let params = Params { range, character, tz_minutes, now_ms: chrono::Utc::now().timestamp_millis() };
    let Ok(permit) = state.history_gate.clone().acquire_owned().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // SQLite é síncrono: fora dos workers do runtime, que atendem os personagens. A permissão vai
    // junto, para um cliente que desiste não liberar a vez com a leitura em curso.
    let view = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        history_view(&path, details, &params)
    })
    .await;
    match view {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err(e)) => {
            tracing::warn!(event = "history", error = %e, "histórico: consulta falhou — {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

// Banco que não abriu não é lido: séries vazias, e os detalhes dizem o motivo.
fn history_view(path: &Path, details: Details, params: &Params) -> Result<HistoryView, StoreError> {
    let series = if details.status == Status::Unavailable {
        Series::empty(params)
    } else {
        query::read(path, params)?
    };
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    Ok(HistoryView {
        from: series.from,
        to: series.to,
        bucket_ms: series.bucket_ms,
        tz_offset_ms: series.tz_offset_ms,
        details: HistoryDetails {
            status: details.status.into(),
            last_error: details.last_error,
            last_write_at: details.last_write_ms.map(|t| t as f64),
            dropped: details.dropped as f64,
            size_bytes: (size(path) + size(Path::new(&wal))) as f64,
        },
        xp: series.xp,
        errors: series.errors,
        levels: series.levels,
        events: series.events,
        drops: series.drops,
    })
}

#[derive(serde::Deserialize)]
struct WsQuery {
    token: Option<String>,
}

// O upgrade vem como `Result` para o 401 sair antes de qualquer erro de handshake.
async fn ws(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WsQuery>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if !authorized(&state, query.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let upgrade = match upgrade {
        Ok(u) => u,
        Err(rejection) => return rejection.into_response(),
    };
    if !state.telemetry.is_enabled() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    // A vaga vai para dentro da sessão e é devolvida quando ela termina (drop do permit).
    let Ok(permit) = state.sessions.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Uma task por sessão (o próprio `on_upgrade` a cria): um cliente lento só atrasa a si.
    upgrade
        .max_message_size(MAX_CLIENT_MESSAGE)
        .max_frame_size(MAX_CLIENT_MESSAGE)
        .on_upgrade(move |socket| session(socket, state, permit))
}

/// Serializa e envia; `false` encerra a sessão (erro ou envio acima de `SEND_TIMEOUT`).
async fn send(socket: &mut WebSocket, msg: &ServerMessage) -> bool {
    // PERF: cada sessão serializa cada mensagem de novo. Pré-serializar no bus (um
    // `Arc<str>` por evento) pouparia N-1 serializações, mas tiraria o tipo do anel e do
    // snapshot e poria custo de JSON dentro do lock dos produtores mesmo sem cliente algum;
    // com um ou dois clientes não compensa.
    let Ok(text) = serde_json::to_string(msg) else { return false };
    send_raw(socket, Message::Text(text.into())).await
}

async fn send_raw(socket: &mut WebSocket, msg: Message) -> bool {
    matches!(tokio::time::timeout(SEND_TIMEOUT, socket.send(msg)).await, Ok(Ok(())))
}

async fn session(mut socket: WebSocket, state: Arc<AppState>, _permit: OwnedSemaphorePermit) {
    let Some((snap, mut rx)) = state.clone_gate.run(|| state.telemetry.subscribe()).await else { return };
    let mut last_subscribe = Instant::now();
    let hello = ServerMessage::Hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        bot_version: env!("CARGO_PKG_VERSION").to_string(),
        started_at: state.started_at.clone(),
        server_time: chrono::Utc::now().to_rfc3339(),
    });
    if !send(&mut socket, &hello).await || !send_snapshot(&mut socket, snap).await {
        return;
    }

    // O primeiro tick de um `interval` é imediato; o ping só começa depois de PING_EVERY.
    let mut ping = tokio::time::interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // `Some(instante)` = resync pendente, adiado até lá pelo limite de taxa.
    let mut resync_at: Option<Instant> = None;

    loop {
        tokio::select! {
            // Com resync pendente o receptor antigo é ignorado: o snapshot novo cobre tudo, e
            // mandar eventos com buraco só faria a UI pedir outro resync.
            ev = rx.recv(), if resync_at.is_none() => match ev {
                Ok(event) => {
                    if !send(&mut socket, &ServerMessage::Event(event)).await {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => resync_at = Some(last_subscribe + RESUBSCRIBE_EVERY),
                Err(RecvError::Closed) => return,
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(text))) => {
                    if let Ok(ClientMessage::Resync) = serde_json::from_str(&text) {
                        resync_at.get_or_insert(last_subscribe + RESUBSCRIBE_EVERY);
                    }
                }
                // Pong e o eco do ping são tratados pelo tungstenite; binário é ignorado.
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
            _ = ping.tick() => {
                if !send_raw(&mut socket, Message::Ping(Bytes::new())).await {
                    return;
                }
            }
            // PERF: cada volta do laço cria um `Sleep` novo (mesmo com o ramo desligado, o
            // futuro é construído). É barato e só registra timer quando sondado; guardar um
            // `Sleep` fixo com `reset` evitaria a recriação, ao custo de pin e estado extra.
            // `sleep_until` num instante passado completa na hora: resync sem espera se a
            // última inscrição já tem mais de RESUBSCRIBE_EVERY.
            _ = tokio::time::sleep_until(resync_at.unwrap_or_else(Instant::now)), if resync_at.is_some() => {
                resync_at = None;
                let Some((snap, fresh)) = state.clone_gate.run(|| state.telemetry.subscribe()).await else { return };
                rx = fresh;
                last_subscribe = Instant::now();
                if !send_snapshot(&mut socket, snap).await {
                    return;
                }
            }
        }
    }
}

async fn send_snapshot(socket: &mut WebSocket, snap: Snapshot) -> bool {
    send(socket, &ServerMessage::Snapshot(Box::new(snap))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::BUS_CAPACITY;
    use futures_util::{SinkExt, StreamExt};
    use protocol::{BotRunState, ClientMessage, CommandResult, ControlState, EventPayload, ServerMessage, PROTOCOL_VERSION};
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest, http::HeaderValue, Message};

    type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    fn fleet() -> Telemetry {
        Telemetry::enabled(&[("A".into(), "fighter".into())])
    }

    async fn serve(t: Telemetry, token: Option<&str>) -> SocketAddr {
        let cfg = ServerConfig::new("127.0.0.1:0", token.map(str::to_string), vec![]).unwrap();
        start(t, cfg, None).await.unwrap().0
    }

    async fn connect(addr: SocketAddr, query: &str) -> Ws {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws{query}")).await.unwrap();
        ws
    }

    // Próxima mensagem de dados, pulando pings; falha se demorar.
    async fn next(ws: &mut Ws) -> ServerMessage {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
            if let Message::Text(text) = msg {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    fn seq_of(msg: &ServerMessage) -> f64 {
        match msg {
            ServerMessage::Snapshot(s) => s.seq,
            ServerMessage::Event(e) => e.seq,
            ServerMessage::Hello(_) => panic!("hello não tem seq"),
        }
    }

    #[test]
    fn non_loopback_bind_without_token_is_refused() {
        assert!(ServerConfig::new("0.0.0.0:7878", None, vec![]).is_err());
        assert!(ServerConfig::new("0.0.0.0:7878", Some(String::new()), vec![]).is_err());
        assert!(ServerConfig::new("0.0.0.0:7878", Some("t".into()), vec![]).is_ok());
        assert!(ServerConfig::new("[::1]:7878", None, vec![]).is_ok());
        assert!(ServerConfig::new("nada", None, vec![]).is_err());
        let cfg = ServerConfig::new(DEFAULT_ADDR, Some(String::new()), vec![]).unwrap();
        assert_eq!(cfg.token, None);
    }

    #[tokio::test]
    async fn health_answers_without_auth() {
        let addr = serve(fleet(), Some("s3cret")).await;
        let resp = reqwest::get(format!("http://{addr}/api/health")).await.unwrap();
        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body, serde_json::json!({"ok": true, "protocol_version": PROTOCOL_VERSION}));
    }

    // Sobe o servidor com o histórico aberto em `dir` e devolve o corpo de /api/health.
    async fn health_with_history(dir: &std::path::Path) -> (u16, serde_json::Value) {
        let (t, deps) = control_fixture(dir.join("control.json")).await;
        deps.0.install_history(crate::history::History::open(dir, Some(9)));
        let addr = serve_control(t, Some(deps), Some("s3cret")).await;
        let resp = reqwest::get(format!("http://{addr}/api/health")).await.unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap())
    }

    // Sobe o servidor com o histórico dado (ou nenhum) e o token "s3cret".
    async fn serve_history(dir: &std::path::Path, history: Option<crate::history::History>) -> SocketAddr {
        let (t, deps) = control_fixture(dir.join("control.json")).await;
        if let Some(history) = history {
            deps.0.install_history(history);
        }
        serve_control(t, Some(deps), Some("s3cret")).await
    }

    async fn get_history(addr: SocketAddr, query: &str) -> reqwest::Response {
        reqwest::Client::new().get(format!("http://{addr}/api/history{query}")).bearer_auth("s3cret").send().await.unwrap()
    }

    fn one_gather() -> crate::history::Record {
        crate::history::Record::Action(crate::history::ActionRecord {
            at_ms: chrono::Utc::now().timestamp_millis() - 1_000, character: "A".into(), kind: "gather",
            target: Some("iron_rocks".into()), ok: true, error_code: None, xp: Some(7), gold: None, duration_ms: 1, items: vec![],
        })
    }

    #[tokio::test]
    async fn history_pede_o_token() {
        let dir = tempfile::tempdir().unwrap();
        let addr = serve_history(dir.path(), Some(crate::history::History::open(dir.path(), Some(9)))).await;
        let url = format!("http://{addr}/api/history?range=24h");
        assert_eq!(reqwest::get(&url).await.unwrap().status(), 401);
        assert_eq!(get_history(addr, "?range=24h").await.status(), 200);
    }

    #[tokio::test]
    async fn history_devolve_series_e_detalhes() {
        let dir = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(dir.path(), Some(9));
        history.record(one_gather());
        assert!(history.close(std::time::Duration::from_secs(5)));
        let addr = serve_history(dir.path(), Some(history)).await;
        let resp = get_history(addr, "?range=24h&tz=-180&character=").await;
        assert_eq!(resp.status(), 200);
        let view: protocol::HistoryView = resp.json().await.unwrap();
        assert_eq!(view.details.status, protocol::HistoryStatus::Ok);
        assert!(view.details.size_bytes > 0.0 && view.details.last_write_at.is_some());
        assert_eq!((view.tz_offset_ms, view.bucket_ms), (-10_800_000.0, 3_600_000.0));
        assert_eq!(view.xp.iter().map(|x| (x.character.as_str(), x.xp)).collect::<Vec<_>>(), [("A", 7.0)]);
        let other: protocol::HistoryView = get_history(addr, "?range=season&character=B").await.json().await.unwrap();
        assert!(other.xp.is_empty());
    }

    #[tokio::test]
    async fn history_recusa_parametros_ruins() {
        let dir = tempfile::tempdir().unwrap();
        let addr = serve_history(dir.path(), Some(crate::history::History::open(dir.path(), Some(9)))).await;
        for query in ["", "?range=1y", "?range=24h&tz=9999", "?range=24h&tz=-841", "?range=24h&tz=abc"] {
            assert_eq!(get_history(addr, query).await.status(), 400, "{query}");
        }
    }

    #[tokio::test]
    async fn history_com_banco_ruim_responde_vazio_com_motivo() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("history-s9.db"), b"isto nao e um banco de dados SQLite, so texto qualquer. ".repeat(4)).unwrap();
        let addr = serve_history(dir.path(), Some(crate::history::History::open(dir.path(), Some(9)))).await;
        let resp = get_history(addr, "?range=7d").await;
        assert_eq!(resp.status(), 200);
        let view: protocol::HistoryView = resp.json().await.unwrap();
        assert_eq!(view.details.status, protocol::HistoryStatus::Unavailable);
        assert!(view.details.last_error.is_some() && view.xp.is_empty() && view.drops.is_empty());
    }

    // Banco que abriu e depois sumiu do lugar: erro sem detalhe no corpo.
    #[tokio::test]
    async fn history_com_leitura_falhando_e_500_sem_detalhes() {
        let dir = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(dir.path(), Some(9));
        assert!(history.close(std::time::Duration::from_secs(5)));
        std::fs::remove_file(dir.path().join("history-s9.db")).unwrap();
        let addr = serve_history(dir.path(), Some(history)).await;
        let resp = get_history(addr, "?range=24h").await;
        assert_eq!((resp.status().as_u16(), resp.text().await.unwrap()), (500, String::new()));
    }

    #[tokio::test]
    async fn history_sem_historico_e_503() {
        let dir = tempfile::tempdir().unwrap();
        let addr = serve_history(dir.path(), None).await;
        assert_eq!(get_history(addr, "?range=24h").await.status(), 503);
    }

    #[tokio::test]
    async fn health_traz_o_estado_do_historico() {
        let dir = tempfile::tempdir().unwrap();
        let body = serde_json::json!({"ok": true, "protocol_version": PROTOCOL_VERSION, "history": "ok"});
        assert_eq!(health_with_history(dir.path()).await, (200, body));
    }

    #[tokio::test]
    async fn health_com_banco_inacessivel_responde_200_sem_detalhes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("history-s9.db"), b"isto nao e um banco de dados SQLite, so texto qualquer. ".repeat(4)).unwrap();
        let body = serde_json::json!({"ok": true, "protocol_version": PROTOCOL_VERSION, "history": "unavailable"});
        assert_eq!(health_with_history(dir.path()).await, (200, body));
    }

    #[tokio::test]
    async fn decisions_route_needs_the_token_and_knows_the_character() {
        let t = fleet();
        t.decision("A", protocol::DecisionView { label: "lutar".into(), ..Default::default() });
        let addr = serve(t, Some("s3cret")).await;
        let http = reqwest::Client::new();
        let url = |who: &str| format!("http://{addr}/api/decisions?character={who}");
        assert_eq!(http.get(url("A")).send().await.unwrap().status(), 401);
        let resp = http.get(url("A")).bearer_auth("s3cret").send().await.unwrap();
        assert_eq!(resp.status(), 200);
        let list: Vec<protocol::DecisionView> = resp.json().await.unwrap();
        assert_eq!(list.iter().map(|d| d.label.as_str()).collect::<Vec<_>>(), vec!["lutar"]);
        assert_eq!(http.get(url("Z")).bearer_auth("s3cret").send().await.unwrap().status(), 404);
        let off = serve(Telemetry::disabled(), None).await;
        assert_eq!(http.get(format!("http://{off}/api/decisions?character=A")).send().await.unwrap().status(), 503);
    }

    #[tokio::test]
    async fn snapshot_requires_the_bearer_token_when_set() {
        let t = fleet();
        t.log(None, "x");
        let addr = serve(t, Some("s3cret")).await;
        let url = format!("http://{addr}/api/snapshot");
        let http = reqwest::Client::new();

        assert_eq!(http.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(http.get(&url).bearer_auth("errado").send().await.unwrap().status(), 401);
        let resp = http.get(&url).bearer_auth("s3cret").send().await.unwrap();
        assert_eq!(resp.status(), 200);
        let snap: protocol::Snapshot = resp.json().await.unwrap();
        assert_eq!((snap.seq, snap.characters.len()), (1.0, 1));
        // O esquema não diferencia maiúsculas; o token sim.
        let auth = |v: &str| http.get(&url).header("Authorization", v.to_string()).send();
        assert_eq!(auth("bearer s3cret").await.unwrap().status(), 200);
        assert_eq!(auth("BEARER s3cret").await.unwrap().status(), 200);
        assert_eq!(auth("Bearer S3CRET").await.unwrap().status(), 401);
        assert_eq!(auth("Basic s3cret").await.unwrap().status(), 401);

        // WS: o token vem na query.
        let err = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws")).await.unwrap_err();
        assert!(matches!(err, tungstenite::Error::Http(r) if r.status() == 401));
        let err = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws?token=errado")).await.unwrap_err();
        assert!(matches!(err, tungstenite::Error::Http(r) if r.status() == 401));
        let mut ws = connect(addr, "?token=s3cret").await;
        assert!(matches!(next(&mut ws).await, ServerMessage::Hello(_)));
    }

    #[tokio::test]
    async fn foreign_origin_and_foreign_host_get_403() {
        let cfg = ServerConfig::new("127.0.0.1:0", None, vec!["http://extra.local:1".into()]).unwrap();
        let (addr, _) = start(fleet(), cfg, None).await.unwrap();
        let http = reqwest::Client::new();
        let get = |origin: Option<&str>, host: Option<&str>| {
            let mut req = http.get(format!("http://{addr}/api/health"));
            if let Some(o) = origin {
                req = req.header("Origin", o);
            }
            if let Some(h) = host {
                req = req.header("Host", h);
            }
            async move { req.send().await.unwrap().status().as_u16() }
        };

        assert_eq!(get(None, None).await, 200);
        assert_eq!(get(Some("http://localhost:5173"), None).await, 200);
        assert_eq!(get(Some("http://extra.local:1"), None).await, 200);
        assert_eq!(get(Some("tauri://localhost"), Some("localhost")).await, 200);
        assert_eq!(get(None, Some("[::1]:9")).await, 200);
        assert_eq!(get(Some("http://evil.com"), None).await, 403);
        // Casamento exato: nem prefixo, nem outra porta, nem "null".
        assert_eq!(get(Some("http://localhost:5173.evil.com"), None).await, 403);
        assert_eq!(get(Some("http://localhost:5174"), None).await, 403);
        assert_eq!(get(Some("null"), None).await, 403);
        // DNS rebinding: nome estranho apontando para 127.0.0.1.
        assert_eq!(get(None, Some("evil.com:7878")).await, 403);
        assert_eq!(get(None, Some("localhost.evil.com")).await, 403);

        let upgrade = |header: &'static str, value: &'static str| async move {
            let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
            req.headers_mut().insert(header, HeaderValue::from_static(value));
            match tokio_tungstenite::connect_async(req).await {
                Ok(_) => 101,
                Err(tungstenite::Error::Http(r)) => r.status().as_u16(),
                Err(e) => panic!("{e}"),
            }
        };
        assert_eq!(upgrade("Origin", "http://localhost:5173").await, 101);
        assert_eq!(upgrade("Origin", "http://evil.com").await, 403);
        assert_eq!(upgrade("Host", "evil.com").await, 403);
    }

    #[tokio::test]
    async fn cross_site_fetch_without_origin_gets_403() {
        let addr = serve(fleet(), None).await;
        let http = reqwest::Client::new();
        let get = |site: &str, origin: Option<&str>| {
            let mut req = http.get(format!("http://{addr}/api/health")).header("Sec-Fetch-Site", site.to_string());
            if let Some(o) = origin {
                req = req.header("Origin", o.to_string());
            }
            async move { req.send().await.unwrap().status().as_u16() }
        };
        // `<img src>` / `fetch(no-cors)` de outra página: sem Origin, mas o navegador conta.
        assert_eq!(get("cross-site", None).await, 403);
        assert_eq!(get("same-site", None).await, 403);
        assert_eq!(get("same-origin", None).await, 200);
        assert_eq!(get("none", None).await, 200);
        // Vite e Tauri são cross/same-site legítimos e mandam Origin permitido.
        assert_eq!(get("cross-site", Some("http://localhost:5173")).await, 200);
        assert_eq!(get("same-site", Some("http://tauri.localhost")).await, 200);
        assert_eq!(get("cross-site", Some("http://evil.com")).await, 403);

        let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
        req.headers_mut().insert("Sec-Fetch-Site", HeaderValue::from_static("cross-site"));
        let err = tokio_tungstenite::connect_async(req).await.unwrap_err();
        assert!(matches!(err, tungstenite::Error::Http(r) if r.status() == 403));
    }

    #[tokio::test(start_paused = true)]
    async fn clone_gate_spaces_clones_across_callers() {
        let gate = Arc::new(CloneGate::new());
        let start = Instant::now();
        let mut tasks = Vec::new();
        for _ in 0..3 {
            let gate = gate.clone();
            tasks.push(tokio::spawn(async move { gate.run(Instant::now).await }));
        }
        let mut at: Vec<Duration> = Vec::new();
        for t in tasks {
            at.push(t.await.unwrap() - start);
        }
        at.sort();
        // O primeiro passa na hora; os outros esperam CLONE_EVERY cada, sem se sobrepor.
        assert_eq!(at, [Duration::ZERO, CLONE_EVERY, CLONE_EVERY * 2]);
    }

    #[tokio::test]
    async fn ws_sessions_are_capped() {
        let addr = serve(fleet(), None).await;
        let mut open = Vec::new();
        for _ in 0..MAX_SESSIONS {
            let mut ws = connect(addr, "").await;
            next(&mut ws).await;
            open.push(ws);
        }
        let err = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws")).await.unwrap_err();
        assert!(matches!(err, tungstenite::Error::Http(r) if r.status() == 503));

        // Fechar uma sessão devolve a vaga (a task percebe o Close de forma assíncrona).
        open.pop().unwrap().close(None).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws")).await {
                Ok(_) => break,
                Err(tungstenite::Error::Http(r)) if r.status() == 503 && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(e) => panic!("{e}"),
            }
        }
    }

    #[tokio::test]
    async fn ws_sends_hello_snapshot_then_events_in_sequence() {
        let t = fleet();
        t.log(None, "antes");
        let addr = serve(t.clone(), None).await;
        let mut ws = connect(addr, "").await;

        let ServerMessage::Hello(hello) = next(&mut ws).await else { panic!("esperava Hello") };
        assert_eq!(hello.protocol_version, PROTOCOL_VERSION);
        assert!(chrono::DateTime::parse_from_rfc3339(&hello.started_at).is_ok(), "{}", hello.started_at);
        assert!(chrono::DateTime::parse_from_rfc3339(&hello.server_time).is_ok(), "{}", hello.server_time);
        let ServerMessage::Snapshot(snap) = next(&mut ws).await else { panic!("esperava Snapshot") };
        assert_eq!((snap.seq, snap.recent_events.len()), (1.0, 1));

        t.log(Some("A"), "um");
        t.log(None, "dois");
        let ServerMessage::Event(e) = next(&mut ws).await else { panic!("esperava Event") };
        assert_eq!(e.seq, 2.0);
        assert_eq!(e.payload, EventPayload::Log { character: Some("A".into()), line: "um".into() });
        assert_eq!(seq_of(&next(&mut ws).await), 3.0);
    }

    #[tokio::test]
    async fn ws_resync_returns_a_new_snapshot() {
        let t = fleet();
        let addr = serve(t.clone(), None).await;
        let mut ws = connect(addr, "").await;
        next(&mut ws).await;
        next(&mut ws).await;

        let resync = serde_json::to_string(&ClientMessage::Resync).unwrap();
        ws.send(Message::Text(resync.into())).await.unwrap();
        let ServerMessage::Snapshot(snap) = next(&mut ws).await else { panic!("esperava Snapshot") };
        assert_eq!(snap.seq, 0.0);

        // Depois do resync o stream continua do snapshot novo.
        t.log(None, "x");
        assert_eq!(seq_of(&next(&mut ws).await), 1.0);
    }

    #[tokio::test]
    async fn ws_lagged_client_gets_a_new_snapshot() {
        let t = fleet();
        let addr = serve(t.clone(), None).await;
        let mut ws = connect(addr, "").await;
        next(&mut ws).await;
        next(&mut ws).await;

        // Runtime de uma thread: o laço não cede, então a sessão não lê nada enquanto publicamos.
        let total = BUS_CAPACITY + 50;
        for i in 0..total {
            t.log(None, &i.to_string());
        }
        let msg = next(&mut ws).await;
        let ServerMessage::Snapshot(snap) = msg else { panic!("esperava Snapshot, veio {msg:?}") };
        assert_eq!(snap.seq, total as f64);
        assert_eq!(snap.recent_events.len(), total);
    }

    #[tokio::test]
    async fn resync_spam_is_coalesced_into_one_snapshot() {
        let addr = serve(fleet(), None).await;
        let mut ws = connect(addr, "").await;
        next(&mut ws).await;
        next(&mut ws).await;

        let resync = serde_json::to_string(&ClientMessage::Resync).unwrap();
        for _ in 0..10 {
            ws.send(Message::Text(resync.clone().into())).await.unwrap();
        }
        assert!(matches!(next(&mut ws).await, ServerMessage::Snapshot(_)));
        // Os outros nove caíram no mesmo resync pendente: nada mais chega logo depois.
        assert!(tokio::time::timeout(Duration::from_millis(300), next(&mut ws)).await.is_err());
    }

    #[tokio::test]
    async fn disabled_telemetry_answers_503() {
        let addr = serve(Telemetry::disabled(), None).await;
        let resp = reqwest::get(format!("http://{addr}/api/snapshot")).await.unwrap();
        assert_eq!(resp.status(), 503);
        let err = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws")).await.unwrap_err();
        assert!(matches!(err, tungstenite::Error::Http(r) if r.status() == 503));
    }

    #[tokio::test]
    async fn bind_on_a_taken_port_is_an_error_not_a_panic() {
        let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = taken.local_addr().unwrap().to_string();
        let cfg = ServerConfig::new(&addr, None, vec![]).unwrap();
        assert!(start(fleet(), cfg, None).await.is_err());
    }

    // --- rotas de controle (/api/control/*) ---

    #[tokio::test]
    async fn starting_without_a_token_warns_once() {
        crate::logging::capture::start();
        const WARNING: &str = "ui: controle sem token — qualquer processo local comanda o bot; \
                               defina ARTIFACTSMMO_UI_TOKEN no .env";
        let warnings = || crate::logging::capture::lines().iter().filter(|l| l.ends_with(WARNING)).count();
        crate::logging::capture::start();
        serve(fleet(), None).await;
        assert_eq!(warnings(), 1);
        serve(fleet(), Some("s3cret")).await;
        assert_eq!(warnings(), 0);
    }

    const ROUTES: [&str; 10] = ["pin", "unpin", "skip", "unskip", "pause", "resume", "auto", "replan", "start", "stop"];

    // Conta com um personagem publicado e o progresso lido, SEM nenhum tick de loop rodando.
    async fn control_fixture(path: std::path::PathBuf) -> (Telemetry, ControlDeps) {
        use crate::client::{character_at, MockGameClient};
        use crate::world::models::{
            Achievement, AccountAchievement, AccountObjective, DropRate, MapContent, MapInteractions, MapTile,
            Monster, Objective, Resource,
        };
        let tile = |x, y, t: &str, c: &str| MapTile {
            x,
            y,
            interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default()
        };
        let knowledge = Knowledge::build(
            vec![Resource {
                code: "copper_rocks".into(),
                skill: "mining".into(),
                level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }],
            }],
            vec![tile(3, 0, "monster", "chicken"), tile(2, 0, "resource", "copper_rocks"), tile(5, 5, "bank", "bank")],
            vec![Monster {
                critical_strike: 0, initiative: 0, effects: vec![], code: "chicken".into(), name: "chicken".into(),
                level: 1, hp: 30, attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0, res_fire: 0,
                res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
            }],
            vec![],
        );
        let defs = [
            ("chickens", 2, "combat_kill", "chicken", 20),
            ("ores", 1, "gathering", "copper_ore", 50),
            ("altar", 5, "favor", "altar", 1),
        ];
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_achievements(
            defs.iter()
                .map(|&(code, points, kind, target, total)| Achievement {
                    code: code.into(),
                    name: code.into(),
                    points,
                    objectives: vec![Objective { type_: kind.into(), target: Some(target.into()), total }],
                })
                .collect(),
        );
        mock.set_account_achievements(
            defs.iter()
                .map(|&(code, points, kind, target, total)| AccountAchievement {
                    code: code.into(),
                    name: code.into(),
                    points,
                    completed_at: None,
                    objectives: vec![AccountObjective {
                        type_: kind.into(),
                        target: Some(target.into()),
                        progress: 0,
                        total,
                    }],
                })
                .collect(),
        );
        let t = fleet();
        let account = AccountHandle::with_telemetry(t.clone());
        account.load_control(path).await;
        let mut c = character_at(0, 0);
        c.name = "A".into();
        c.attack_earth = 60;
        c.mining_level = 1;
        c.account = "acc".into();
        account.with(|a| a.publish_character(&c)).await;
        account.refresh_achievements(&mock, "A", 0, "acc").await;
        let switch = BotSwitch::new(t.clone());
        (t, (account, Arc::new(knowledge), switch))
    }

    async fn serve_control(t: Telemetry, deps: Option<ControlDeps>, token: Option<&str>) -> SocketAddr {
        let cfg = ServerConfig::new("127.0.0.1:0", token.map(str::to_string), vec![]).unwrap();
        start(t, cfg, deps).await.unwrap().0
    }

    async fn post(addr: SocketAddr, route: &str, body: serde_json::Value) -> CommandResult {
        let resp = reqwest::Client::new()
            .post(format!("http://{addr}/api/control/{route}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "{route}");
        resp.json().await.unwrap()
    }

    // Lê eventos até um `ControlChanged` igual a `want` (o `next` falha por tempo se não vier).
    async fn wait_control(ws: &mut Ws, want: &ControlState) {
        loop {
            if let ServerMessage::Event(e) = next(ws).await
                && let EventPayload::ControlChanged { control } = e.payload
                && control == *want
            {
                return;
            }
        }
    }

    #[tokio::test]
    async fn control_endpoints_require_bearer_token_and_origin() {
        let dir = tempfile::tempdir().unwrap();
        let (t, deps) = control_fixture(dir.path().join("control.json")).await;
        let account = deps.0.clone();
        let switch = deps.2.clone();
        let addr = serve_control(t, Some(deps), Some("s3cret")).await;
        let http = reqwest::Client::new();
        let body = serde_json::json!({"character": "A", "achievement": "ores", "objective": 0, "duration": "session"});
        for route in ROUTES {
            let req = || http.post(format!("http://{addr}/api/control/{route}")).json(&body);
            let status = |r: reqwest::RequestBuilder| async move { r.send().await.unwrap().status().as_u16() };
            assert_eq!(status(req()).await, 401, "{route} sem token");
            assert_eq!(status(req().bearer_auth("errado")).await, 401, "{route} token errado");
            // O token na query vale só para o WS.
            let q = http.post(format!("http://{addr}/api/control/{route}?token=s3cret")).json(&body);
            assert_eq!(status(q).await, 401, "{route} token na query");
            let good = || req().bearer_auth("s3cret");
            assert_eq!(status(good().header("Origin", "http://evil.com")).await, 403, "{route} origem");
            assert_eq!(status(good().header("Sec-Fetch-Site", "cross-site")).await, 403, "{route} cross-site");
            assert_eq!(status(good().header("Host", "evil.com")).await, 403, "{route} host");
        }
        // Nada acima pode ter mudado o estado.
        assert_eq!(switch.state(), BotRunState::Stopped);
        assert_eq!(account.with(|a| a.plans_run()).await, 0);
        assert!(!account.is_paused("A").await);
        assert!(!dir.path().join("control.json").exists());

        // O preflight não leva token e libera POST só para origem permitida.
        let preflight = |origin: &'static str| {
            http.request(reqwest::Method::OPTIONS, format!("http://{addr}/api/control/pause"))
                .header("Origin", origin)
                .header("Access-Control-Request-Method", "POST")
                .header("Access-Control-Request-Headers", "authorization,content-type")
                .send()
        };
        let ok = preflight("http://localhost:5173").await.unwrap();
        assert_eq!(ok.status(), 200);
        let methods = ok.headers()["access-control-allow-methods"].to_str().unwrap();
        assert!(methods.contains("POST") && methods.contains("GET"), "{methods}");
        assert_eq!(preflight("http://evil.com").await.unwrap().status(), 403);
    }

    #[tokio::test]
    async fn control_pause_resume_pin_skip_unskip_auto_replan_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        let (t, deps) = control_fixture(path.clone()).await;
        let addr = serve_control(t, Some(deps), None).await;
        let mut clients = [connect(addr, "").await, connect(addr, "").await];
        for ws in &mut clients {
            next(ws).await; // Hello
            next(ws).await; // Snapshot
        }
        let who = serde_json::json!({"character": "A"});
        let ores = serde_json::json!({"character": "A", "achievement": "ores", "objective": 0});
        let skip = serde_json::json!({"character": "A", "achievement": "chickens", "objective": 0, "duration": "one_hour"});
        let unskip = serde_json::json!({"character": "A", "achievement": "chickens", "objective": 0});
        // (rota, corpo, pins, pulos, pausados) esperados depois de cada comando.
        let steps = [
            ("pause", &who, 0, 0, 1),
            ("resume", &who, 0, 0, 0),
            ("pin", &ores, 1, 0, 0),
            ("skip", &skip, 1, 1, 0),
            ("unskip", &unskip, 1, 0, 0),
            ("unpin", &who, 0, 0, 0),
            ("pin", &ores, 1, 0, 0),
            ("skip", &skip, 1, 1, 0),
            ("auto", &who, 0, 0, 0),
        ];
        for (route, body, pins, skips, paused) in steps {
            let res = post(addr, route, body.clone()).await;
            assert!(res.ok, "{route}: {res:?}");
            let c = &res.control;
            assert_eq!((c.pins.len(), c.skips.len(), c.paused.len()), (pins, skips, paused), "{route}");
            for ws in &mut clients {
                wait_control(ws, c).await;
            }
        }
        // `replan` não leva corpo.
        let resp = reqwest::Client::new().post(format!("http://{addr}/api/control/replan")).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        let res: CommandResult = resp.json().await.unwrap();
        assert!(res.ok);
        assert_eq!(res.control, ControlState::default());
        assert!(path.exists());
    }

    #[tokio::test]
    async fn control_pin_hard_blocked_returns_ok_false_with_error_and_leaves_control_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        let (t, deps) = control_fixture(path.clone()).await;
        let addr = serve_control(t.clone(), Some(deps), None).await;
        let res =
            post(addr, "pin", serde_json::json!({"character": "A", "achievement": "altar", "objective": 0})).await;
        assert!(!res.ok);
        assert_eq!(res.error.unwrap().code, "hard_blocked");
        assert_eq!(res.control, ControlState::default());
        assert_eq!(t.snapshot().unwrap().control, ControlState::default());
        assert!(!path.exists(), "recusa não persiste nada");
    }

    #[tokio::test]
    async fn start_and_stop_drive_the_switch() {
        let dir = tempfile::tempdir().unwrap();
        let (t, deps) = control_fixture(dir.path().join("control.json")).await;
        let switch = deps.2.clone();
        let addr = serve_control(t.clone(), Some(deps), None).await;
        let empty = || serde_json::json!({});
        let code = |r: &CommandResult| r.error.as_ref().map(|e| e.code.clone());

        let res = post(addr, "stop", empty()).await;
        assert_eq!((res.ok, code(&res)), (false, Some("not_running".into())));
        let res = post(addr, "start", empty()).await;
        assert!(res.ok && res.error.is_none(), "{res:?}");
        assert_eq!(res.control, ControlState::default());
        assert_eq!(switch.state(), BotRunState::Starting);
        assert_eq!(t.snapshot().unwrap().bot.state, BotRunState::Starting);
        let res = post(addr, "start", empty()).await;
        assert_eq!((res.ok, code(&res)), (false, Some("already_running".into())));
        assert!(!res.error.unwrap().message.is_empty());
        assert!(post(addr, "stop", empty()).await.ok);
        assert_eq!(switch.state(), BotRunState::Stopping);
        assert_eq!(code(&post(addr, "stop", empty()).await), Some("stopping".into()));
    }

    #[tokio::test]
    async fn control_without_account_answers_503_after_auth() {
        let addr = serve_control(fleet(), None, Some("s3cret")).await;
        let http = reqwest::Client::new();
        for route in ROUTES {
            let req = || {
                http.post(format!("http://{addr}/api/control/{route}")).json(&serde_json::json!({
                    "character": "A", "achievement": "x", "objective": 0, "duration": "session"
                }))
            };
            assert_eq!(req().send().await.unwrap().status(), 401, "{route}");
            assert_eq!(req().bearer_auth("s3cret").send().await.unwrap().status(), 503, "{route}");
        }
    }

    #[tokio::test]
    async fn control_body_is_capped_and_must_be_json() {
        let dir = tempfile::tempdir().unwrap();
        let (t, deps) = control_fixture(dir.path().join("control.json")).await;
        let addr = serve_control(t, Some(deps), None).await;
        let http = reqwest::Client::new();
        let url = format!("http://{addr}/api/control/pause");
        let huge = serde_json::json!({"character": "A".repeat(MAX_CONTROL_BODY)});
        assert_eq!(http.post(&url).json(&huge).send().await.unwrap().status(), 413);
        // Formulário/`text/plain` (o que uma página manda sem preflight) não é aceito.
        let plain = http.post(&url).header("Content-Type", "text/plain").body(r#"{"character":"A"}"#);
        assert_eq!(plain.send().await.unwrap().status(), 415);
        assert_eq!(http.get(&url).send().await.unwrap().status(), 405);
    }
}
