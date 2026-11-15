// Regressão com corpos REAIS capturados da API na verificação ao vivo (Task 9 da fatia de
// equipamento). Os JSONs em tests/fixtures/live/ vieram de logs/api-capture.jsonl; aqui são
// servidos por um wiremock local — nada de rede de verdade, nada de logs/.
use artifactsmmo_bot::client::{ActionClient, HttpGameClient};
use wiremock::matchers::{method, path, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> serde_json::Value {
    let p = format!("{}/tests/fixtures/live/{}", env!("CARGO_MANIFEST_DIR"), name);
    serde_json::from_str(&std::fs::read_to_string(p).expect("fixture")).expect("json")
}

#[tokio::test]
async fn real_equip_into_occupied_slot_replaces_and_returns_old_item_to_inventory() {
    // Ao vivo: wooden_staff no slot de arma + `equip apprentice_gloves weapon` → 200 (não 491).
    // A API TROCA: o item novo vai para o slot e o antigo volta para o inventário.
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/equip"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("equip_occupied_weapon.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let d = client.equip("Vangorime", "apprentice_gloves", "weapon", 1).await.unwrap();
    assert_eq!(d.character.weapon_slot, "apprentice_gloves");
    assert!(d.character.inventory.iter().any(|s| s.code == "wooden_staff" && s.quantity == 1));
    assert!(!d.character.inventory.iter().any(|s| s.code == "apprentice_gloves"));
}

#[tokio::test]
async fn real_empty_bank_without_item_code_parses_as_empty() {
    // Ao vivo: GET /my/bank/items SEM item_code é aceito; banco vazio vem com pages=0.
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/my/bank/items")).and(query_param_is_missing("item_code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!(
            {"data":[],"total":0,"page":1,"size":100,"pages":0})))
        .expect(1)
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let items = client.get_bank_items("").await.unwrap();
    assert!(items.is_empty());
}

#[tokio::test]
async fn real_497_on_unequip_and_swap_with_full_inventory_is_inventory_full_not_a_refusal() {
    // Ao vivo, inventário 108/108: `unequip weapon` e `equip apprentice_gloves weapon` (troca
    // com wooden_staff vestido) → HTTP 497. Vira InventoryFull, que NÃO é recusa de gear
    // (estado transitório: some depois de um Deposit) — não entra no skip-list.
    use artifactsmmo_bot::client::GameError;
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/unequip"))
        .respond_with(ResponseTemplate::new(497).set_body_json(fixture("unequip_full_inventory_497.json")))
        .mount(&server).await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/equip"))
        .respond_with(ResponseTemplate::new(497).set_body_json(fixture("equip_swap_full_inventory_497.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let e = client.unequip("Vangorime", "weapon", 1).await.unwrap_err();
    assert!(matches!(e, GameError::InventoryFull), "{e:?}");
    assert!(!e.is_gear_refusal());
    let e = client.equip("Vangorime", "apprentice_gloves", "weapon", 1).await.unwrap_err();
    assert!(matches!(e, GameError::InventoryFull), "{e:?}");
    assert!(!e.is_gear_refusal());
}

#[tokio::test]
async fn real_unequip_shield_parses_and_returns_item_to_inventory() {
    // Ao vivo: `unequip shield` → 200; shield_slot volta a "" e o escudo aparece no inventário.
    // O corpo real traz `items: [{item:{...catálogo...}, slot}]` (ignorado pelo modelo).
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/unequip"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("unequip_shield.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let d = client.unequip("Vangorime", "shield", 1).await.unwrap();
    assert_eq!(d.character.shield_slot, "");
    assert!(d.character.inventory.iter().any(|s| s.code == "wooden_shield" && s.quantity == 1));
}
