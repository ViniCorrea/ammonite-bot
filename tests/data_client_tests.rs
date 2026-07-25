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
