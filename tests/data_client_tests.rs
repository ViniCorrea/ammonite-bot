use artifactsmmo_bot::client::{DataClient, HttpGameClient};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn resources_page(codes: &[&str], pages: i32) -> serde_json::Value {
    let data: Vec<_> = codes.iter().map(|c| serde_json::json!({
        "code": c, "skill": "mining", "level": 1
    })).collect();
    serde_json::json!({ "data": data, "total": 3, "page": 1, "size": 2, "pages": pages })
}

#[tokio::test]
async fn get_resources_aggregates_all_pages() {
    let server = MockServer::start().await;

    // página 1 (2 itens), página 2 (1 item), pages=2 nas duas respostas
    Mock::given(method("GET")).and(path("/resources")).and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(resources_page(&["copper_rocks", "iron_rocks"], 2)))
        .mount(&server).await;
    Mock::given(method("GET")).and(path("/resources")).and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(resources_page(&["ash_tree"], 2)))
        .mount(&server).await;

    let client = HttpGameClient::new(server.uri(), "test-token");
    let resources = client.get_resources().await.unwrap();

    assert_eq!(resources.len(), 3);
    assert_eq!(resources[0].code, "copper_rocks");
    assert_eq!(resources[2].code, "ash_tree");
}

// Conquistas (slice 6): corpos copiados da API real (GET /achievements e
// GET /accounts/{account}/achievements), recortados a 4 conquistas.
const ACHIEVEMENTS: &str = include_str!("fixtures/live/achievements.json");
const ACCOUNT_ACHIEVEMENTS: &str = include_str!("fixtures/live/account_achievements.json");

// Divide os itens de um corpo paginado real em duas páginas de 2 e monta o servidor.
async fn mount_two_pages(server: &MockServer, route: &str, body: &str) {
    let full: serde_json::Value = serde_json::from_str(body).unwrap();
    let data = full["data"].as_array().unwrap();
    for (page, chunk) in data.chunks(2).enumerate() {
        let page = page + 1;
        Mock::given(method("GET")).and(path(route)).and(query_param("page", page.to_string()))
            .and(query_param("size", "100"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "data": chunk, "total": 4, "page": page, "size": 2, "pages": 2 })))
            .expect(1)
            .mount(server).await;
    }
}

#[tokio::test]
async fn get_achievements_reads_all_pages_of_real_shape() {
    let server = MockServer::start().await;
    mount_two_pages(&server, "/achievements", ACHIEVEMENTS).await;
    let client = HttpGameClient::new(server.uri(), "test-token");
    let a = client.get_achievements().await.unwrap();

    assert_eq!(a.len(), 4);
    assert_eq!(a[0].code, "in_every_color");
    assert_eq!(a[0].name, "In every color");
    assert_eq!(a[0].points, 1);
    assert_eq!(a[0].objectives.len(), 4);
    assert_eq!(a[0].objectives[1].type_, "combat_kill");
    assert_eq!(a[0].objectives[1].target.as_deref(), Some("blue_slime"));
    assert_eq!(a[0].objectives[1].total, 50);
    assert_eq!(a[1].objectives[0].target, None, "combat_level vem com target null");
    assert_eq!(a[3].code, "a_helping_hand");
}

#[tokio::test]
async fn get_account_achievements_reads_progress_and_completion() {
    let server = MockServer::start().await;
    mount_two_pages(&server, "/accounts/someone/achievements", ACCOUNT_ACHIEVEMENTS).await;
    let client = HttpGameClient::new(server.uri(), "test-token");
    let a = client.get_account_achievements("someone").await.unwrap();

    assert_eq!(a.len(), 4);
    assert_eq!(a[0].objectives[1].progress, 0);
    assert_eq!(a[0].objectives[0].progress, 50);
    assert_eq!(a[0].completed_at, None);
    assert_eq!(a[1].code, "novice");
    assert!(a[1].completed_at.as_deref().is_some_and(|t| t.starts_with("2026-")));
}

#[tokio::test]
async fn unknown_objective_type_and_missing_optionals_are_tolerated() {
    let server = MockServer::start().await;
    // Temporada nova: tipo inédito, sem target, sem progress, sem completed_at, campo extra.
    let body = serde_json::json!({ "data": [ { "code": "x", "name": "X", "points": 2, "novo": 1,
        "objectives": [ { "type": "fishing_contest", "total": 3 } ] } ],
        "total": 1, "page": 1, "size": 100, "pages": 1 });
    Mock::given(method("GET")).and(path("/achievements"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body.clone())).mount(&server).await;
    Mock::given(method("GET")).and(path("/accounts/someone/achievements"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "test-token");
    let a = client.get_achievements().await.unwrap();
    assert_eq!(a[0].objectives[0].type_, "fishing_contest");
    assert_eq!(a[0].objectives[0].target, None);
    let p = client.get_account_achievements("someone").await.unwrap();
    assert_eq!(p[0].objectives[0].progress, 0);
    assert_eq!(p[0].completed_at, None);
}
