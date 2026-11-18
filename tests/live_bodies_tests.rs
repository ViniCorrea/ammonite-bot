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

// ---- Slice 3 (crafting profundo), Task 7: corpos reais da verificação ao vivo ----

#[tokio::test]
async fn real_copper_helmet_craft_parses_xp_and_skill_progress() {
    // Ao vivo: o próprio live_loop fez copper_ore → copper_bar → copper_helmet (gearcrafting 1,
    // 6 barras) → 61 XP, exatamente o modelo da doc; o character traz gearcrafting_xp/_max_xp.
    use artifactsmmo_bot::world::skills::craft_xp_for_skill;
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/crafting"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("craft_copper_helmet.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let d = client.craft("Vangorime", "copper_helmet", 1).await.unwrap();
    assert_eq!(d.extra.details.items[0].code, "copper_helmet");
    assert_eq!(d.extra.details.xp, 61);
    assert_eq!(craft_xp_for_skill("gearcrafting", 1, 1, 6), 61.0);
    assert_eq!(d.character.skill_xp().of("gearcrafting"), (122, 150));
    assert!(d.character.inventory.iter().any(|s| s.code == "copper_helmet" && s.quantity == 1));
}

#[tokio::test]
async fn real_gather_that_levels_up_mining_reports_new_level_and_curve() {
    // Ao vivo: a coleta que subiu mining 2 → 3 devolve 9 XP (nível de ANTES) e o character já
    // no nível 3 com o resto (6/350): max_xp 350 é a tabela oficial (max_xp_at(3)).
    use artifactsmmo_bot::world::skills::{gather_xp, max_xp_at};
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/gathering"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("gather_copper_mining_levelup.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let d = client.gather("Vangorime").await.unwrap();
    assert_eq!(d.extra.details.xp as f64, gather_xp(1, 2));
    assert_eq!(d.character.skills().mining, 3);
    assert_eq!(d.character.skill_xp().of("mining"), (6, max_xp_at(3)));
}

#[tokio::test]
async fn real_500_fatal_error_is_transient_not_a_gear_refusal() {
    // Ao vivo, no meio de um GearGather: HTTP 500 "Fatal error (Get User)." — erro do servidor.
    // NÃO é recusa de regra: a meta sai só pela janela curta (skip_gear_window), não pela sessão.
    use artifactsmmo_bot::client::GameError;
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/my/Vangorime/action/gathering"))
        .respond_with(ResponseTemplate::new(500).set_body_json(fixture("gather_500_fatal_error.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let e = client.gather("Vangorime").await.unwrap_err();
    assert!(matches!(e, GameError::Api { code: 500, .. }), "{e:?}");
    assert!(!e.is_gear_refusal());
}

// ---- Slice 4 (economia), Task 6: corpos reais da verificação ao vivo do mercado ----
// Capturados em 2026-11-18 ~19:02–19:07 UTC via REPL (logs/api-capture.jsonl linhas 1108–1130).

async fn serve_action(route: &str, status: u16, name: &str) -> HttpGameClient {
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path(format!("/my/Vangorime/action/{route}")))
        .respond_with(ResponseTemplate::new(status).set_body_json(fixture(name)))
        .mount(&server).await;
    // O MockServer precisa viver enquanto o client é usado: vaza de propósito (teste curto).
    let uri = server.uri();
    std::mem::forget(server);
    HttpGameClient::new(uri, "tok")
}

#[tokio::test]
async fn real_ge_buy_delivers_to_inventory_and_charges_exact_total() {
    // Ao vivo: `ge-buy <ordem de chneau> 2` a 1 ouro → 200; feather 4 → 6 NO INVENTÁRIO (não
    // pending items) e ouro 1400 → 1398 (= price × quantity, sem taxa). `order.id` = a ordem comprada.
    let client = serve_action("grandexchange/buy", 200, "ge_buy_feather.json").await;
    let d = client.ge_buy("Vangorime", "6afde8f65a7264307a09b0cf", 2).await.unwrap();
    assert_eq!(d.extra.order.id, "6afde8f65a7264307a09b0cf");
    assert_eq!((d.extra.order.code.as_str(), d.extra.order.quantity, d.extra.order.price, d.extra.order.total_price),
               ("feather", 2, 1, 2));
    assert_eq!(d.character.gold, 1398);
    assert!(d.character.inventory.iter().any(|s| s.code == "feather" && s.quantity == 6));
    assert_eq!(d.cooldown.total_seconds, 3);
}

#[tokio::test]
async fn real_ge_create_sell_order_removes_items_without_fee() {
    // Ao vivo: `ge-sell raw_chicken 2 13` → 200; raw_chicken 30 → 28 na criação, ouro inalterado
    // (1398: sem taxa de listagem cobrada na criação).
    let client = serve_action("grandexchange/create_sell_order", 200, "ge_create_sell_raw_chicken.json").await;
    let d = client.ge_create_sell_order("Vangorime", "raw_chicken", 2, 13).await.unwrap();
    assert_eq!(d.extra.order.id, "6afdf691f2e1ad97f65147eb");
    assert_eq!((d.extra.order.quantity, d.extra.order.price, d.extra.order.total_price), (2, 13, 26));
    assert!(!d.extra.order.created_at.is_empty());
    assert_eq!(d.character.gold, 1398);
    assert!(d.character.inventory.iter().any(|s| s.code == "raw_chicken" && s.quantity == 28));
}

#[tokio::test]
async fn real_ge_cancel_returns_items_to_inventory_without_fee() {
    // Ao vivo: cancelar a própria ordem de venda → 200; os 2 raw_chicken voltam DIRETO ao
    // inventário (28 → 30), ouro inalterado (sem taxa no cancelamento).
    let client = serve_action("grandexchange/cancel", 200, "ge_cancel_raw_chicken.json").await;
    let d = client.ge_cancel("Vangorime", "6afdf691f2e1ad97f65147eb").await.unwrap();
    assert_eq!(d.extra.order.id, "6afdf691f2e1ad97f65147eb");
    assert_eq!((d.extra.order.code.as_str(), d.extra.order.quantity), ("raw_chicken", 2));
    assert_eq!(d.character.gold, 1398);
    assert!(d.character.inventory.iter().any(|s| s.code == "raw_chicken" && s.quantity == 30));
}

#[tokio::test]
async fn real_npc_buy_and_sell_parse_transaction() {
    // Ao vivo no timber_merchant (2,4): compra 1 ash_wood por 10 (1398 → 1388) e revende por 1 (→ 1389).
    let client = serve_action("npc/buy", 200, "npc_buy_ash_wood.json").await;
    let d = client.npc_buy("Vangorime", "ash_wood", 1).await.unwrap();
    let t = &d.extra.transaction;
    assert_eq!((t.code.as_str(), t.quantity, t.currency.as_str(), t.price, t.total_price), ("ash_wood", 1, "gold", 10, 10));
    assert_eq!(d.character.gold, 1388);
    let client = serve_action("npc/sell", 200, "npc_sell_ash_wood.json").await;
    let d = client.npc_sell("Vangorime", "ash_wood", 1).await.unwrap();
    assert_eq!(d.extra.transaction.total_price, 1);
    assert_eq!(d.character.gold, 1389);
    assert!(!d.character.inventory.iter().any(|s| s.code == "ash_wood"));
}

#[tokio::test]
async fn real_gold_deposit_and_withdraw_report_bank_balance() {
    let client = serve_action("bank/deposit/gold", 200, "deposit_gold.json").await;
    let d = client.deposit_gold("Vangorime", 1).await.unwrap();
    assert_eq!((d.extra.bank.quantity, d.character.gold), (1, 1388));
    let client = serve_action("bank/withdraw/gold", 200, "withdraw_gold.json").await;
    let d = client.withdraw_gold("Vangorime", 1).await.unwrap();
    assert_eq!((d.extra.bank.quantity, d.character.gold), (0, 1389));
}

#[tokio::test]
async fn real_market_refusals_map_to_typed_errors_and_are_refusals() {
    // Códigos REAIS observados (nenhum consome cooldown): todos são recusa de mercado (skip-list,
    // sem strike no breaker).
    use artifactsmmo_bot::client::GameError;
    // (rota, status HTTP, fixture, predicado do erro esperado)
    type Case = (&'static str, u16, &'static str, fn(&GameError) -> bool);
    let cases: Vec<Case> = vec![
        ("grandexchange/buy", 598, "ge_buy_wrong_tile_598.json", |e| matches!(e, GameError::NotOnTile { .. })),
        ("grandexchange/buy", 404, "ge_buy_order_not_found_404.json", |e| matches!(e, GameError::Api { code: 404, .. })),
        ("grandexchange/buy", 434, "ge_buy_not_enough_in_order_434.json", |e| matches!(e, GameError::GeNotEnoughInOrder { .. })),
        ("grandexchange/buy", 492, "ge_buy_insufficient_gold_492.json", |e| matches!(e, GameError::InsufficientGold { .. })),
        ("grandexchange/buy", 435, "ge_buy_own_order_435.json", |e| matches!(e, GameError::GeSelfTrade { .. })),
    ];
    for (route, status, name, is_expected) in cases {
        let client = serve_action(route, status, name).await;
        let e = client.ge_buy("Vangorime", "x", 1).await.unwrap_err();
        assert!(is_expected(&e), "{name}: {e:?}");
        assert!(e.is_market_refusal(), "{name}: {e:?}");
    }
    let client = serve_action("grandexchange/create_sell_order", 478, "ge_create_sell_missing_items_478.json").await;
    let e = client.ge_create_sell_order("Vangorime", "apple", 50, 20).await.unwrap_err();
    assert!(matches!(e, GameError::MissingItems { .. }) && e.is_market_refusal(), "{e:?}");
    // Cancelar ordem que já não existe (cancelada/preenchida) → 404 genérico.
    let client = serve_action("grandexchange/cancel", 404, "ge_cancel_gone_404.json").await;
    let e = client.ge_cancel("Vangorime", "x").await.unwrap_err();
    assert!(matches!(e, GameError::Api { code: 404, .. }) && e.is_market_refusal(), "{e:?}");
    let client = serve_action("npc/buy", 598, "npc_buy_wrong_tile_598.json").await;
    let e = client.npc_buy("Vangorime", "ash_wood", 1).await.unwrap_err();
    assert!(matches!(e, GameError::NotOnTile { .. }) && e.is_market_refusal(), "{e:?}");
    // NPC que não compra o item: 404 "NPC Item not found" (não 441).
    let client = serve_action("npc/sell", 404, "npc_sell_item_not_bought_404.json").await;
    let e = client.npc_sell("Vangorime", "raw_chicken", 1).await.unwrap_err();
    assert!(matches!(e, GameError::Api { code: 404, .. }) && e.is_market_refusal(), "{e:?}");
    let client = serve_action("bank/withdraw/gold", 460, "withdraw_gold_insufficient_460.json").await;
    let e = client.withdraw_gold("Vangorime", 5).await.unwrap_err();
    assert!(matches!(e, GameError::InsufficientBankGold { .. }) && e.is_market_refusal(), "{e:?}");
}

#[tokio::test]
async fn real_book_with_own_order_never_offers_or_prices_against_it() {
    // Book REAL de raw_chicken (GET /grandexchange/orders?code=raw_chicken) + a nossa ordem como a
    // API a listou (`account: "Vangorime"`, 2 × 13). Sem as 3 ordens de eruphoria a 13, a mais
    // barata de OUTRA conta é 14: se a nossa contasse, seria 13 (e o bot "compraria de si").
    use artifactsmmo_bot::client::DataClient;
    use artifactsmmo_bot::world::market::{Market, OfferSource};
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/grandexchange/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("ge_orders_raw_chicken_with_own.json")))
        .mount(&server).await;
    let client = HttpGameClient::new(server.uri(), "tok");
    let orders = client.get_ge_orders().await.unwrap();
    let own_id = "6afdf691f2e1ad97f65147eb";
    assert!(orders.iter().any(|o| o.id == own_id && o.account.as_deref() == Some("Vangorime")));
    let mut m = Market::build(&orders, &[], &Default::default(), "Vangorime", Some((5, 1)), &Default::default());
    for q in 1..=2 {
        match m.buy_offer("raw_chicken", q).map(|o| o.source) {
            Some(OfferSource::Ge { order_id, .. }) => assert_ne!(order_id, own_id),
            other => panic!("esperava oferta GE de outra conta: {other:?}"),
        }
    }
    for id in ["6afdc16bd0a7dacfe565ec55", "6afdc1ba8e97b8f64e67e70c", "6afdce7bf45b23e69d54c6b6"] {
        m.exclude_order(id);
    }
    assert_eq!(m.cheapest_listing("raw_chicken"), Some(14));
}
