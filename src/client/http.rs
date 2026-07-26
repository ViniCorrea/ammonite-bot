use serde::de::DeserializeOwned;
use std::time::Duration;
use crate::client::error::{map_error_code, ErrorEnvelope};
use crate::client::{ActionClient, DataClient, GameError};
use crate::models::{Character, Envelope, GatherData, MoveData, RestData, DepositData, FightData, CraftData, WithdrawData, RecycleData};
use crate::world::models::{Resource, MapTile, PagedEnvelope, Item, Monster, Npc, Task};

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
            let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
            let env: PagedEnvelope<T> = handle_response(resp).await?;
            all.extend(env.data);
            if page >= env.pages { break; }
            page += 1;
        }
        Ok(all)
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
        const MAX_ATTEMPTS: u32 = 3;
        const BASE_BACKOFF_MS: u64 = 200;
        let mut attempt: u32 = 0;
        loop {
            let resp = build().send().await?;
            if resp.status().as_u16() != 429 {
                return Ok(resp); // sucesso OU erro não-429 → deixa handle_response tratar
            }
            attempt += 1;
            if attempt >= MAX_ATTEMPTS {
                return Err(GameError::RateLimited {
                    message: format!("429 after {MAX_ATTEMPTS} attempts"),
                });
            }
            // Honra Retry-After (segundos) se presente; senão exponencial 200/400ms.
            // PERF: parse do header é trivial; << (attempt-1) é shift de bit.
            let backoff = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_secs)
                .unwrap_or_else(|| Duration::from_millis(BASE_BACKOFF_MS << (attempt - 1)));
            tokio::time::sleep(backoff).await;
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
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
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
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!({ "x": x, "y": y }))
        }).await?;
        let envelope: Envelope<MoveData> = handle_response(resp).await?;
        Ok(envelope.data)
    }

    async fn gather(&self, name: &str) -> Result<GatherData, GameError> {
        let url = format!("{}/my/{}/action/gathering", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<GatherData> = handle_response(resp).await?;
        Ok(envelope.data)
    }

    async fn rest(&self, name: &str) -> Result<RestData, GameError> {
        let url = format!("{}/my/{}/action/rest", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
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
        let resp = self.send_with_retry(|| {
            self.http.post(&url)
                .bearer_auth(&self.token)
                .json(&serde_json::json!([{ "code": code, "quantity": quantity }]))
        }).await?;
        let envelope: Envelope<DepositData> = handle_response(resp).await?;
        Ok(envelope.data)
    }

    async fn fight(&self, name: &str) -> Result<FightData, GameError> {
        // Body FightRequestSchema{participants} é só para party — bot solo omite.
        let url = format!("{}/my/{}/action/fight", self.base_url, name);
        let resp = self.send_with_retry(|| self.http.post(&url).bearer_auth(&self.token)).await?;
        let envelope: Envelope<FightData> = handle_response(resp).await?;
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
        let envelope: Envelope<CraftData> = handle_response(resp).await?;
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
        let envelope: Envelope<WithdrawData> = handle_response(resp).await?;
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
        let envelope: Envelope<RecycleData> = handle_response(resp).await?;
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
        let resp = self.send_with_retry(|| self.http.get(&url).bearer_auth(&self.token)).await?;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use wiremock::matchers::{method, path, body_json};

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
    async fn get_items_pagina() {
        let server = MockServer::start().await;
        let page = serde_json::json!({ "data": [ { "name":"Copper","code":"copper","level":1,"type":"resource","subtype":"","description":"","tradeable":true,"recyclable":false,"craft":null } ], "total":1,"page":1,"size":100,"pages":1 });
        Mock::given(method("GET")).and(path("/items"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page)).mount(&server).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let items = client.get_items().await.unwrap();
        assert_eq!(items[0].code, "copper");
    }
}
