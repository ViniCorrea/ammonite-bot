use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use crate::client::limiter::{Bucket, RateBudget};
use crate::client::error::{map_error_code, ErrorEnvelope};
use crate::client::{ActionClient, DataClient, GameError};
use crate::models::{Character, Envelope, GatherData, MoveData, RestData, DepositData, FightData, CraftData, WithdrawData, RecycleData, ItemStack, TaskData, TaskCompleteData, EquipData, TaskTradeData, TaskCancelData, UnequipData,
    GeTransactionData, GeOrderCreatedData, NpcTransactionData, BankGoldData, UseData};
use crate::world::models::{ActiveEvent, PendingItem, Resource, MapTile, PagedEnvelope, Item, Monster, Npc, Task, GeOrder, GeHistoryEntry, NpcItem, Achievement, AccountAchievement};

pub struct HttpGameClient {
    // PERF (já aplicado): guardamos UM reqwest::Client e reusamos em toda request.
    // Ele carrega um pool de conexões — reusar mantém keep-alive (reaproveita a
    // conexão TCP+TLS já aberta). Criar Client::new() por request refaria o
    // handshake TLS a cada chamada — caro num código I/O-bound como este.
    http: reqwest::Client,
    // (conexão, request inteira) com que `http` foi construído; None = sem teto (só testes).
    timeouts: Option<(Duration, Duration)>,
    base_url: String,
    token: String,
    // Slice 1: se definido, toda resposta de AÇÃO (/action/) é anexada a este JSONL.
    capture_path: Option<PathBuf>,
    // Slice 5: orçamento de taxa do PROCESSO (por IP, dividido por todos os personagens). None =
    // sem limitador (testes e REPL antigo): comportamento idêntico ao de antes.
    limiter: Option<Arc<RateBudget>>,
}

/// Teto para abrir a conexão (TCP+TLS).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Teto de uma request inteira (até o fim do corpo). Sem isto um socket parado penduraria a
/// leitura para sempre (o refresh do mercado da conta inteira junto).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

// Estouro vira `reqwest::Error` de timeout → GameError::Network (transitório: o executor e o
// refresh já tratam como falha de rede).
fn build_http(connect: Duration, request: Duration) -> reqwest::Client {
    // Mesma condição de falha do `Client::new()` (backend TLS indisponível): panic no boot.
    reqwest::Client::builder().connect_timeout(connect).timeout(request).build()
        .expect("falha ao montar o cliente HTTP (backend TLS)")
}

impl HttpGameClient {
    /// Troca os tetos de tempo (os testes usam valores curtos).
    pub fn with_timeouts(mut self, connect: Duration, request: Duration) -> Self {
        self.http = build_http(connect, request);
        self.timeouts = Some((connect, request));
        self
    }

    /// SÓ para testes com o relógio do tokio pausado (`start_paused`): o tempo virtual avança
    /// sozinho enquanto o runtime espera o socket real do wiremock, e qualquer teto de tempo do
    /// reqwest estouraria na hora. Produção nunca chama isto.
    pub fn without_timeouts(mut self) -> Self {
        self.http = reqwest::Client::new();
        self.timeouts = None;
        self
    }

    pub fn timeouts(&self) -> Option<(Duration, Duration)> { self.timeouts }

    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        HttpGameClient {
            http: build_http(DEFAULT_CONNECT_TIMEOUT, DEFAULT_REQUEST_TIMEOUT),
            timeouts: Some((DEFAULT_CONNECT_TIMEOUT, DEFAULT_REQUEST_TIMEOUT)),
            base_url: base_url.into(),
            token: token.into(),
            capture_path: None,
            limiter: None,
        }
    }

    /// Liga o limitador de taxa compartilhado: toda request (inclusive cada re-tentativa de 429 e
    /// cada página) pega uma ficha do balde do endpoint + uma de Account antes de sair.
    pub fn with_limiter(mut self, budget: Arc<RateBudget>) -> Self {
        self.limiter = Some(budget);
        self
    }

    pub fn limiter(&self) -> Option<&Arc<RateBudget>> { self.limiter.as_ref() }

    // Liga a captura crua das respostas de ação (ver client/capture.rs).
    pub fn with_capture(mut self, path: impl Into<PathBuf>) -> Self {
        self.capture_path = Some(path.into());
        self
    }

    // Slice 1 (verify): páginas CRUAS (`data` sem tipar) — para comparar o JSON real com os modelos.
    pub async fn get_raw_pages(&self, endpoint: &str) -> Result<Vec<serde_json::Value>, GameError> {
        self.get_all_pages::<serde_json::Value>(endpoint).await
    }

    // GET de um recurso único; devolve o `data` cru (ex.: characters/{name}).
    pub async fn get_raw_data(&self, endpoint: &str) -> Result<serde_json::Value, GameError> {
        let url = format!("{}/{}", self.base_url, endpoint);
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<serde_json::Value> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    // Lê o corpo, captura se for uma ação e interpreta (sucesso ou erro tipado).
    async fn handle<T: DeserializeOwned>(&self, resp: reqwest::Response) -> Result<T, GameError> {
        let status = resp.status();
        let url = resp.url().to_string();
        let bytes = resp.bytes().await?;
        if let Some(path) = &self.capture_path {
            if url.contains("/action/") {
                crate::client::capture::record(path, &url, status.as_u16(), &bytes);
            }
        }
        parse_body(status, &bytes)
    }

    // Busca todas as páginas de um endpoint de dados e concatena.
    // PERF: acumulamos num Vec que cresce por página — realloc amortizado O(1).
    // Poderíamos pré-alocar com `total` da 1ª resposta (Vec::with_capacity) pra
    // evitar reallocs; cold path (roda 1x no boot), então deixo simples e anoto.
    // (Em C#: List<T> + AddRange; em Python: list.extend; em JS: arr.push(...page).)
    async fn get_all_pages<T: DeserializeOwned>(&self, endpoint: &str) -> Result<Vec<T>, GameError> {
        let mut all = Vec::new();
        let mut page = 1;
        loop {
            let url = format!("{}/{}?page={}&size=100", self.base_url, endpoint, page);
            let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
            let env: PagedEnvelope<T> = self.handle(resp).await?;
            all.extend(env.data);
            if page >= env.pages { break; }
            page += 1;
        }
        Ok(all)
    }

    // POST de AÇÃO com corpo JSON objeto e resposta `{data: T}` — o formato de todas as ações
    // do mercado (slice 4). Mesmo caminho das demais: retry em 429 + `handle` (captura /action/).
    // PERF: json! monta um serde_json::Value dinâmico antes de serializar (mesma nota de
    // move_character); um struct `#[derive(Serialize)]` por corpo evitaria a árvore. Cold path
    // (1 req por cooldown) — o Value é aceitável e mantém cada método numa linha.
    async fn post_action<T: DeserializeOwned>(&self, name: &str, route: &str, body: serde_json::Value) -> Result<T, GameError> {
        let url = format!("{}/my/{}/action/{}", self.base_url, name, route);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token).json(&body)).await?;
        let envelope: Envelope<T> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    // Envia uma request com retry em 429 (rate-limit). Recebe uma CLOSURE que
    // reconstrói a RequestBuilder a cada tentativa — em vez de `try_clone()`, que
    // devolve None para bodies não-clonáveis. Reconstruir é barato (cold path) e
    // sempre funciona.
    //
    // PERF: o backoff DORME (tokio::time::sleep) — I/O puro, devolve a thread ao
    // runtime, zero busy-wait. O bot é I/O-bound pelo cooldown de qualquer forma
    // (ADR-0004), então o custo é irrelevante.
    //
    // Segurança: retry em 429 é seguro para AÇÕES porque 429 = requisição rejeitada
    // ANTES de ser processada — a ação não aconteceu, reenviar não duplica efeito.
    async fn send_with_retry(
        &self,
        build: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, GameError> {
        let mut attempt: u32 = 0;
        loop {
            // Sem limitador: exatamente o caminho de antes. Com: monta a Request para saber método
            // e rota, pega as fichas e só então envia (build_split devolve o MESMO Client do
            // builder, então pool e tetos de tempo continuam os de `self.http`).
            let (resp, bucket) = match &self.limiter {
                None => (build().send().await?, None),
                Some(budget) => {
                    let (client, req) = build().build_split();
                    let req = req?;
                    let bucket = bucket_for(req.method(), req.url().path());
                    budget.acquire_request(bucket).await;
                    (client.execute(req).await?, Some((budget, bucket)))
                }
            };
            if resp.status().as_u16() != 429 {
                return Ok(resp); // sucesso OU erro não-429 → deixa `handle` tratar
            }
            // 429 real: zera o balde do endpoint — os próximos pedidos (de TODOS os personagens)
            // saem no ritmo da recarga, sem rajada, até a janela do servidor se recuperar.
            // Com Retry-After, o balde COMPARTILHADO fica parado por esse tempo (teto 60 s): não
            // adianta outro personagem tentar no meio.
            if let Some((budget, bucket)) = bucket {
                let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok()).map(Duration::from_secs);
                budget.on_429_retry_after(bucket, retry_after);
            }
            attempt += 1;
            if attempt >= MAX_ATTEMPTS {
                // Propaga a mensagem REAL do corpo do 429 (a API manda um ErrorBody
                // igual a qualquer outro erro) em vez de sintetizar um texto genérico —
                // preserva o detalhe de diagnóstico (ex.: qual rota exata rate-limitou).
                // Se o corpo não vier ou não for o shape esperado, cai no texto genérico.
                let message = resp
                    .bytes()
                    .await
                    .ok()
                    .and_then(|b| serde_json::from_slice::<ErrorEnvelope>(&b).ok())
                    .map(|env| env.error.message)
                    .unwrap_or_else(|| format!("429 after {MAX_ATTEMPTS} attempts"));
                return Err(GameError::RateLimited { message });
            }
            // Honra Retry-After (segundos, com teto) se presente; senão exponencial 200/400ms.
            let backoff = backoff_for(
                resp.headers().get("retry-after").and_then(|v| v.to_str().ok()),
                attempt,
            );
            tokio::time::sleep(backoff).await;
        }
    }
}

// Balde de taxa de uma request pela rota (o path da URL, sem base). Ações (`POST /my/{nome}/action/…`)
// → Action; chamadas de CONTA (detalhes/taxas da conta, criar/apagar personagem — o bot nunca
// cria nem apaga, mas a regra fica completa) → Account; o resto (catálogos públicos, `GET /my/…`,
// `/characters/{nome}`) → Data. Função livre: testável sem servidor.
// PERF: só comparações de prefixo/sufixo no &str do path, sem alocar.
fn bucket_for(method: &reqwest::Method, path: &str) -> Bucket {
    let account = path == "/my/details" || path == "/my/rates" || path.starts_with("/my/change_password")
        || path.starts_with("/accounts") || path == "/characters/create" || path == "/characters/delete"
        || path == "/token";
    if account {
        Bucket::Account
    } else if *method == reqwest::Method::POST && path.starts_with("/my/") && path.contains("/action/") {
        Bucket::Action
    } else {
        Bucket::Data
    }
}

const MAX_ATTEMPTS: u32 = 3;
const BASE_BACKOFF_MS: u64 = 200;
// Teto pro Retry-After que o SERVIDOR manda: é um valor vindo de fora (bug de
// proxy, resposta corrompida, ou o próprio servidor pedindo uma espera enorme)
// que não deveríamos confiar sem limite — sem teto, uma única tentativa do retry
// "rápido" de 3 poderia dormir uma duração arbitrária.
const MAX_RETRY_AFTER_SECS: u64 = 10;

// Calcula o backoff antes do próximo retry. Função livre (sem &self) pra ser
// testável sem subir servidor nem dormir de verdade — só aritmética pura.
// PERF: parse do header é trivial; << (attempt-1) é shift de bit.
fn backoff_for(retry_after_header: Option<&str>, attempt: u32) -> Duration {
    retry_after_header
        .and_then(|s| s.parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)))
        .unwrap_or_else(|| Duration::from_millis(BASE_BACKOFF_MS << (attempt - 1)))
}

fn parse_body<T: DeserializeOwned>(status: reqwest::StatusCode, bytes: &[u8]) -> Result<T, GameError> {
    if status.is_success() {
        Ok(serde_json::from_slice(bytes)?)
    } else {
        let envelope: ErrorEnvelope = serde_json::from_slice(bytes)?;
        Err(map_error_code(envelope.error.code, envelope.error.message))
    }
}

impl ActionClient for HttpGameClient {
    async fn get_character(&self, name: &str) -> Result<Character, GameError> {
        let url = format!("{}/characters/{}", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<Character> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    // move_character e gather ainda faltam — sua vez de novo
    async fn move_character(&self, name: &str, x: i32, y: i32) -> Result<MoveData, GameError> {
        let url = format!("{}/my/{}/action/move", self.base_url, name);
        // PERF: json!{} monta um serde_json::Value (árvore dinâmica com Map +
        // chaves String no heap) só pra serializar em seguida. Num hot path, um
        // struct tipado `#[derive(Serialize)] struct MoveBody { x: i32, y: i32 }`
        // serializaria direto pros bytes, sem a árvore intermediária (menos alloc,
        // e checado em compilação). Aqui é cold path (1 req por cooldown), então o
        // json! é aceitável e mais curto.
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!({ "x": x, "y": y }))
        }).await?;
        let envelope: Envelope<MoveData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn gather(&self, name: &str) -> Result<GatherData, GameError> {
        let url = format!("{}/my/{}/action/gathering", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<GatherData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn rest(&self, name: &str) -> Result<RestData, GameError> {
        let url = format!("{}/my/{}/action/rest", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<RestData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn deposit_item(&self, name: &str, code: &str, quantity: i32) -> Result<DepositData, GameError> {
        // Verificado ao vivo (Step 1): a rota real é `/action/bank/deposit/item`
        // (não `/action/bank/deposit` como o brief presumia — essa deu 404). O
        // corpo é um ARRAY de {code, quantity} (a API aceita depositar vários
        // itens de uma vez, até 20; cooldown = 3s * itens DIFERENTES). Enviamos
        // um array de 1 elemento por chamada — deposit_item continua sendo a
        // unidade testada; o sweep em game::deposit itera item a item.
        let url = format!("{}/my/{}/action/bank/deposit/item", self.base_url, name);
        // PERF: json! monta um Value dinâmico (mesma nota de move_character). Cold
        // path (1 req por item depositado); tipar um struct Serialize evitaria a
        // árvore intermediária, mas aqui o json! é mais curto e o custo é irrelevante.
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!([{ "code": code, "quantity": quantity }]))
        }).await?;
        let envelope: Envelope<DepositData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn fight(&self, name: &str) -> Result<FightData, GameError> {
        // Body FightRequestSchema{participants} é só para party — bot solo omite.
        let url = format!("{}/my/{}/action/fight", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<FightData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn craft(&self, name: &str, code: &str, quantity: i32) -> Result<CraftData, GameError> {
        let url = format!("{}/my/{}/action/crafting", self.base_url, name);
        // PERF: json! monta Value dinâmico (mesma nota de move_character); cold
        // path (1 req por craft). Struct tipado evitaria a árvore intermediária —
        // anotado, não vale aqui.
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!({ "code": code, "quantity": quantity }))
        }).await?;
        let envelope: Envelope<CraftData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn withdraw(&self, name: &str, code: &str, quantity: i32) -> Result<WithdrawData, GameError> {
        // Simétrico ao deposit: body é ARRAY de {code, quantity}.
        let url = format!("{}/my/{}/action/bank/withdraw/item", self.base_url, name);
        // PERF: json! monta Value dinâmico (mesma nota de deposit_item); cold
        // path (1 req por item retirado).
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!([{ "code": code, "quantity": quantity }]))
        }).await?;
        let envelope: Envelope<WithdrawData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn recycle(&self, name: &str, code: &str, quantity: i32) -> Result<RecycleData, GameError> {
        let url = format!("{}/my/{}/action/recycling", self.base_url, name);
        // PERF: json! monta Value dinâmico (mesma nota de move_character); cold
        // path (1 req por recycle).
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!({ "code": code, "quantity": quantity }))
        }).await?;
        let envelope: Envelope<RecycleData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn use_item(&self, name: &str, code: &str, quantity: i32) -> Result<UseData, GameError> {
        // PERF: json! via post_action (Value dinâmico); cold path (1 req por cooldown).
        self.post_action(name, "use", serde_json::json!({ "code": code, "quantity": quantity })).await
    }

    async fn equip(&self, name: &str, code: &str, slot: &str, quantity: i32) -> Result<EquipData, GameError> {
        let url = format!("{}/my/{}/action/equip", self.base_url, name);
        // Corpo é ARRAY (até 20 itens); equipamos 1 por ação.
        // PERF: json! monta Value dinâmico (mesma nota de withdraw); cold path.
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!([{ "code": code, "slot": slot, "quantity": quantity }]))
        }).await?;
        let envelope: Envelope<EquipData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn unequip(&self, name: &str, slot: &str, quantity: i32) -> Result<UnequipData, GameError> {
        let url = format!("{}/my/{}/action/unequip", self.base_url, name);
        // Corpo é ARRAY; desequipamos 1 slot por ação.
        // PERF: json! monta Value dinâmico; cold path (limitado pelo cooldown de 3s).
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!([{ "slot": slot, "quantity": quantity }]))
        }).await?;
        let envelope: Envelope<UnequipData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn task_new(&self, name: &str) -> Result<TaskData, GameError> {
        let url = format!("{}/my/{}/action/task/new", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<TaskData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn task_complete(&self, name: &str) -> Result<TaskCompleteData, GameError> {
        let url = format!("{}/my/{}/action/task/complete", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<TaskCompleteData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn task_trade(&self, name: &str, code: &str, quantity: i32) -> Result<TaskTradeData, GameError> {
        let url = format!("{}/my/{}/action/task/trade", self.base_url, name);
        // PERF: json! monta Value dinâmico (mesma nota de craft); cold path.
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!({ "code": code, "quantity": quantity }))
        }).await?;
        let envelope: Envelope<TaskTradeData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn task_cancel(&self, name: &str) -> Result<TaskCancelData, GameError> {
        let url = format!("{}/my/{}/action/task/cancel", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<TaskCancelData> = self.handle(resp).await?;
        Ok(envelope.data)
    }

    async fn get_bank_items(&self, item_code: &str) -> Result<Vec<ItemStack>, GameError> {
        let mut all = Vec::new();
        let mut page = 1;
        loop {
            // item_code vazio = banco inteiro (o filtro é opcional na API). Usado pela L1 para
            // ler a gear do banco numa só chamada paginada em vez de 1 GET por código.
            let url = if item_code.is_empty() {
                format!("{}/my/bank/items?page={}&size=100", self.base_url, page)
            } else {
                format!("{}/my/bank/items?item_code={}&page={}&size=100", self.base_url, item_code, page)
            };
            let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
            let env: PagedEnvelope<ItemStack> = self.handle(resp).await?;
            all.extend(env.data);
            if page >= env.pages { break; }
            page += 1;
        }
        Ok(all)
    }

    // ---- Mercado (slice 4) — rotas e corpos conforme o OpenAPI (GEBuyOrderSchema,
    // GEOrderCreationSchema, GEBuyOrderCreationSchema, GECancelOrderSchema, GEFillBuyOrderSchema,
    // NpcMerchantBuySchema, DepositWithdrawGoldSchema). Corpos são OBJETOS (não arrays). ----
    async fn ge_buy(&self, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError> {
        self.post_action(name, "grandexchange/buy", serde_json::json!({ "id": id, "quantity": quantity })).await
    }

    async fn ge_create_sell_order(&self, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError> {
        self.post_action(name, "grandexchange/create_sell_order",
            serde_json::json!({ "code": code, "quantity": quantity, "price": price })).await
    }

    async fn ge_create_buy_order(&self, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError> {
        self.post_action(name, "grandexchange/create_buy_order",
            serde_json::json!({ "code": code, "quantity": quantity, "price": price })).await
    }

    async fn ge_cancel(&self, name: &str, id: &str) -> Result<GeTransactionData, GameError> {
        self.post_action(name, "grandexchange/cancel", serde_json::json!({ "id": id })).await
    }

    async fn ge_fill(&self, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError> {
        self.post_action(name, "grandexchange/fill", serde_json::json!({ "id": id, "quantity": quantity })).await
    }

    async fn npc_buy(&self, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError> {
        self.post_action(name, "npc/buy", serde_json::json!({ "code": code, "quantity": quantity })).await
    }

    async fn npc_sell(&self, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError> {
        self.post_action(name, "npc/sell", serde_json::json!({ "code": code, "quantity": quantity })).await
    }

    async fn deposit_gold(&self, name: &str, quantity: i32) -> Result<BankGoldData, GameError> {
        self.post_action(name, "bank/deposit/gold", serde_json::json!({ "quantity": quantity })).await
    }

    async fn withdraw_gold(&self, name: &str, quantity: i32) -> Result<BankGoldData, GameError> {
        self.post_action(name, "bank/withdraw/gold", serde_json::json!({ "quantity": quantity })).await
    }

    async fn get_my_ge_orders(&self) -> Result<Vec<GeOrder>, GameError> {
        // Autenticada (bearer anexado por get_all_pages como em todo GET).
        self.get_all_pages("my/grandexchange/orders").await
    }

    async fn get_my_ge_history(&self) -> Result<Vec<GeHistoryEntry>, GameError> {
        // Como no histórico por item, 404 = nenhum negócio nos últimos 7 dias.
        match self.get_all_pages("my/grandexchange/history").await {
            Err(GameError::Api { code: 404, .. }) => Ok(Vec::new()),
            other => other,
        }
    }

    async fn get_pending_items(&self) -> Result<Vec<PendingItem>, GameError> {
        self.get_all_pages("my/pending_items").await
    }

    // Só o `total` da 1ª página: nº de itens distintos no banco com 1 leitura.
    async fn get_bank_slots_used(&self) -> Result<u32, GameError> {
        #[derive(serde::Deserialize)]
        struct Total { total: u32 }
        let url = format!("{}/my/bank/items?page=1&size=1", self.base_url);
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
        let page: Total = self.handle(resp).await?;
        Ok(page.total)
    }

    async fn get_bank_details(&self) -> Result<crate::models::BankDetails, GameError> {
        let url = format!("{}/my/bank", self.base_url);
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<crate::models::BankDetails> = self.handle(resp).await?;
        Ok(envelope.data)
    }
}

impl DataClient for HttpGameClient {
    fn rate_budget(&self) -> Option<Arc<RateBudget>> { self.limiter.clone() }

    async fn get_resources(&self) -> Result<Vec<Resource>, GameError> {
        self.get_all_pages("resources").await
    }
    async fn get_maps(&self) -> Result<Vec<MapTile>, GameError> {
        self.get_all_pages("maps").await
    }
    async fn get_server_version(&self) -> Result<String, GameError> {
        // Verificado ao vivo (Step 1): GET / → data.version + data.season.number.
        // Compomos os dois na chave de cache: uma nova season invalida o mundo.
        let url = format!("{}/", self.base_url);
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<serde_json::Value> = self.handle(resp).await?;
        let version = envelope.data.get("version").and_then(|v| v.as_str()).unwrap_or("unknown");
        // season.number é inteiro; formatamos como sufixo "#s{n}". Se ausente,
        // caímos pra bare version (sem sufixo) — ver o `None` do match abaixo.
        let season = envelope.data.get("season").and_then(|s| s.get("number")).and_then(|n| n.as_i64());
        let key = match season {
            Some(n) => format!("{}#s{}", version, n),
            None => version.to_string(),
        };
        Ok(key)
    }

    async fn get_items(&self) -> Result<Vec<Item>, GameError> {
        self.get_all_pages("items").await
    }
    async fn get_monsters(&self) -> Result<Vec<Monster>, GameError> {
        self.get_all_pages("monsters").await
    }
    // Verificado ao vivo: `npcs` bare 404; a rota real é `npcs/details`.
    async fn get_npcs(&self) -> Result<Vec<Npc>, GameError> {
        self.get_all_pages("npcs/details").await
    }
    // Verificado ao vivo: `tasks` bare 404; a rota real é `tasks/list`.
    async fn get_tasks(&self) -> Result<Vec<Task>, GameError> {
        self.get_all_pages("tasks/list").await
    }

    // PERF: lê o livro INTEIRO (todas as contas/itens) em vez de filtrar por `code` na query:
    // 1 leitura paginada serve a todos os itens da cadeia num refresh (Market, Task 2/5) — N
    // GETs filtrados custariam N× o rate limit de dados (200/min por IP).
    async fn get_ge_orders(&self) -> Result<Vec<GeOrder>, GameError> {
        self.get_all_pages("grandexchange/orders").await
    }

    async fn get_ge_history(&self, code: &str) -> Result<Vec<GeHistoryEntry>, GameError> {
        // OpenAPI: 404 "item history not found" — sem vendas nos últimos 7 dias (ou código
        // inexistente). Para o bot é "sem histórico" (preço sem referência): Vec vazio, não erro.
        match self.get_all_pages(&format!("grandexchange/history/{}", code)).await {
            Err(GameError::Api { code: 404, .. }) => Ok(Vec::new()),
            other => other,
        }
    }

    async fn get_npc_items(&self) -> Result<Vec<NpcItem>, GameError> {
        self.get_all_pages("npcs/items").await
    }

    async fn get_active_events(&self) -> Result<Vec<ActiveEvent>, GameError> {
        self.get_all_pages("events/active").await
    }

    async fn get_achievements(&self) -> Result<Vec<Achievement>, GameError> {
        self.get_all_pages("achievements").await
    }

    // `account` vem do campo `account` do personagem (API), restrito a [a-zA-Z0-9_-]: seguro no path.
    async fn get_account_achievements(&self, account: &str) -> Result<Vec<AccountAchievement>, GameError> {
        self.get_all_pages(&format!("accounts/{account}/achievements")).await
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use wiremock::matchers::{method, path};

    fn char_json() -> serde_json::Value {
        serde_json::json!({ "data": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 } })
    }

    #[tokio::test]
    async fn retry_recupera_apos_429() {
        let server = MockServer::start().await;
        // 1ª resposta 429, 2ª 200. `up_to_n_times(1)` na 429 + mount da 200 depois.
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(429))
            .up_to_n_times(1).mount(&server).await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(200).set_body_json(char_json()))
            .mount(&server).await;

        let client = HttpGameClient::new(server.uri(), "tok");
        let c = client.get_character("A").await.unwrap();
        assert_eq!(c.name, "A");
    }

    #[tokio::test]
    async fn retry_esgota_e_devolve_rate_limited() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(429)).mount(&server).await;

        let client = HttpGameClient::new(server.uri(), "tok");
        let err = client.get_character("A").await.unwrap_err();
        assert!(matches!(err, GameError::RateLimited { .. }));
    }

    #[tokio::test]
    async fn retry_esgotado_propaga_mensagem_real_do_corpo_429() {
        // Antes: a mensagem era sempre sintética ("429 after N attempts"), perdendo
        // qualquer detalhe que a API tivesse mandado no corpo do 429.
        let server = MockServer::start().await;
        let body = serde_json::json!({ "error": { "code": 429, "message": "Rate limit exceeded for /characters/A." } });
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(429).set_body_json(body)).mount(&server).await;

        let client = HttpGameClient::new(server.uri(), "tok");
        let err = client.get_character("A").await.unwrap_err();
        assert!(matches!(err, GameError::RateLimited { message } if message == "Rate limit exceeded for /characters/A."));
    }

    #[test]
    fn backoff_sem_retry_after_usa_exponencial() {
        assert_eq!(backoff_for(None, 1), Duration::from_millis(200));
        assert_eq!(backoff_for(None, 2), Duration::from_millis(400));
    }

    #[test]
    fn backoff_respeita_retry_after_pequeno() {
        assert_eq!(backoff_for(Some("3"), 1), Duration::from_secs(3));
    }

    #[test]
    fn backoff_limita_retry_after_grande_ao_teto() {
        // Um Retry-After absurdo (bug de proxy, resposta corrompida, ou o próprio
        // servidor) não deveria travar o personagem por essa duração inteira.
        assert_eq!(backoff_for(Some("999999"), 1), Duration::from_secs(MAX_RETRY_AFTER_SECS));
    }

    #[test]
    fn backoff_com_header_nao_numerico_cai_no_exponencial() {
        assert_eq!(backoff_for(Some("not-a-number"), 1), Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use wiremock::matchers::{method, path, body_json, query_param};

    #[tokio::test]
    async fn equip_envia_body_array_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "equip" },
            "items": [ { "code": "copper_dagger", "slot": "weapon", "quantity": 1 } ],
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 0, "y": 0, "weapon_slot": "copper_dagger" }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/equip"))
            .and(body_json(serde_json::json!([{ "code": "copper_dagger", "slot": "weapon", "quantity": 1 }])))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.equip("A", "copper_dagger", "weapon", 1).await.unwrap();
        assert_eq!(d.character.weapon_slot, "copper_dagger");
    }

    #[tokio::test]
    async fn equip_utility_envia_quantity() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "equip" },
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 0, "y": 0 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/equip"))
            .and(body_json(serde_json::json!([{ "code": "small_health_potion", "slot": "utility1", "quantity": 5 }])))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        client.equip("A", "small_health_potion", "utility1", 5).await.unwrap();
    }

    #[tokio::test]
    async fn unequip_envia_body_array_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "unequip" },
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 0, "y": 0, "weapon_slot": "" }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/unequip"))
            .and(body_json(serde_json::json!([{ "slot": "helmet", "quantity": 1 }])))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.unequip("A", "helmet", 1).await.unwrap();
        assert_eq!(d.character.name, "A");
    }

    #[tokio::test]
    async fn task_trade_envia_body_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "task" },
            "trade": { "code": "copper_bar", "quantity": 10 },
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 4, "y": 13,
                           "task": "copper_bar", "task_type": "items", "task_progress": 10, "task_total": 30 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/task/trade"))
            .and(body_json(serde_json::json!({ "code": "copper_bar", "quantity": 10 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.task_trade("A", "copper_bar", 10).await.unwrap();
        assert_eq!(d.character.active_task().unwrap().progress, 10);
    }

    #[tokio::test]
    async fn task_cancel_posta_sem_corpo_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "task" },
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 4, "y": 13 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/task/cancel"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        assert!(client.task_cancel("A").await.unwrap().character.active_task().is_none());
    }

    #[tokio::test]
    async fn task_new_posta_sem_corpo_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "task" },
            "task": { "code": "chicken", "type": "monsters", "total": 107, "rewards": { "items": [], "gold": 200 } },
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 1, "y": 2,
                           "task": "chicken", "task_type": "monsters", "task_progress": 0, "task_total": 107 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/task/new"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.task_new("A").await.unwrap();
        assert_eq!(d.extra.task.total, 107);
        assert_eq!(d.character.active_task().unwrap().code, "chicken");
    }

    #[tokio::test]
    async fn task_complete_posta_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "task" },
            "rewards": { "items": [ { "code": "tasks_coin", "quantity": 3 } ], "gold": 200 },
            "character": { "name": "A", "level": 2, "hp": 1, "max_hp": 1, "x": 1, "y": 2 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/task/complete"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.task_complete("A").await.unwrap();
        assert!(d.character.active_task().is_none());
    }

    #[tokio::test]
    async fn fight_desserializa_resposta() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 10, "remaining_seconds": 10, "started_at": "t", "expiration": "t", "reason": "fight" },
            "fight": { "result": "win", "turns": 2, "opponent": "chicken", "logs": [],
                       "characters": [ { "character_name": "A", "xp": 20, "gold": 5, "drops": [], "final_hp": 90 } ] },
            "characters": [ { "name": "A", "level": 1, "hp": 90, "max_hp": 100, "x": 0, "y": 0 } ]
        }});
        Mock::given(method("POST")).and(path("/my/A/action/fight"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.fight("A").await.unwrap();
        assert_eq!(d.fight.result, "win");
    }

    #[tokio::test]
    async fn craft_envia_body_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 20, "remaining_seconds": 20, "started_at": "t", "expiration": "t", "reason": "crafting" },
            "details": { "xp": 30, "items": [ { "code": "copper_dagger", "quantity": 1 } ] },
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/crafting"))
            .and(body_json(serde_json::json!({ "code": "copper_dagger", "quantity": 1 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.craft("A", "copper_dagger", 1).await.unwrap();
        assert_eq!(d.extra.details.xp, 30);
    }

    #[tokio::test]
    async fn withdraw_envia_body_array_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "withdraw" },
            "items": [ { "code": "copper_ore", "quantity": 10 } ],
            "bank":  [ { "code": "copper_ore", "quantity": 90 } ],
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/bank/withdraw/item"))
            .and(body_json(serde_json::json!([{ "code": "copper_ore", "quantity": 10 }])))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.withdraw("A", "copper_ore", 10).await.unwrap();
        assert_eq!(d.extra.items[0].quantity, 10);
        assert_eq!(d.extra.bank[0].quantity, 90);
    }

    #[tokio::test]
    async fn recycle_envia_body_e_desserializa() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 5, "remaining_seconds": 5, "started_at": "t", "expiration": "t", "reason": "recycling" },
            "details": { "items": [ { "code": "copper", "quantity": 2 } ], "enhanced": false, "gold": 0 },
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/recycling"))
            .and(body_json(serde_json::json!({ "code": "copper", "quantity": 2 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.recycle("A", "copper", 2).await.unwrap();
        assert_eq!(d.extra.details.items[0].quantity, 2);
        assert!(!d.extra.details.enhanced);
    }

    #[tokio::test]
    async fn use_item_envia_body_e_desserializa() {
        let server = MockServer::start().await;
        // Shape do OpenAPI (UseItemSchema): cooldown + item + character.
        let body = serde_json::json!({ "data": {
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "use" },
            "item": { "code": "apple", "name": "Apple", "level": 1, "type": "consumable" },
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }});
        Mock::given(method("POST")).and(path("/my/A/action/use"))
            .and(body_json(serde_json::json!({ "code": "apple", "quantity": 3 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).expect(1).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.use_item("A", "apple", 3).await.unwrap();
        assert_eq!(d.character.hp, 10);
        assert_eq!(d.cooldown.total_seconds, 3);
    }

    #[tokio::test]
    async fn get_items_pagina() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "name":"Copper","code":"copper","level":1,"type":"resource","subtype":"","description":"","tradeable":true,"recyclable":false,"craft":null } ], "total":1,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let items = client.get_items().await.unwrap();
        assert_eq!(items[0].code, "copper");
    }

    #[tokio::test]
    async fn get_monsters_pagina() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ {
            "code": "chicken", "name": "Chicken", "level": 1, "hp": 60,
            "attack_fire": 0, "attack_earth": 0, "attack_water": 0, "attack_air": 4,
            "res_fire": 0, "res_earth": 0, "res_water": 0, "res_air": 0,
            "min_gold": 0, "max_gold": 1,
            "drops": [ { "code": "feather", "rate": 8, "min_quantity": 1, "max_quantity": 2 } ]
        } ], "total":1,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/monsters"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let monsters = client.get_monsters().await.unwrap();
        assert_eq!(monsters[0].code, "chicken");
        assert_eq!(monsters[0].drops[0].code, "feather");
    }

    #[tokio::test]
    async fn get_npcs_pagina_usa_rota_details() {
        // Rota real verificada ao vivo: `npcs` bare 404, a correta é `npcs/details`.
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "code": "wandering_merchant", "name": "Wandering Merchant", "type": "merchant" } ], "total":1,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/npcs/details"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let npcs = client.get_npcs().await.unwrap();
        assert_eq!(npcs[0].code, "wandering_merchant");
    }

    #[tokio::test]
    async fn get_tasks_pagina_usa_rota_list() {
        // Rota real verificada ao vivo: `tasks` bare 404, a correta é `tasks/list`.
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ {
            "code": "kill_chickens", "level": 1, "type": "monsters",
            "min_quantity": 5, "max_quantity": 10, "skill": null
        } ], "total":1,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/tasks/list"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let tasks = client.get_tasks().await.unwrap();
        assert_eq!(tasks[0].code, "kill_chickens");
        assert!(tasks[0].skill.is_none());
    }

    #[tokio::test]
    async fn get_bank_items_filtra_por_item_code_e_pagina() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "code": "copper_ore", "quantity": 42 } ], "total":1,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/my/bank/items"))
            .and(query_param("item_code", "copper_ore"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let items = client.get_bank_items("copper_ore").await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].code, "copper_ore");
        assert_eq!(items[0].quantity, 42);
    }

    // ---- Mercado (slice 4): GE + NPC + ouro no banco ----

    fn cd_json(reason: &str) -> serde_json::Value {
        serde_json::json!({ "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": reason })
    }

    fn hero_json(gold: i32) -> serde_json::Value {
        serde_json::json!({ "name": "A", "level": 5, "hp": 10, "max_hp": 10, "x": 5, "y": 1, "gold": gold })
    }

    fn ge_order_json(id: &str, type_: &str, account: Option<&str>, code: &str, quantity: i32, price: i32) -> serde_json::Value {
        serde_json::json!({ "id": id, "type": type_, "account": account, "code": code,
                            "quantity": quantity, "price": price, "created_at": "2026-11-18T00:00:00Z" })
    }

    #[tokio::test]
    async fn get_ge_orders_aggregates_pages() {
        let server = MockServer::start().await;
        let p1 = serde_json::json!({ "data": [ ge_order_json("o1", "sell", Some("acc1"), "copper_bar", 5, 80) ],
                                     "total": 2, "page": 1, "size": 1, "pages": 2 });
        // Conta de ordem pode vir null (o schema marca `account` como nullable).
        let p2 = serde_json::json!({ "data": [ ge_order_json("o2", "buy", None, "ash_plank", 10, 12) ],
                                     "total": 2, "page": 2, "size": 1, "pages": 2 });
        Mock::given(method("GET")).and(path("/grandexchange/orders")).and(query_param("page", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(p1)).mount(&server).await;
        Mock::given(method("GET")).and(path("/grandexchange/orders")).and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(p2)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let orders = client.get_ge_orders().await.unwrap();
        assert_eq!(orders.len(), 2);
        assert_eq!(orders[0].id, "o1");
        assert!(orders[0].is_sell());
        assert_eq!(orders[0].account.as_deref(), Some("acc1"));
        assert_eq!(orders[0].price, 80);
        assert!(orders[1].is_buy());
        assert_eq!(orders[1].account, None);
    }

    #[tokio::test]
    async fn get_ge_history_reads_code_route_and_pages() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ {
            "order_id": "o9", "seller": "s", "buyer": "b", "code": "copper_bar",
            "quantity": 3, "price": 75, "sold_at": "2026-11-17T10:00:00Z"
        } ], "total": 1, "page": 1, "size": 100, "pages": 1 });
        Mock::given(method("GET")).and(path("/grandexchange/history/copper_bar"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let h = client.get_ge_history("copper_bar").await.unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].order_id, "o9");
        assert_eq!(h[0].price, 75);
        assert_eq!(h[0].quantity, 3);
    }

    #[tokio::test]
    async fn get_ge_history_404_is_empty_history() {
        // OpenAPI: 404 "item history not found" — item sem vendas nos últimos 7 dias. Para o bot
        // isso é "sem histórico" (preço sem referência), não um erro que derruba o refresh.
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/grandexchange/history/rare_thing"))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!(
                { "error": { "code": 404, "message": "Item history not found." } })))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        assert!(client.get_ge_history("rare_thing").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_my_ge_history_reads_account_route_and_404_is_empty() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "order_id": "o1", "seller": "me", "buyer": "x", "code": "sap",
            "quantity": 10, "price": 2, "sold_at": "2026-11-28T12:50:00Z" } ], "total": 1, "page": 1, "size": 100, "pages": 1 });
        Mock::given(method("GET")).and(path("/my/grandexchange/history"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).up_to_n_times(1).mount(&server).await;
        Mock::given(method("GET")).and(path("/my/grandexchange/history"))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({ "error": { "code": 404, "message": "nada" } })))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let h = client.get_my_ge_history().await.unwrap();
        assert_eq!((h[0].order_id.as_str(), h[0].quantity, h[0].price), ("o1", 10, 2));
        assert!(client.get_my_ge_history().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_pending_items_parses_openapi_shape() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "id": "p1", "account": "me", "source": "achievement", "source_id": "x",
            "description": "Reward", "gold": 0, "items": [ { "code": "golden_egg", "quantity": 2 } ],
            "created_at": "2026-11-28T00:00:00Z", "claimed_at": null } ], "total": 1, "page": 1, "size": 100, "pages": 1 });
        Mock::given(method("GET")).and(path("/my/pending_items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let p = HttpGameClient::new(server.uri(), "tok").get_pending_items().await.unwrap();
        assert_eq!((p[0].source.as_str(), p[0].items[0].code.as_str(), p[0].items[0].quantity), ("achievement", "golden_egg", 2));
        assert_eq!(p[0].claimed_at, None);
    }

    #[tokio::test]
    async fn get_bank_slots_used_reads_the_page_total() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "code": "sap", "quantity": 1 } ], "total": 12, "page": 1, "size": 1, "pages": 12 });
        Mock::given(method("GET")).and(path("/my/bank/items")).and(query_param("size", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        assert_eq!(HttpGameClient::new(server.uri(), "tok").get_bank_slots_used().await.unwrap(), 12);
    }

    #[tokio::test]
    async fn get_active_events_parses_code_and_expiration() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "name": "Herbal", "code": "herbal_merchant", "map": {}, "previous_map": {},
            "duration": 60, "expiration": "2026-12-05T10:41:00Z", "created_at": "2026-12-05T09:41:00Z" } ],
            "total": 1, "page": 1, "size": 100, "pages": 1 });
        Mock::given(method("GET")).and(path("/events/active"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let e = HttpGameClient::new(server.uri(), "tok").get_active_events().await.unwrap();
        assert_eq!((e[0].code.as_str(), e[0].expiration.as_str()), ("herbal_merchant", "2026-12-05T10:41:00Z"));
    }

    #[tokio::test]
    async fn get_npc_items_parses_null_prices() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [
            { "code": "apple", "npc": "fish_merchant", "currency": "gold", "buy_price": 10, "sell_price": null },
            { "code": "tasks_ring", "npc": "tasks_trader", "currency": "tasks_coin", "buy_price": null, "sell_price": 3 }
        ], "total": 2, "page": 1, "size": 100, "pages": 1 });
        Mock::given(method("GET")).and(path("/npcs/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let items = client.get_npc_items().await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].buy_price, Some(10));
        assert_eq!(items[0].sell_price, None);
        assert_eq!(items[1].currency, "tasks_coin");
        assert_eq!(items[1].buy_price, None);
        assert_eq!(items[1].sell_price, Some(3));
    }

    #[tokio::test]
    async fn get_my_ge_orders_reads_account_route() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ ge_order_json("mine1", "sell", Some("me"), "copper_bar", 2, 90) ],
                                       "total": 1, "page": 1, "size": 100, "pages": 1 });
        Mock::given(method("GET")).and(path("/my/grandexchange/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let mine = client.get_my_ge_orders().await.unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].id, "mine1");
    }

    // GETransactionListSchema: cooldown + order(GETransactionSchema) + character.
    fn ge_tx_body(id: &str, code: &str, quantity: i32, price: i32, gold: i32) -> serde_json::Value {
        serde_json::json!({ "data": {
            "cooldown": cd_json("buy_ge"),
            "order": { "id": id, "code": code, "quantity": quantity, "price": price, "total_price": quantity * price },
            "character": hero_json(gold)
        }})
    }

    #[tokio::test]
    async fn ge_buy_sends_id_and_quantity_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/grandexchange/buy"))
            .and(body_json(serde_json::json!({ "id": "o1", "quantity": 5 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(ge_tx_body("o1", "copper_bar", 5, 80, 600)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.ge_buy("A", "o1", 5).await.unwrap();
        assert_eq!(d.extra.order.id, "o1");
        assert_eq!(d.extra.order.total_price, 400);
        assert_eq!(d.character.gold, 600);
    }

    #[tokio::test]
    async fn ge_create_sell_order_body() {
        let server = MockServer::start().await;
        // GEOrderTransactionSchema: cooldown + order(GEOrderCreatedSchema) + character.
        let body = serde_json::json!({ "data": {
            "cooldown": cd_json("sell_ge"),
            "order": { "id": "new1", "created_at": "2026-11-18T00:00:00Z", "code": "copper_bar",
                       "quantity": 5, "price": 80, "total_price": 400 },
            "character": hero_json(100)
        }});
        Mock::given(method("POST")).and(path("/my/A/action/grandexchange/create_sell_order"))
            .and(body_json(serde_json::json!({ "code": "copper_bar", "quantity": 5, "price": 80 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.ge_create_sell_order("A", "copper_bar", 5, 80).await.unwrap();
        assert_eq!(d.extra.order.id, "new1");
        assert_eq!(d.extra.order.total_price, 400);
    }

    #[tokio::test]
    async fn ge_create_buy_order_body() {
        let server = MockServer::start().await;
        let body = serde_json::json!({ "data": {
            "cooldown": cd_json("buy_order_ge"),
            "order": { "id": "b1", "created_at": "t", "code": "ash_plank", "quantity": 10, "price": 12, "total_price": 120 },
            "character": hero_json(880)
        }});
        Mock::given(method("POST")).and(path("/my/A/action/grandexchange/create_buy_order"))
            .and(body_json(serde_json::json!({ "code": "ash_plank", "quantity": 10, "price": 12 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.ge_create_buy_order("A", "ash_plank", 10, 12).await.unwrap();
        assert_eq!(d.extra.order.id, "b1");
        assert_eq!(d.character.gold, 880);
    }

    #[tokio::test]
    async fn ge_cancel_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/grandexchange/cancel"))
            .and(body_json(serde_json::json!({ "id": "new1" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(ge_tx_body("new1", "copper_bar", 5, 80, 100)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.ge_cancel("A", "new1").await.unwrap();
        assert_eq!(d.extra.order.quantity, 5);
    }

    #[tokio::test]
    async fn ge_fill_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/grandexchange/fill"))
            .and(body_json(serde_json::json!({ "id": "b9", "quantity": 3 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(ge_tx_body("b9", "ash_plank", 3, 12, 136)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.ge_fill("A", "b9", 3).await.unwrap();
        assert_eq!(d.extra.order.total_price, 36);
    }

    // NpcMerchantTransactionSchema: cooldown + transaction(NpcItemTransactionSchema) + character.
    fn npc_tx_body(code: &str, quantity: i32, price: i32, gold: i32) -> serde_json::Value {
        serde_json::json!({ "data": {
            "cooldown": cd_json("npc"),
            "transaction": { "code": code, "quantity": quantity, "currency": "gold", "price": price, "total_price": quantity * price },
            "character": hero_json(gold)
        }})
    }

    #[tokio::test]
    async fn npc_buy_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/npc/buy"))
            .and(body_json(serde_json::json!({ "code": "apple", "quantity": 4 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(npc_tx_body("apple", 4, 10, 60)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.npc_buy("A", "apple", 4).await.unwrap();
        assert_eq!(d.extra.transaction.total_price, 40);
        assert_eq!(d.extra.transaction.currency, "gold");
    }

    #[tokio::test]
    async fn npc_sell_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/npc/sell"))
            .and(body_json(serde_json::json!({ "code": "feather", "quantity": 7 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(npc_tx_body("feather", 7, 2, 114)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.npc_sell("A", "feather", 7).await.unwrap();
        assert_eq!(d.extra.transaction.quantity, 7);
        assert_eq!(d.character.gold, 114);
    }

    // BankGoldTransactionSchema: cooldown + bank(GoldSchema{quantity}) + character.
    fn gold_body(bank: i32, gold: i32) -> serde_json::Value {
        serde_json::json!({ "data": { "cooldown": cd_json("deposit_gold"), "bank": { "quantity": bank }, "character": hero_json(gold) } })
    }

    #[tokio::test]
    async fn get_bank_details_parses_real_shape() {
        // Shape real (GET /my/bank, visto ao vivo na Task 6): o ouro do BANCO, onde caem as vendas no GE.
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/my/bank"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!(
                {"data":{"slots":50,"expansions":0,"next_expansion_cost":3500,"gold":1296}})))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let b = client.get_bank_details().await.unwrap();
        assert_eq!((b.gold, b.slots, b.expansions, b.next_expansion_cost), (1296, 50, 0, 3500));
    }

    #[tokio::test]
    async fn deposit_gold_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/bank/deposit/gold"))
            .and(body_json(serde_json::json!({ "quantity": 250 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(gold_body(1250, 50)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.deposit_gold("A", 250).await.unwrap();
        assert_eq!(d.extra.bank.quantity, 1250);
        assert_eq!(d.character.gold, 50);
    }

    #[tokio::test]
    async fn withdraw_gold_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/bank/withdraw/gold"))
            .and(body_json(serde_json::json!({ "quantity": 100 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(gold_body(900, 400)))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let d = client.withdraw_gold("A", 100).await.unwrap();
        assert_eq!(d.extra.bank.quantity, 900);
    }

    #[tokio::test]
    async fn ge_buy_wrong_tile_maps_to_not_on_tile_refusal() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/grandexchange/buy"))
            .respond_with(ResponseTemplate::new(598).set_body_json(serde_json::json!(
                { "error": { "code": 598, "message": "Grand Exchange not found on this map." } })))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let err = client.ge_buy("A", "o1", 1).await.unwrap_err();
        assert!(matches!(err, GameError::NotOnTile { .. }), "{err:?}");
        assert!(err.is_market_refusal());
    }

    #[tokio::test]
    async fn get_bank_items_sem_code_lista_o_banco_inteiro() {
        // item_code vazio = banco inteiro: o parâmetro some da query (não vai `item_code=`).
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "code": "copper_ore", "quantity": 42 }, { "code": "iron_sword", "quantity": 1 } ], "total":2,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/my/bank/items"))
            .and(wiremock::matchers::query_param_is_missing("item_code"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let items = client.get_bank_items("").await.unwrap();
        assert_eq!(items.len(), 2);
    }

    // ---- Limitador de taxa (slice 5, Task 5) ----

    fn move_body() -> serde_json::Value {
        serde_json::json!({ "data": { "cooldown": cd_json("movement"), "character": hero_json(0) } })
    }

    #[tokio::test]
    async fn client_without_limiter_unchanged() {
        // Sem limitador: nada de fichas, a request sai na hora (os testes antigos todos passam
        // por aqui sem mudança).
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": hero_json(5) })))
            .mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        assert!(client.limiter().is_none());
        assert_eq!(client.get_character("A").await.unwrap().gold, 5);
    }

    #[tokio::test]
    async fn client_acquires_action_for_action_urls_and_data_for_gets() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/my/A/action/move"))
            .respond_with(ResponseTemplate::new(200).set_body_json(move_body())).mount(&server).await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": hero_json(5) })))
            .mount(&server).await;
        let p1 = serde_json::json!({ "data": [ { "code": "copper_ore", "quantity": 1 } ], "total":2,"page":1,"size":1,"pages":2 });
        let p2 = serde_json::json!({ "data": [ { "code": "iron_ore", "quantity": 1 } ], "total":2,"page":2,"size":1,"pages":2 });
        Mock::given(method("GET")).and(path("/my/bank/items")).and(query_param("page", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(p1)).mount(&server).await;
        Mock::given(method("GET")).and(path("/my/bank/items")).and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(p2)).mount(&server).await;
        Mock::given(method("GET")).and(path("/my/details"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": {} }))).mount(&server).await;

        let budget = std::sync::Arc::new(crate::client::RateBudget::new());
        let client = HttpGameClient::new(server.uri(), "tok").with_limiter(budget.clone());
        use crate::client::Bucket;
        client.move_character("A", 1, 1).await.unwrap();
        assert_eq!((budget.granted(Bucket::Action), budget.granted(Bucket::Data), budget.granted(Bucket::Account)), (1, 0, 1));
        client.get_character("A").await.unwrap();
        assert_eq!((budget.granted(Bucket::Action), budget.granted(Bucket::Data), budget.granted(Bucket::Account)), (1, 1, 2));
        // GET /my/... paginado: 1 ficha de Data POR PÁGINA (cada página é uma request).
        assert_eq!(client.get_bank_items("").await.unwrap().len(), 2);
        assert_eq!((budget.granted(Bucket::Action), budget.granted(Bucket::Data), budget.granted(Bucket::Account)), (1, 3, 4));
        // Chamada de CONTA: só a ficha de Account.
        client.get_raw_data("my/details").await.unwrap();
        assert_eq!((budget.granted(Bucket::Action), budget.granted(Bucket::Data), budget.granted(Bucket::Account)), (1, 3, 5));
    }

    #[test]
    fn bucket_classification_by_method_and_path() {
        use crate::client::Bucket;
        use reqwest::Method;
        assert_eq!(bucket_for(&Method::POST, "/my/A/action/fight"), Bucket::Action);
        assert_eq!(bucket_for(&Method::POST, "/my/A/action/grandexchange/buy"), Bucket::Action);
        assert_eq!(bucket_for(&Method::GET, "/characters/A"), Bucket::Data);
        assert_eq!(bucket_for(&Method::GET, "/my/bank/items"), Bucket::Data);
        assert_eq!(bucket_for(&Method::GET, "/my/grandexchange/orders"), Bucket::Data);
        assert_eq!(bucket_for(&Method::GET, "/items"), Bucket::Data);
        assert_eq!(bucket_for(&Method::GET, "/"), Bucket::Data);
        assert_eq!(bucket_for(&Method::GET, "/my/details"), Bucket::Account);
        assert_eq!(bucket_for(&Method::GET, "/my/rates"), Bucket::Account);
        assert_eq!(bucket_for(&Method::POST, "/characters/create"), Bucket::Account);
        assert_eq!(bucket_for(&Method::POST, "/characters/delete"), Bucket::Account);
        assert_eq!(bucket_for(&Method::GET, "/accounts/x"), Bucket::Account);
    }

    #[tokio::test]
    async fn client_429_drains_the_request_bucket() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(429)).up_to_n_times(1).mount(&server).await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": hero_json(5) })))
            .mount(&server).await;
        let budget = std::sync::Arc::new(crate::client::RateBudget::new());
        let client = HttpGameClient::new(server.uri(), "tok").with_limiter(budget.clone());
        use crate::client::Bucket;
        assert_eq!(client.get_character("A").await.unwrap().gold, 5);
        assert_eq!(budget.drained(Bucket::Data), 1);
        assert_eq!(budget.drained(Bucket::Action), 0);
        // 2 tentativas = 2 fichas (a re-tentativa também é uma request).
        assert_eq!(budget.granted(Bucket::Data), 2);
    }

    #[tokio::test]
    async fn client_429_retry_after_blocks_the_shared_bucket() {
        // Retry-After: 1 → o balde de Data inteiro (não só esta request) fica parado ~1 s.
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1")).up_to_n_times(1).mount(&server).await;
        Mock::given(method("GET")).and(path("/characters/A"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": hero_json(5) })))
            .mount(&server).await;
        let budget = std::sync::Arc::new(crate::client::RateBudget::new());
        let client = HttpGameClient::new(server.uri(), "tok").with_limiter(budget.clone());
        client.get_character("A").await.unwrap();
        let t0 = std::time::Instant::now();
        // Outra request de dados logo depois: espera o resto do bloqueio? Já passou (o retry dormiu
        // 1 s), então sai na hora — mas o bloqueio existiu: drained e a espera medida no retry.
        budget.acquire(crate::client::Bucket::Data).await;
        assert!(t0.elapsed() < std::time::Duration::from_millis(500));
        assert_eq!(budget.drained(crate::client::Bucket::Data), 1);
        assert!(budget.blocked_until_for_test(crate::client::Bucket::Data).is_some());
    }
}

