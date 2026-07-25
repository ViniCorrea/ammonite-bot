use serde::Deserialize;

// Definição ESTÁTICA de um recurso (GET /resources): "o quê" existe.
// Enxuto de propósito — só o que o GOAP consome nesta fatia (o "onde" vem do mapa).
// serde ignora campos não-mapeados (name, drops...) por padrão.
#[derive(Debug, Clone, Deserialize)]
pub struct Resource {
    // PERF: String aloca + copia os bytes do JSON na desserialização (um zero-copy
    // &str com #[serde(borrow)] evitaria isso, mas amarraria o struct ao lifetime
    // do buffer de entrada — como C# `string` (sempre heap) vs `ReadOnlySpan<char>`,
    // Rust deixa a escolha explícita). Aqui é fine: resources são carregados uma
    // vez no boot para um cache de vida longa, a alocação se amortiza a ~zero
    // (bot é I/O-bound fim-a-fim por causa do cooldown; ver project_cpu_budget_cooldown).
    pub code: String,
    pub skill: String,
    pub level: i32,
}

// Um tile do mapa (GET /maps): "onde". content é opcional (tile pode ser vazio).
#[derive(Debug, Clone, Deserialize)]
pub struct MapTile {
    pub x: i32,
    pub y: i32,
    pub content: Option<MapContent>,
}

// O conteúdo de um tile. `type` é keyword do Rust → renomeamos o campo.
// (Em C# usaríamos [JsonPropertyName("type")]; em Python, Field(alias="type");
// em JS não há colisão. serde faz o mesmo papel com rename.)
#[derive(Debug, Clone, Deserialize)]
pub struct MapContent {
    // PERF: mesma troca do Resource.code acima — String aloca por tile desserializado,
    // mas o mapa também é carregado uma vez no boot para o cache; owned é o certo aqui.
    #[serde(rename = "type")]
    pub type_: String,
    pub code: String,
}

// Wrapper das respostas PAGINADAS da API: { data: [...], total, page, size, pages }.
// Genérico: o compilador especializa por T (PagedEnvelope<Resource>, <MapTile>).
// Só mapeamos `data` e `pages` (o que o laço de paginação precisa).
#[derive(Debug, Deserialize)]
pub struct PagedEnvelope<T> {
    // PERF: Vec<T> aqui significa uma alocação de heap por página buscada (serde
    // cresce o Vec conforme desserializa os elementos de `data`). Cold-path — só
    // roda durante a paginação no boot — então não vale a pena pré-dimensionar
    // (não temos `total` mapeado para usar como capacity hint de qualquer forma).
    pub data: Vec<T>,
    pub pages: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_resource_from_api_shape() {
        // GET /resources traz mais campos (name, drops...); serde ignora os não-mapeados.
        let json = r#"{ "code": "copper_rocks", "name": "Copper Rocks", "skill": "mining", "level": 1, "drops": [] }"#;
        let r: Resource = serde_json::from_str(json).unwrap();
        assert_eq!(r.code, "copper_rocks");
        assert_eq!(r.skill, "mining");
        assert_eq!(r.level, 1);
    }

    #[test]
    fn deserializes_map_tile_with_resource_content() {
        let json = r#"{ "x": 2, "y": 0, "content": { "type": "resource", "code": "copper_rocks" } }"#;
        let t: MapTile = serde_json::from_str(json).unwrap();
        assert_eq!((t.x, t.y), (2, 0));
        let c = t.content.unwrap();
        assert_eq!(c.type_, "resource");
        assert_eq!(c.code, "copper_rocks");
    }

    #[test]
    fn deserializes_map_tile_with_empty_content() {
        let json = r#"{ "x": 9, "y": 9, "content": null }"#;
        let t: MapTile = serde_json::from_str(json).unwrap();
        assert!(t.content.is_none());
    }

    #[test]
    fn deserializes_paged_envelope() {
        let json = r#"{ "data": [ { "code": "ash_tree", "skill": "woodcutting", "level": 1 } ], "total": 1, "page": 1, "size": 50, "pages": 1 }"#;
        let env: PagedEnvelope<Resource> = serde_json::from_str(json).unwrap();
        assert_eq!(env.pages, 1);
        assert_eq!(env.data.len(), 1);
    }
}
