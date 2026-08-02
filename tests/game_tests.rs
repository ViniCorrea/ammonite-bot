use std::time::Duration;

use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::game;
use chrono::{Duration as ChronoDuration, Utc};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn status_returns_character_from_client() {
    let mock_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/characters/Aeloria"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0 }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");
    let character = game::status(&client, "Aeloria").await.unwrap();

    assert_eq!(character.name, "Aeloria");
}

#[tokio::test(start_paused = true)]
async fn move_to_waits_until_cooldown_expires_before_returning() {
    let mock_server = MockServer::start().await;
    let expiration = (Utc::now() + ChronoDuration::seconds(5)).to_rfc3339();

    Mock::given(method("POST"))
        .and(path("/my/Aeloria/action/move"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "cooldown": {
                    "total_seconds": 5, "remaining_seconds": 5,
                    "expiration": expiration, "reason": "movement"
                },
                "character": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 1, "y": 2 }
            }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");

    let start = tokio::time::Instant::now();
    let character = game::move_to(&client, "Aeloria", 1, 2).await.unwrap();
    let elapsed = start.elapsed();

    assert_eq!(character.x, 1);
    assert_eq!(character.y, 2);
    assert!(
        elapsed >= Duration::from_secs(5),
        "deveria esperar o cooldown inteiro, elapsed = {elapsed:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn gather_also_waits_for_its_cooldown() {
    let mock_server = MockServer::start().await;
    let expiration = (Utc::now() + ChronoDuration::seconds(2)).to_rfc3339();

    Mock::given(method("POST"))
        .and(path("/my/Aeloria/action/gathering"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "cooldown": {
                    "total_seconds": 2, "remaining_seconds": 2,
                    "expiration": expiration, "reason": "gathering"
                },
                "details": { "xp": 5, "items": [] },
                "character": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 1, "y": 2 }
            }
        })))
        .mount(&mock_server)
        .await;

    let client = HttpGameClient::new(mock_server.uri(), "test-token");

    let start = tokio::time::Instant::now();
    let character = game::gather(&client, "Aeloria").await.unwrap();
    let elapsed = start.elapsed();

    assert_eq!(character.name, "Aeloria");
    assert!(
        elapsed >= Duration::from_secs(2),
        "deveria esperar o cooldown do gather, elapsed = {elapsed:?}"
    );
}