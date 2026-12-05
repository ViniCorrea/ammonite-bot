//! Cliente de verificação da interface: conecta em `/api/ws` e imprime uma linha por mensagem.
//!
//! Uso: `cargo run --example ui_watch [segundos]` (padrão 60). Token em
//! `ARTIFACTSMMO_UI_TOKEN` (ambiente ou `.env`), se o servidor exigir.

use std::time::Duration;

use futures_util::StreamExt;
use protocol::{EventPayload, ServerMessage};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

const URL: &str = "ws://127.0.0.1:7878/api/ws";
/// O servidor manda o snapshot num único frame, com o anel de eventos inteiro: com o anel
/// cheio (20 mil) isso pode passar do limite padrão de frame do tungstenite (16 MiB).
const MAX_SNAPSHOT: usize = 64 << 20;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    let seconds: u64 = match std::env::args().nth(1) {
        Some(arg) => arg.parse()?,
        None => 60,
    };
    // A URL pode carregar o token: nunca a imprima.
    let url = match std::env::var("ARTIFACTSMMO_UI_TOKEN") {
        Ok(token) if !token.is_empty() => format!("{URL}?token={}", encode(&token)),
        _ => URL.to_string(),
    };
    let config = WebSocketConfig::default().max_frame_size(Some(MAX_SNAPSHOT)).max_message_size(Some(MAX_SNAPSHOT));

    // Sem `Origin`: o servidor aceita clientes que não são navegador.
    let watch = async {
        let (mut ws, _) = tokio_tungstenite::connect_async_with_config(url, Some(config), false).await?;
        // Pings são respondidos pelo próprio tungstenite durante a leitura.
        while let Some(msg) = ws.next().await {
            match msg? {
                // PERF: desserializa a mensagem inteira (snapshot incluso) só para imprimir
                // quatro campos; um tipo parcial emprestando do texto evitaria as alocações,
                // mas assim o cliente também confere o contrato do protocolo.
                Message::Text(text) => println!("{}", line(&serde_json::from_str(&text)?)),
                Message::Close(_) => break,
                _ => {}
            }
        }
        Err::<(), Box<dyn std::error::Error>>("conexão encerrada pelo servidor".into())
    };
    // Estourar o prazo é o fim normal; só é erro se a conexão acabar antes.
    match tokio::time::timeout(Duration::from_secs(seconds), watch).await {
        Ok(result) => result,
        Err(_) => Ok(()),
    }
}

/// Percent-encoding do token para a query (só os não reservados da RFC 3986 passam crus).
// PERF: uma String por byte escapado; roda uma vez no boot sobre poucos bytes.
fn encode(token: &str) -> String {
    token
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `tipo seq kind personagem`, com `-` no que não se aplica.
fn line(msg: &ServerMessage) -> String {
    match msg {
        ServerMessage::Hello(_) => "Hello - - -".to_string(),
        ServerMessage::Snapshot(s) => format!("Snapshot {} - -", s.seq),
        ServerMessage::Event(e) => {
            let (kind, character) = match &e.payload {
                EventPayload::CharacterUpdated { character } => ("CharacterUpdated", Some(character.name.as_str())),
                EventPayload::AccountUpdated { .. } => ("AccountUpdated", None),
                EventPayload::PlanUpdated { .. } => ("PlanUpdated", None),
                EventPayload::HealthUpdated { .. } => ("HealthUpdated", None),
                EventPayload::ControlChanged { .. } => ("ControlChanged", None),
                EventPayload::BotChanged { .. } => ("BotChanged", None),
                EventPayload::EconomyUpdated { .. } => ("EconomyUpdated", None),
                EventPayload::HistoryChanged { .. } => ("HistoryChanged", None),
                EventPayload::DecisionMade { character, .. } => ("DecisionMade", Some(character.as_str())),
                EventPayload::DecisionFinished { character, .. } => ("DecisionFinished", Some(character.as_str())),
                EventPayload::StepStarted { character, .. } => ("StepStarted", Some(character.as_str())),
                EventPayload::StepFinished { character, .. } => ("StepFinished", Some(character.as_str())),
                EventPayload::Log { character, .. } => ("Log", character.as_deref()),
                EventPayload::AchievementEarned { .. } => ("AchievementEarned", None),
            };
            format!("Event {} {kind} {}", e.seq, character.unwrap_or("-"))
        }
    }
}
