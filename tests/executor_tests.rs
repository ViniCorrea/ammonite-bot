use artifactsmmo_bot::brain::executor::run_cycles;
use artifactsmmo_bot::brain::step::Step;
use artifactsmmo_bot::client::HttpGameClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

// Cooldown já expirado → o executor não dorme de verdade.
const PAST: &str = "2000-01-01T00:00:00Z";

fn character_json(x: i32, y: i32) -> serde_json::Value {
    serde_json::json!({ "name": "hero", "level": 1, "hp": 100, "max_hp": 100, "x": x, "y": y })
}

fn action_json(reason: &str, x: i32, y: i32) -> serde_json::Value {
    serde_json::json!({
        "data": {
            "cooldown": { "total_seconds": 0, "remaining_seconds": 0, "expiration": PAST, "reason": reason },
            "character": character_json(x, y)
        }
    })
}

// Gather usa SkillDataSchema (igual a craft): `details{xp, items}` é obrigatório.
fn gather_action_json(x: i32, y: i32) -> serde_json::Value {
    serde_json::json!({
        "data": {
            "cooldown": { "total_seconds": 0, "remaining_seconds": 0, "expiration": PAST, "reason": "gathering" },
            "details": { "xp": 5, "items": [] },
            "character": character_json(x, y)
        }
    })
}

#[tokio::test]
async fn run_cycles_moves_then_gathers_against_a_mock_server() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/characters/hero"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": character_json(0, 0) })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/my/hero/action/move"))
        .respond_with(ResponseTemplate::new(200).set_body_json(action_json("movement", 2, 0)))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/my/hero/action/gathering"))
        .respond_with(ResponseTemplate::new(200).set_body_json(gather_action_json(2, 0)))
        .mount(&server)
        .await;

    let client = HttpGameClient::new(server.uri(), "test-token");
    let plan = vec![Step::Move { x: 2, y: 0 }, Step::Gather];

    let result = run_cycles(&client, "hero", &plan, 1).await;

    assert!(result.is_ok(), "esperava sucesso, veio {:?}", result.err());
}
