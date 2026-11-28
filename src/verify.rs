// Modo `verify` (Slice 1): checagem de contrato SOMENTE-LEITURA. Compara o JSON real
// da API com o que os nossos modelos tipados conseguem reproduzir e lista os campos
// que o modelo descarta. Nenhuma ação é enviada (só GETs).
use crate::client::HttpGameClient;
use crate::models::Character;
use crate::world::models::{AccountAchievement, Achievement, GeHistoryEntry, GeOrder, Item, MapTile, Monster, Npc, NpcItem, Resource, Task};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

// Caminhos presentes em `raw` e ausentes em `typed` (o JSON re-serializado do modelo).
// Arrays de objetos colapsam em `nome[]`: o mesmo campo ausente em 1000 elementos vira
// UMA linha. Saída ordenada e sem duplicatas.
pub fn unmodeled_fields(raw: &Value, typed: &Value) -> Vec<String> {
    let mut out = BTreeSet::new();
    walk(raw, typed, "", &mut out);
    out.into_iter().collect()
}

fn walk(raw: &Value, typed: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    match (raw, typed) {
        (Value::Object(r), Value::Object(t)) => {
            for (k, rv) in r {
                let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                match t.get(k) {
                    Some(tv) => walk(rv, tv, &path, out),
                    None => { out.insert(path); }
                }
            }
        }
        (Value::Array(r), Value::Array(t)) => {
            let path = format!("{prefix}[]");
            for (i, rv) in r.iter().enumerate() {
                match t.get(i) {
                    Some(tv) => walk(rv, tv, &path, out),
                    None => { out.insert(path.clone()); }
                }
            }
        }
        // Tipos divergentes (ex.: array na API, null/String no modelo): o modelo perde o
        // dado inteiro. Raw null não conta — não há o que perder.
        (r, t) if !r.is_null() && std::mem::discriminant(r) != std::mem::discriminant(t) => {
            out.insert(format!("{prefix} (tipo divergente)"));
        }
        _ => {}
    }
}

// Confere um conjunto de elementos crus contra o modelo `T`: desserializa cada um,
// re-serializa e acumula os campos que o modelo descartou. 1ª falha de parse vira FAIL.
fn check<T: DeserializeOwned + Serialize>(name: &str, raws: &[Value]) -> String {
    let mut unmodeled = BTreeSet::new();
    for raw in raws {
        match serde_json::from_value::<T>(raw.clone()) {
            Ok(t) => {
                // PERF: clone + re-serialização por elemento — roda 1x manualmente (cold path).
                let typed = serde_json::to_value(&t).unwrap_or(Value::Null);
                unmodeled.extend(unmodeled_fields(raw, &typed));
            }
            Err(e) => return format!("FAIL {name} {e} | elemento: {raw}"),
        }
    }
    format!("OK {name} n={} unmodeled={:?}", raws.len(), unmodeled)
}

async fn check_endpoint<T: DeserializeOwned + Serialize>(client: &HttpGameClient, name: &str, endpoint: &str) -> String {
    match client.get_raw_pages(endpoint).await {
        Ok(raws) => check::<T>(name, &raws),
        Err(e) => format!("FAIL {name} (GET {endpoint}) {e}"),
    }
}

// Relatório completo (uma linha por endpoint). Só GETs; um endpoint que falha não aborta os demais.
pub async fn run(client: &HttpGameClient, character: &str) -> String {
    let mut lines = vec![
        check_endpoint::<Item>(client, "items", "items").await,
        check_endpoint::<Monster>(client, "monsters", "monsters").await,
        check_endpoint::<Resource>(client, "resources", "resources").await,
        check_endpoint::<MapTile>(client, "maps", "maps").await,
        check_endpoint::<Npc>(client, "npcs", "npcs/details").await,
        check_endpoint::<Task>(client, "tasks", "tasks/list").await,
        check_endpoint::<NpcItem>(client, "npc_items", "npcs/items").await,
        check_endpoint::<Achievement>(client, "achievements", "achievements").await,
    ];
    // Mercado (slice 4): o livro do GE é lido UMA vez e serve para duas checagens — as ordens
    // e o histórico do código da 1ª ordem (o histórico é por item; sem ordens não há um código
    // representativo, então essa linha vira SKIP).
    match client.get_raw_pages("grandexchange/orders").await {
        Ok(raws) => {
            lines.push(check::<GeOrder>("ge_orders", &raws));
            match raws.first().and_then(|o| o.get("code")).and_then(|c| c.as_str()) {
                Some(code) => lines.push(check_endpoint::<GeHistoryEntry>(
                    client, "ge_history", &format!("grandexchange/history/{code}")).await),
                None => lines.push("SKIP ge_history (livro do GE vazio)".to_string()),
            }
        }
        Err(e) => lines.push(format!("FAIL ge_orders (GET grandexchange/orders) {e}")),
    }
    // O progresso das conquistas é por CONTA: o nome dela vem do próprio personagem.
    match client.get_raw_data(&format!("characters/{character}")).await {
        Ok(raw) => {
            let account = raw.get("account").and_then(|a| a.as_str()).unwrap_or("").to_string();
            lines.push(check::<Character>("character", &[raw]));
            lines.push(if account.is_empty() {
                "SKIP account_achievements (personagem sem campo account)".to_string()
            } else {
                check_endpoint::<AccountAchievement>(client, "account_achievements",
                    &format!("accounts/{account}/achievements")).await
            });
        }
        Err(e) => lines.push(format!("FAIL character {e}")),
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unmodeled_reports_missing_top_level_key() {
        let raw = json!({"a": 1, "b": 2});
        let typed = json!({"a": 1});
        assert_eq!(unmodeled_fields(&raw, &typed), vec!["b".to_string()]);
    }

    #[test]
    fn unmodeled_collapses_array_elements() {
        let raw = json!({"drops": [{"a": 1, "x": 2}, {"a": 1}]});
        let typed = json!({"drops": [{"a": 1}, {"a": 1}]});
        assert_eq!(unmodeled_fields(&raw, &typed), vec!["drops[].x".to_string()]);
    }

    #[test]
    fn unmodeled_empty_when_equal() {
        let v = json!({"a": {"b": [1, 2]}});
        assert!(unmodeled_fields(&v, &v).is_empty());
    }

    #[test]
    fn unmodeled_reports_type_mismatch() {
        // modelo guardou `effects` como null (Option None) mas a API manda dados
        let raw = json!({"effects": [{"code": "x"}], "n": 1});
        let typed = json!({"effects": null, "n": 1});
        assert_eq!(unmodeled_fields(&raw, &typed), vec!["effects (tipo divergente)".to_string()]);
    }

    #[test]
    fn unmodeled_reports_nested_array_path() {
        let raw = json!({"a": [{"b": [{"c": 1, "d": 2}]}]});
        let typed = json!({"a": [{"b": [{"c": 1}]}]});
        assert_eq!(unmodeled_fields(&raw, &typed), vec!["a[].b[].d".to_string()]);
    }

    #[test]
    fn unmodeled_reports_nested_object_key() {
        let raw = json!({"craft": {"skill": "x", "extra": 1}});
        let typed = json!({"craft": {"skill": "x"}});
        assert_eq!(unmodeled_fields(&raw, &typed), vec!["craft.extra".to_string()]);
    }
}
