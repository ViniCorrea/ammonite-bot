use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Character {
    pub name: String,
    pub level: i32,
    pub hp: i32,
    pub max_hp: i32,
    pub x: i32,
    pub y: i32,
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
}
