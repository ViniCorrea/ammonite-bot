use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::verify;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn page(data: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "data": data, "total": 1, "page": 1, "size": 100, "pages": 1 })
}

async fn mount_get(server: &MockServer, p: &str, body: serde_json::Value) {
    Mock::given(method("GET")).and(path(p)).respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server).await;
}

async fn mount_all(server: &MockServer, npcs: serde_json::Value) {
    mount_get(server, "/items", page(serde_json::json!([
        {"code":"x","name":"X","level":1,"type":"resource","subtype":"","tradeable":true}]))).await;
    mount_get(server, "/monsters", page(serde_json::json!([]))).await;
    mount_get(server, "/resources", page(serde_json::json!([]))).await;
    mount_get(server, "/maps", page(serde_json::json!([]))).await;
    mount_get(server, "/npcs/details", npcs).await;
    mount_get(server, "/tasks/list", page(serde_json::json!([]))).await;
    mount_get(server, "/characters/X", serde_json::json!({"data":
        {"name":"X","level":1,"hp":10,"max_hp":10,"x":0,"y":0,"new_field":7}})).await;
}

#[tokio::test]
async fn get_raw_pages_aggregates_pages_without_typing() {
    let server = MockServer::start().await;
    mount_get(&server, "/items", page(serde_json::json!([{"anything": 1}, {"other": [1, 2]}]))).await;
    let client = HttpGameClient::new(server.uri(), "t");
    let raw = client.get_raw_pages("items").await.unwrap();
    assert_eq!(raw.len(), 2);
    assert_eq!(raw[0]["anything"], 1);
}

#[tokio::test]
async fn verify_run_only_sends_get_requests_and_reports_unmodeled() {
    let server = MockServer::start().await;
    mount_all(&server, page(serde_json::json!([]))).await;
    let client = HttpGameClient::new(server.uri(), "t");
    let report = verify::run(&client, "X").await;
    for r in server.received_requests().await.unwrap() {
        assert_eq!(r.method.as_str(), "GET", "verify só pode enviar GET");
    }
    assert!(report.contains("OK items"), "{report}");
    assert!(report.contains("tradeable"), "campo não modelado do item deve aparecer: {report}");
    assert!(report.contains("OK character"), "{report}");
    assert!(report.contains("new_field"), "{report}");
}

#[tokio::test]
async fn verify_run_reports_fail_and_continues() {
    let server = MockServer::start().await;
    mount_all(&server, page(serde_json::json!([{"broken": true}]))).await; // npc sem code/name/type
    let client = HttpGameClient::new(server.uri(), "t");
    let report = verify::run(&client, "X").await;
    assert!(report.contains("FAIL npcs"), "{report}");
    assert!(report.contains("OK tasks"), "{report}");
}

#[tokio::test]
async fn verify_run_diffs_market_endpoints_read_only() {
    // Slice 4: o verify também confere GE (ordens + histórico do código da 1ª ordem) e itens de NPC.
    let server = MockServer::start().await;
    mount_all(&server, page(serde_json::json!([]))).await;
    mount_get(&server, "/grandexchange/orders", page(serde_json::json!([
        {"id":"o1","type":"sell","account":"a","code":"copper_bar","quantity":1,"price":80,
         "created_at":"2026-11-18T00:00:00Z","extra_ge":1}]))).await;
    mount_get(&server, "/grandexchange/history/copper_bar", page(serde_json::json!([
        {"order_id":"o0","seller":"s","buyer":"b","code":"copper_bar","quantity":1,"price":75,"sold_at":"t"}]))).await;
    mount_get(&server, "/npcs/items", page(serde_json::json!([
        {"code":"apple","npc":"m","currency":"gold","buy_price":null,"sell_price":3}]))).await;
    let client = HttpGameClient::new(server.uri(), "t");
    let report = verify::run(&client, "X").await;
    for r in server.received_requests().await.unwrap() {
        assert_eq!(r.method.as_str(), "GET", "verify só pode enviar GET");
    }
    assert!(report.contains("OK ge_orders"), "{report}");
    assert!(report.contains("extra_ge"), "campo não modelado da ordem deve aparecer: {report}");
    assert!(report.contains("OK ge_history"), "{report}");
    assert!(report.contains("OK npc_items n=1 unmodeled={}"), "null de preço não é campo perdido: {report}");
}

#[tokio::test]
async fn verify_run_checks_achievement_endpoints_read_only() {
    let server = MockServer::start().await;
    mount_all(&server, page(serde_json::json!([]))).await;
    // O personagem informa a conta; o mount mais prioritário vence o do mount_all.
    Mock::given(method("GET")).and(path("/characters/X"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data":
            {"name":"X","account":"someone","level":1,"hp":10,"max_hp":10,"x":0,"y":0}})))
        .with_priority(1).mount(&server).await;
    let ach = |extra: serde_json::Value| page(serde_json::json!([
        {"code":"a","name":"A","points":1,"objectives":[extra],"completed_at":null}]));
    mount_get(&server, "/achievements", ach(serde_json::json!({"type":"task","target":null,"total":1}))).await;
    mount_get(&server, "/accounts/someone/achievements",
        ach(serde_json::json!({"type":"task","target":null,"total":1,"progress":0,"extra_ach":1}))).await;
    let client = HttpGameClient::new(server.uri(), "t");
    let report = verify::run(&client, "X").await;
    for r in server.received_requests().await.unwrap() {
        assert_eq!(r.method.as_str(), "GET", "verify só pode enviar GET");
    }
    assert!(report.contains("OK achievements"), "{report}");
    assert!(report.contains("OK account_achievements"), "{report}");
    assert!(report.contains("extra_ach"), "{report}");
}
