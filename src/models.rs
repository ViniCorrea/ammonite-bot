use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Character {
    pub name: String,
    pub level: i32,
    pub hp: i32,
    pub max_hp: i32,
    pub x: i32,
    pub y: i32,
    // #[serde(default)]: a API sempre manda estes, mas o default deixa o struct
    // desserializar o shape ANTIGO (sem inventário) — os testes/mocks legados que
    // emitem só name/level/hp/... continuam válidos. Em C# seria um valor default
    // via [JsonIgnore]/init; em Python um Field(default_factory=list); em JS um
    // `?? []`. Aqui serde(default) usa Default::Vec (vazio) e 0.
    #[serde(default)]
    pub inventory: Vec<InventorySlot>,
    #[serde(default)]
    pub inventory_max_items: i32,
}

// Um slot do inventário do personagem (parte de GET /characters). A API manda o
// inventário como uma lista de slots de tamanho fixo; slots vazios vêm com
// code "" e quantity 0. Campos extras que a API mande são ignorados pelo serde.
#[derive(Debug, Clone, Deserialize)]
pub struct InventorySlot {
    pub slot: i32,
    pub code: String,
    pub quantity: i32,
}

impl Character {
    // Soma as quantidades de todos os slots. Slots vazios somam 0, então um
    // filtro extra seria desperdício.
    // PERF: itera uma vez sobre o Vec (O(slots), ~<=100), soma i32 → cast p/ u32.
    // Cold path: chamado 1x por tick do `live`, e o bot é I/O-bound pelo cooldown
    // (ver project_cpu_budget_cooldown), então o custo é irrelevante. Em C# seria
    // `inventory.Sum(s => s.quantity)`; em Python `sum(s.quantity for s in inv)`;
    // em JS `inventory.reduce((a,s)=>a+s.quantity,0)`.
    pub fn inv_count(&self) -> u32 {
        self.inventory.iter().map(|s| s.quantity.max(0) as u32).sum()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Cooldown {
    pub total_seconds: i64,
    pub remaining_seconds: i64,
    pub expiration: String, // o parse do timestamp isolado em game.rs onde o cooldown de fato acontece
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MoveData {
    pub cooldown: Cooldown,
    pub character: Character,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GatherData {
    pub cooldown: Cooldown,
    pub character: Character,
}

// Resposta de POST /action/rest. Mesma forma de MoveData/GatherData (cooldown +
// character); mantida como struct própria p/ seguir a convenção existente do
// arquivo. (DRY: os quatro são idênticos — um `ActionData` genérico unificaria,
// mas isso é uma limpeza separada; aqui espelho o padrão vigente.)
#[derive(Debug, Clone, Deserialize)]
pub struct RestData {
    pub cooldown: Cooldown,
    pub character: Character,
}

// Resposta de POST /action/bank/deposit/item (um item). Mapeamos cooldown +
// character (ignoramos `items` e `bank` devolvidos). Mesma convenção dos outros
// *Data. NOTA: verificado ao vivo (Step 1) — a rota real é
// `/action/bank/deposit/item` (não `/action/bank/deposit`) e o corpo é um ARRAY
// de `{code, quantity}` (a API já suporta depositar vários itens numa chamada só,
// até 20). Aqui enviamos um array de 1 elemento por chamada — mantém
// `deposit_item` como a unidade testada pelo brief; ver PERF em game::deposit.
#[derive(Debug, Clone, Deserialize)]
pub struct DepositData {
    pub cooldown: Cooldown,
    pub character: Character,
}

// wrapper do formato {"data": ...} que toda resposta da API usa;
// ao ser genérico, o Rust gera uma versão especializada por tipo (Envelope<Character>, Envelope<MoveData>, ...) em tempo de compilação
#[derive(Debug, Deserialize)]
pub struct Envelope<T> {
    pub data: T,
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_character_from_api_shape() {
        let json = r#"{
            "name": "Aeloria",
            "level": 5,
            "hp": 80,
            "max_hp": 100,
            "x": 3,
            "y": -2
        }"#;
        let character: Character = serde_json::from_str(json).unwrap();
        assert_eq!(character.name, "Aeloria");
        assert_eq!(character.level, 5);
        assert_eq!(character.hp, 80);
        assert_eq!(character.max_hp, 100);
        assert_eq!(character.x, 3);
        assert_eq!(character.y, -2);
    }

    #[test]
    fn deserializes_move_data_with_nested_cooldown_and_character() {
        let json = r#"{
            "cooldown": {
                "total_seconds": 5,
                "remaining_seconds": 5,
                "expiration": "2026-07-20T21:00:05.000Z",
                "reason": "movement"
            },
            "character": {
                "name": "Aeloria",
                "level": 5,
                "hp": 80,
                "max_hp": 100,
                "x": 4,
                "y": -2
            }
        }"#;
        let move_data: MoveData = serde_json::from_str(json).unwrap();
        assert_eq!(move_data.cooldown.total_seconds, 5);
        assert_eq!(move_data.cooldown.reason, "movement");
        assert_eq!(move_data.character.x, 4);
    }

    #[test]
    fn deserializes_gather_data_with_nested_cooldown_and_character() {
        let json = r#"{
            "cooldown": {
                "total_seconds": 31,
                "remaining_seconds": 31,
                "expiration": "2026-07-20T21:05:00.000Z",
                "reason": "gathering"
            },
            "character": {
                "name": "Aeloria",
                "level": 5,
                "hp": 80,
                "max_hp": 100,
                "x": 4,
                "y": -2
            }
        }"#;
        let gather_data: GatherData = serde_json::from_str(json).unwrap();
        assert_eq!(gather_data.cooldown.reason, "gathering");
        assert_eq!(gather_data.character.name, "Aeloria");
    }

    #[test]
    fn deserializes_envelope_wrapping_any_data_shape() {
        let json = r#"{ "data": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0 } }"#;
        let envelope: Envelope<Character> = serde_json::from_str(json).unwrap();
        assert_eq!(envelope.data.name, "Aeloria");
    }

    #[test]
    fn deserializes_character_with_inventory() {
        let json = r#"{
            "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 3, "y": -2,
            "inventory_max_items": 100,
            "inventory": [
                { "slot": 1, "code": "copper_ore", "quantity": 12 },
                { "slot": 2, "code": "", "quantity": 0 },
                { "slot": 3, "code": "ash_wood", "quantity": 8 }
            ]
        }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.inventory_max_items, 100);
        assert_eq!(c.inventory.len(), 3);
        assert_eq!(c.inv_count(), 20); // 12 + 0 + 8
    }

    #[test]
    fn character_without_inventory_fields_defaults_to_empty() {
        // Regression: the pre-existing character JSON (no inventory keys) must still
        // deserialize — serde(default) fills empty Vec + 0. Guards every other test
        // and the mock helpers that emit the old shape.
        let json = r#"{ "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.inv_count(), 0);
        assert_eq!(c.inventory_max_items, 0);
    }
}
