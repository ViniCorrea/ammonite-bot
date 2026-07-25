use serde::de::DeserializeOwned;
use crate::client::error::{map_error_code, ErrorEnvelope};
use crate::client::{ActionClient, GameError};
use crate::models::{Character, Envelope, GatherData, MoveData};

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
}