//! Servidor HTTP + WebSocket da UI: snapshot sob demanda e stream de eventos.
//!
//! Segurança: qualquer página aberta no navegador do usuário alcança `localhost`, e CORS não
//! protege WebSocket. Por isso toda rota passa por um guarda que recusa `Origin` fora da lista
//! (casamento exato) e, com bind em loopback, `Host` que não seja um nome de loopback (DNS
//! rebinding). A URL nunca é logada: no WebSocket ela carrega `?token=`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use protocol::{ClientMessage, Hello, PROTOCOL_VERSION, ServerMessage, Snapshot};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, MissedTickBehavior};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::telemetry::Telemetry;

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

pub fn router(t: Telemetry, cfg: &ServerConfig, started_at: String) -> axum::Router {
    let origins = cfg.origins();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins.iter().filter_map(|o| HeaderValue::from_str(o).ok())))
        .allow_methods([Method::GET])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    let state = Arc::new(AppState {
        telemetry: t,
        token: cfg.token.clone(),
        origins,
        loopback: cfg.addr.ip().is_loopback(),
        started_at,
        clone_gate: CloneGate::new(),
        sessions: Arc::new(Semaphore::new(MAX_SESSIONS)),
    });
    // A última camada adicionada é a mais externa: o guarda roda antes do CORS, então nem o
    // preflight de uma origem estranha é respondido. O token fica nos handlers porque o
    // preflight (OPTIONS) não carrega `Authorization`.
    Router::new()
        .route("/api/health", get(health))
        .route("/api/snapshot", get(snapshot))
        .route("/api/ws", get(ws))
        .layer(cors)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

/// Faz o bind e serve em uma task. Err (texto) se o bind falhar.
pub async fn start(t: Telemetry, cfg: ServerConfig) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), String> {
    let listener =
        tokio::net::TcpListener::bind(cfg.addr).await.map_err(|e| format!("bind em {} falhou: {e}", cfg.addr))?;
    let addr = listener.local_addr().map_err(|e| format!("endereço local indisponível: {e}"))?;
    let app = router(t, &cfg, chrono::Utc::now().to_rfc3339());
    let handle = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            crate::live_log::log_line(&format!("ui: servidor parou: {e}"));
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

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({"ok": true, "protocol_version": PROTOCOL_VERSION}))
}

async fn snapshot(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        // O esquema é case-insensitive (RFC 9110); o token, não.
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim_start_matches(' '));
    if !authorized(&state, bearer) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match state.clone_gate.run(|| state.telemetry.snapshot()).await {
        Some(snap) => Json(snap).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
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
    use protocol::{ClientMessage, EventPayload, ServerMessage, PROTOCOL_VERSION};
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest, http::HeaderValue, Message};

    type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    fn fleet() -> Telemetry {
        Telemetry::enabled(&[("A".into(), "fighter".into())])
    }

    async fn serve(t: Telemetry, token: Option<&str>) -> SocketAddr {
        let cfg = ServerConfig::new("127.0.0.1:0", token.map(str::to_string), vec![]).unwrap();
        start(t, cfg).await.unwrap().0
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
        let (addr, _) = start(fleet(), cfg).await.unwrap();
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
        assert!(start(fleet(), cfg).await.is_err());
    }
}
