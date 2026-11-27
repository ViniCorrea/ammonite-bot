use artifactsmmo_bot::client::{ActionClient, GameError, HttpGameClient};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn get_character_returns_character_on_success() {
    let mock_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/characters/Aeloria"))
        .and(header("Authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0 }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");
    let character = client.get_character("Aeloria").await.unwrap();

    assert_eq!(character.name, "Aeloria");
    assert_eq!(character.hp, 80);
}

#[tokio::test]
async fn get_character_maps_498_to_character_not_found() {
    let mock_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/characters/Ghost"))
        .respond_with(ResponseTemplate::new(498).set_body_json(serde_json::json!({
            "error": { "code": 498, "message": "Character not found." }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");
    let result = client.get_character("Ghost").await;

    assert!(matches!(result, Err(GameError::CharacterNotFound)));
}

#[tokio::test]
async fn move_character_returns_cooldown_and_updated_position() {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/my/Aeloria/action/move"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "cooldown": {
                    "total_seconds": 5, "remaining_seconds": 5,
                    "expiration": "2026-07-20T21:00:05.000Z", "reason": "movement"
                },
                "character": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 1, "y": 1 }
            }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");
    let move_data = client.move_character("Aeloria", 1, 1).await.unwrap();

    assert_eq!(move_data.character.x, 1);
    assert_eq!(move_data.cooldown.reason, "movement");
}

#[tokio::test]
async fn gather_maps_499_to_on_cooldown_with_message() {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/my/Aeloria/action/gathering"))
        .respond_with(ResponseTemplate::new(499).set_body_json(serde_json::json!({
            "error": { "code": 499, "message": "Character in cooldown." }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");
    let result = client.gather("Aeloria").await;

    match result {
        Err(GameError::OnCooldown { message }) => assert_eq!(message, "Character in cooldown."),
        other => panic!("esperava OnCooldown, obteve {other:?}"),
    }
}
#[tokio::test]
async fn acao_e_erro_sao_capturados_em_arquivo() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/X/action/rest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "cooldown": { "total_seconds": 1, "remaining_seconds": 1, "started_at": "2026-01-01T00:00:00Z", "expiration": "2026-01-01T00:00:01Z", "reason": "rest" },
                      "hp_restored": 5, "character": { "name": "X", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 } }
        }))).mount(&server).await;
    Mock::given(method("POST")).and(path("/my/X/action/fight"))
        .respond_with(ResponseTemplate::new(499).set_body_json(serde_json::json!({
            "error": { "code": 499, "message": "Character in cooldown." }
        }))).mount(&server).await;
    Mock::given(method("GET")).and(path("/characters/X"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "name": "X", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }))).mount(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("cap.jsonl");
    let client = HttpGameClient::new(server.uri(), "t").with_capture(&cap);
    let _ = client.rest("X").await;
    let _ = client.fight("X").await;
    client.get_character("X").await.unwrap();

    let text = std::fs::read_to_string(&cap).unwrap();
    let ls: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(ls.len(), 2, "GET não deve ser capturado");
    assert_eq!(ls[0]["status"], 200);
    assert_eq!(ls[1]["status"], 499);
}

// Slice 5 (Task 2, fix): sem teto de tempo, uma resposta que nunca chega penduraria a leitura
// (e o refresh do mercado da conta inteira) para sempre.
#[tokio::test]
async fn hung_response_times_out_as_network_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/characters/Hero"))
        .respond_with(ResponseTemplate::new(200)
            .set_body_json(serde_json::json!({"data": {}}))
            .set_delay(std::time::Duration::from_secs(5)))
        .mount(&server)
        .await;
    let client = HttpGameClient::new(server.uri(), "t")
        .with_timeouts(std::time::Duration::from_millis(200), std::time::Duration::from_millis(300));
    let start = std::time::Instant::now();
    let r = client.get_character("Hero").await;
    assert!(matches!(r, Err(GameError::Network(_))), "{r:?}");
    assert!(start.elapsed() < std::time::Duration::from_secs(2), "{:?}", start.elapsed());
}

#[test]
fn default_client_has_connect_and_request_timeouts() {
    let c = HttpGameClient::new("http://localhost", "t");
    assert_eq!(c.timeouts(), Some((std::time::Duration::from_secs(10), std::time::Duration::from_secs(30))));
}
