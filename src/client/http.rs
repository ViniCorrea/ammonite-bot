use serde::de::DeserializeOwned;
use crate::client::error::{map_error_code, ErrorEnvelope};
use crate::client::{ActionClient, DataClient, GameError};
use crate::models::{Character, Envelope, GatherData, MoveData, RestData, DepositData};
use crate::world::models::{Resource, MapTile, PagedEnvelope};

pub struct HttpGameClient {
    // PERF (já aplicado): guardamos UM reqwest::Client e reusamos em toda request.
    // Ele carrega um pool de conexões — reusar mantém keep-alive (reaproveita a
    // conexão TCP+TLS já aberta). Criar Client::new() por request refaria o
    // handshake TLS a cada chamada — caro num código I/O-bound como este.
    http: reqwest::Client,
    base_url: String,
    token: String,
}

impl HttpGameClient {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        HttpGameClient {
            http: reqwest::Client::new(),
            base_url: base_url.into(),
            token: token.into(),
        }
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
            let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
            let env: PagedEnvelope<T> = handle_response(resp).await?;
            all.extend(env.data);
            if page >= env.pages { break; }
            page += 1;
        }
        Ok(all)
    }
}

async fn handle_response<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T, GameError> {
    let status = resp.status();
    let bytes = resp.bytes().await?;

    if status.is_success() {
        Ok(serde_json::from_slice(&bytes)?)
    } else {
        let envelope: ErrorEnvelope = serde_json::from_slice(&bytes)?;
        Err(map_error_code(envelope.error.code, envelope.error.message))
    }
}

impl ActionClient for HttpGameClient {
    async fn get_character(&self, name: &str) -> Result<Character, GameError> {
        let url = format!("{}/characters/{}", self.base_url, name);
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        let envelope: Envelope<Character> = handle_response(resp).await?;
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
        let resp = self.http.post(&url)
            .bearer_auth(&self.token)
            .json(&serde_json::json!({ "x": x, "y": y }))
            .send()
            .await?;
        let envelope: Envelope<MoveData> = handle_response(resp).await?;
        Ok(envelope.data)
    }

    async fn gather(&self, name: &str) -> Result<GatherData, GameError> {
        let url = format!("{}/my/{}/action/gathering", self.base_url, name);
        let resp = self.http.post(&url)
            .bearer_auth(&self.token)
            .send()
            .await?;
        let envelope: Envelope<GatherData> = handle_response(resp).await?;
        Ok(envelope.data)
    }

    async fn rest(&self, name: &str) -> Result<RestData, GameError> {
        let url = format!("{}/my/{}/action/rest", self.base_url, name);
        let resp = self.http.post(&url).bearer_auth(&self.token).send().await?;
        let envelope: Envelope<RestData> = handle_response(resp).await?;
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
        let resp = self.http.post(&url)
            .bearer_auth(&self.token)
            .json(&serde_json::json!([{ "code": code, "quantity": quantity }]))
            .send()
            .await?;
        let envelope: Envelope<DepositData> = handle_response(resp).await?;
        Ok(envelope.data)
    }
}

impl DataClient for HttpGameClient {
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
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        let envelope: Envelope<serde_json::Value> = handle_response(resp).await?;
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
}