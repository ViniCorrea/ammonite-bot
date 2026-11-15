use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::world::loader;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn boots_world_knowledge_from_mock_server() {
    let server = MockServer::start().await;

    // versão do servidor (AJUSTAR o shape conforme verificado na Task 3)
    Mock::given(method("GET")).and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": { "version": "v1" } })))
        .mount(&server).await;

    Mock::given(method("GET")).and(path("/resources"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{ "code": "copper_rocks", "skill": "mining", "level": 1 }], "total": 1, "page": 1, "size": 100, "pages": 1
        }))).mount(&server).await;

    Mock::given(method("GET")).and(path("/maps"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{ "x": 2, "y": 0, "layer": "overworld", "interactions": { "content": { "type": "resource", "code": "copper_rocks" }, "transition": null } }], "total": 1, "page": 1, "size": 100, "pages": 1
        }))).mount(&server).await;

    // Task 2: o loader agora busca também o catálogo de monstros no cache-miss.
    // Vazio é suficiente aqui — este teste só verifica o índice de recursos.
    Mock::given(method("GET")).and(path("/monsters"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [], "total": 0, "page": 1, "size": 100, "pages": 1
        }))).mount(&server).await;

    // O loader também busca o catálogo de itens no cache-miss (fatia de crafting).
    Mock::given(method("GET")).and(path("/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [], "total": 0, "page": 1, "size": 100, "pages": 1
        }))).mount(&server).await;

    let client = HttpGameClient::new(server.uri(), "test-token");
    let dir = tempfile::tempdir().unwrap();
    let k = loader::load(&client, &dir.path().join("world.json")).await.unwrap();

    assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0)]);
}
