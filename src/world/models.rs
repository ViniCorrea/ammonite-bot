use serde::{Serialize, Deserialize};

// Definição ESTÁTICA de um recurso (GET /resources): "o quê" existe.
// Enxuto de propósito — só o que o GOAP consome nesta fatia (o "onde" vem do mapa).
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    // Quais itens este recurso pode devolver ao ser coletado (ex.: copper_rocks
    // dropa copper_ore). Reutiliza DropRate — mesmo shape do Monster.drops.
    #[serde(default)]
    pub drops: Vec<DropRate>,
}

// Um tile do mapa (GET /maps): "onde". O conteúdo relevante (recurso/monstro/
// banco...) NÃO fica no topo do tile — a API o aninha em `interactions.content`
// (shape verificado AO VIVO). Campos extras do tile (map_id, name, access,
// transition) são ignorados pelo serde por padrão.
//
// NOTA de escopo: o mesmo (x,y) pode existir em camadas diferentes (`layer`).
// As DECISÕES do bot ignoram a camada de propósito; só a cena da UI
// (world::scenery) usa `layer` e `skin`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MapTile {
    pub x: i32,
    pub y: i32,
    // Desenho do tile e camada. serde(default) → "".
    #[serde(default)] pub skin: String,
    #[serde(default)] pub layer: String,
    pub interactions: MapInteractions,
}

// A "caixa" de interações do tile. Nesta fatia só nos importa `content`
// (o que há PARA interagir no tile); `transition` e outros são ignorados.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MapInteractions {
    pub content: Option<MapContent>,
}

// O conteúdo de um tile. `type` é keyword do Rust → renomeamos o campo.
// (Em C# usaríamos [JsonPropertyName("type")]; em Python, Field(alias="type");
// em JS não há colisão. serde faz o mesmo papel com rename.)
#[derive(Debug, Clone, Serialize, Deserialize)]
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

// Receita de crafting de um item (parte do ItemSchema, campo `craft`).
// PERF: Strings/Vec alocam na desserialização — catálogo boot-time, amortiza a
// ~zero (ADR-0004), mesma troca já documentada nos structs vizinhos.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CraftInfo {
    pub skill: String,
    pub level: i32,
    pub items: Vec<RecipeItem>,
    pub quantity: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipeItem {
    pub code: String,
    pub quantity: i32,
}

// Catálogo GET /items (ItemSchema) — enxuto (serde ignora conditions/effects
// por ora). PERF: Strings alocam na desserialização; catálogo é boot-time p/ cache
// futuro, alocação amortiza a ~zero (ADR-0004).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub code: String,
    pub name: String,
    pub level: i32,
    #[serde(rename = "type")]
    pub type_: String,
    pub subtype: String,
    // Matéria-prima (ex.: copper_ore) não tem `craft` na resposta da API —
    // serde(default) desserializa isso como None em vez de falhar.
    #[serde(default)]
    pub craft: Option<CraftInfo>,
    // Efeitos ao equipar (ex.: attack_air 6). serde(default): cache antigo sem o campo → vazio.
    #[serde(default)]
    pub effects: Vec<Effect>,
    // Condições para equipar (nível, skill, conquista). serde(default): cache/mocks antigos → vazio.
    #[serde(default)]
    pub conditions: Vec<crate::gear::Condition>,
}

// {code, value} de um efeito de item (EffectSchema, enxuto).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Effect {
    pub code: String,
    pub value: i32,
}

impl Item {
    // Soma dos efeitos `attack_*` — métrica v1 de "poder da arma" (ignora crítico e a
    // resistência do alvo). PERF: O(efeitos) por consulta, ~<=6; desprezível (ADR-0004).
    pub fn attack_total(&self) -> i32 {
        self.effects.iter().filter(|e| e.code.starts_with("attack_")).map(|e| e.value).sum()
    }
}

// Catálogo GET /monsters (MonsterSchema) — subset de combate (escalares coesos).
// PERF: as Strings (code, name) alocam na desserialização — mesma troca do Item
// acima; catálogo é boot-time p/ cache futuro, a alocação amortiza a ~zero (ADR-0004).
// Os escalares i32 são copiados inline (zero heap).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Monster {
    pub code: String,
    pub name: String,
    pub level: i32,
    pub hp: i32,
    pub attack_fire: i32,
    pub attack_earth: i32,
    pub attack_water: i32,
    pub attack_air: i32,
    pub res_fire: i32,
    pub res_earth: i32,
    pub res_water: i32,
    pub res_air: i32,
    pub min_gold: i32,
    pub max_gold: i32,
    pub drops: Vec<DropRate>,
    // Stats extras de combate do monstro. serde(default): shapes/caches antigos → 0 / vazio.
    #[serde(default)] pub critical_strike: i32,
    #[serde(default)] pub initiative: i32,
    #[serde(default)] pub effects: Vec<Effect>,
}

// Taxa de drop de um monstro (DropRateSchema).
// PERF: `code` é a única String (aloca na desserialização, boot-time → amortiza a
// ~zero, ADR-0004); rate/min/max são i32 inline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DropRate {
    pub code: String,
    pub rate: i32,
    pub min_quantity: i32,
    pub max_quantity: i32,
}

// Catálogo GET /npcs/details (NPCSchema) — enxuto.
// PERF: Strings (code, name, type_) alocam na desserialização — boot-time p/ cache,
// amortiza a ~zero (ADR-0004); mesma troca do Item acima.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Npc {
    pub code: String,
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
}

// Catálogo GET /tasks/list (TaskFullSchema). `skill` é Option: tasks de monstro
// não têm skill.
// PERF: Strings (code, type_, e o Option<String> skill) alocam na desserialização —
// boot-time p/ cache, amortiza a ~zero (ADR-0004); level/min/max são i32 inline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub code: String,
    pub level: i32,
    #[serde(rename = "type")]
    pub type_: String,
    pub min_quantity: i32,
    pub max_quantity: i32,
    #[serde(default)]
    pub skill: Option<String>,
}

// ---- Mercado (slice 4) ----
// Diferente do resto deste arquivo, estes três NÃO são dados estáticos: o livro de ordens e
// o histórico mudam a cada minuto (overlay dinâmico do mundo) — por isso não entram no cache
// de disco (cache/world.json); quem os usa relê com uma cadência própria.
// Lenientes de propósito: `#[serde(default)]` no struct inteiro → um campo ausente vira o
// Default (""/0/None) em vez de derrubar a página toda. Quem consome (Market, Task 2) trata
// preço/quantidade 0 como "sem oferta". Serialize existe para o `verify` diffar o JSON real.

// Ordem do Grand Exchange (GEOrderSchema) — GET /grandexchange/orders e /my/grandexchange/orders.
// `type_` fica String ("sell"|"buy") e não enum: um tipo novo da API não quebra a página
// inteira; os helpers abaixo são a única comparação de string espalhada pelo código.
// `account` é nullable no schema → Option.
// PERF: 4 Strings + Option<String> alocam por ordem; livro de ordens tem ~centenas de
// entradas e é relido a cada N ticks (MARKET_REFRESH_TICKS) — cold path frente ao cooldown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeOrder {
    pub id: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub account: Option<String>,
    pub code: String,
    pub quantity: i32,
    pub price: i32, // por unidade
    pub created_at: String,
}

impl GeOrder {
    // Ordem de VENDA: alguém vende → nós podemos comprar dela (ge_buy).
    pub fn is_sell(&self) -> bool { self.type_ == "sell" }
    // Ordem de COMPRA: alguém compra → nós podemos vender para ela (ge_fill).
    pub fn is_buy(&self) -> bool { self.type_ == "buy" }
}

// Venda concluída no GE (GEOrderHistorySchema) — GET /grandexchange/history/{code} (últimos 7 dias).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeHistoryEntry {
    pub order_id: String,
    pub seller: String,
    pub buyer: String,
    pub code: String,
    pub quantity: i32,
    pub price: i32, // por unidade
    pub sold_at: String,
}

// Item a resgatar (PendingItemSchema) — GET /my/pending_items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingItem {
    pub id: String,
    pub source: String,
    pub description: String,
    pub gold: i32,
    pub items: Vec<crate::models::ItemStack>,
    pub claimed_at: Option<String>,
}

// Evento ativo (ActiveEventSchema) — GET /events/active. Mercador temporário = evento com o
// código de um NPC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActiveEvent {
    pub code: String,
    pub expiration: String,
}

// Item negociado por um NPC mercador (NPCItemSchema) — GET /npcs/items.
// `buy_price` = quanto o NPC nos COBRA; `sell_price` = quanto o NPC nos PAGA. Qualquer um pode
// ser null (o NPC só vende, ou só compra) → Option. `currency` é "gold" ou o código do item-moeda
// (ex.: "tasks_coin") — preço em outra moeda não é preço em ouro.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcItem {
    pub code: String,
    pub npc: String,
    pub currency: String,
    pub buy_price: Option<i32>,
    pub sell_price: Option<i32>,
}

// ---- Conquistas (slice 6) ----
// `type_` fica como String de propósito: uma temporada nova pode trazer tipos que não
// conhecemos; o planejador marca como bloqueado em vez de o catálogo inteiro falhar no parse.
// Os `default` seguem a mesma ideia (só o essencial é obrigatório). description/rewards são
// ignorados: nenhuma decisão usa.
// PERF: String por tipo/alvo (um enum + interning evitaria alocar), mas são ~100 conquistas
// lidas 1x a cada dezenas de ticks, compartilhadas por Arc — irrelevante.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Objective {
    #[serde(rename = "type")]
    pub type_: String,
    // null em combat_level, task, recycling, favor.
    #[serde(default)]
    pub target: Option<String>,
    pub total: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Achievement {
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub points: i32,
    #[serde(default)]
    pub objectives: Vec<Objective>,
}

// GET /accounts/{account}/achievements: o mesmo, mais o progresso da CONTA.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountObjective {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub progress: i32,
    pub total: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountAchievement {
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub points: i32,
    #[serde(default)]
    pub objectives: Vec<AccountObjective>,
    // None = ainda não concluída.
    #[serde(default)]
    pub completed_at: Option<String>,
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
    fn deserializes_resource_with_drops() {
        let json = r#"{ "code": "copper_rocks", "name": "Copper Rocks", "skill": "mining", "level": 1,
            "drops": [{"code":"copper_ore","rate":1,"min_quantity":1,"max_quantity":1}] }"#;
        let r: Resource = serde_json::from_str(json).unwrap();
        assert_eq!(r.drops[0].code, "copper_ore");
    }

    #[test]
    fn deserializes_map_tile_with_resource_content() {
        // Shape REAL da API (verificado ao vivo): content aninhado em `interactions`,
        // + campos extras (map_id, name, layer, transition) que serde ignora.
        let json = r#"{ "map_id": 26, "name": "Mine", "x": 3, "y": -5, "layer": "underground", "skin": "mine_1",
            "interactions": { "content": { "type": "resource", "code": "gold_rocks" }, "transition": null } }"#;
        let t: MapTile = serde_json::from_str(json).unwrap();
        assert_eq!((t.skin.as_str(), t.layer.as_str()), ("mine_1", "underground"));
        assert_eq!((t.x, t.y), (3, -5));
        let c = t.interactions.content.unwrap();
        assert_eq!(c.type_, "resource");
        assert_eq!(c.code, "gold_rocks");
    }

    #[test]
    fn deserializes_map_tile_with_empty_content() {
        let json = r#"{ "map_id": 1, "x": 9, "y": 9, "layer": "overworld",
            "interactions": { "content": null, "transition": null } }"#;
        let t: MapTile = serde_json::from_str(json).unwrap();
        assert!(t.interactions.content.is_none());
    }

    #[test]
    fn deserializes_paged_envelope() {
        let json = r#"{ "data": [ { "code": "ash_tree", "skill": "woodcutting", "level": 1 } ], "total": 1, "page": 1, "size": 50, "pages": 1 }"#;
        let env: PagedEnvelope<Resource> = serde_json::from_str(json).unwrap();
        assert_eq!(env.pages, 1);
        assert_eq!(env.data.len(), 1);
    }

    #[test]
    fn desserializa_item() {
        let json = r#"{ "name": "Copper Dagger", "code": "copper_dagger", "level": 1, "type": "weapon", "subtype": "dagger", "description": "d", "tradeable": true, "recyclable": true, "craft": null }"#;
        let it: Item = serde_json::from_str(json).unwrap();
        assert_eq!(it.code, "copper_dagger");
        assert_eq!(it.type_, "weapon");
    }

    #[test]
    fn desserializa_item_com_receita() {
        let json = r#"{ "name": "Copper Dagger", "code": "copper_dagger", "level": 1, "type": "weapon",
            "subtype": "dagger", "description": "d", "tradeable": true, "recyclable": true,
            "craft": { "skill": "weaponcrafting", "level": 1, "quantity": 1,
                       "items": [ { "code": "copper", "quantity": 6 } ] } }"#;
        let it: Item = serde_json::from_str(json).unwrap();
        let craft = it.craft.unwrap();
        assert_eq!(craft.skill, "weaponcrafting");
        assert_eq!(craft.level, 1);
        assert_eq!(craft.items[0].code, "copper");
        assert_eq!(craft.items[0].quantity, 6);
    }

    #[test]
    fn desserializa_monster() {
        let json = r#"{ "name":"Chicken","code":"chicken","level":1,"type":"chicken","hp":60,
            "attack_fire":0,"attack_earth":0,"attack_water":0,"attack_air":0,
            "res_fire":0,"res_earth":0,"res_water":0,"res_air":0,
            "critical_strike":0,"initiative":0,"effects":[],"min_gold":0,"max_gold":5,
            "drops":[{"code":"feather","rate":10,"min_quantity":1,"max_quantity":1}] }"#;
        let m: Monster = serde_json::from_str(json).unwrap();
        assert_eq!(m.hp, 60);
        assert_eq!(m.drops[0].code, "feather");
    }

    #[test]
    fn desserializa_npc() {
        let json = r#"{ "name":"Bartender","code":"bartender","description":"d","type":"merchant","items":[] }"#;
        let n: Npc = serde_json::from_str(json).unwrap();
        assert_eq!(n.type_, "merchant");
    }

    #[test]
    fn desserializa_task() {
        // skill pode vir null (tasks de monstro) → Option<String>.
        let json = r#"{ "code":"copper_ore","level":1,"type":"resources","min_quantity":10,"max_quantity":20,"skill":"mining","rewards":{} }"#;
        let t: Task = serde_json::from_str(json).unwrap();
        assert_eq!(t.min_quantity, 10);
        assert_eq!(t.skill.as_deref(), Some("mining"));
    }

    #[test]
    fn item_parses_effects_and_sums_attack() {
        let j = r#"{"code":"copper_dagger","name":"d","level":1,"type":"weapon","subtype":"",
            "effects":[{"code":"attack_air","value":6,"description":"x"},{"code":"critical_strike","value":35,"description":"y"}]}"#;
        let i: Item = serde_json::from_str(j).unwrap();
        assert_eq!(i.attack_total(), 6); // crítico não entra na métrica v1
    }

    #[test]
    fn item_parses_conditions_from_real_shape() {
        // Shape real de GET /items (conditions: code/operator/value).
        let j = r#"{"code":"iron_helmet","name":"Iron Helmet","level":10,"type":"helmet","subtype":"",
            "conditions":[{"code":"level","operator":"gt","value":9}],
            "effects":[{"code":"hp","value":30,"description":"x"}]}"#;
        let i: Item = serde_json::from_str(j).unwrap();
        assert_eq!(i.conditions.len(), 1);
        assert!(i.equippable(10, &crate::models::Skills::default()));
        assert!(!i.equippable(9, &crate::models::Skills::default()));
        assert_eq!(i.gear_stats().hp, 30);
    }

    #[test]
    fn item_without_effects_has_zero_attack() {
        let i: Item = serde_json::from_str(r#"{"code":"x","name":"x","level":1,"type":"resource","subtype":""}"#).unwrap();
        assert_eq!(i.attack_total(), 0);
    }
}
