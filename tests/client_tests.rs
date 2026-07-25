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