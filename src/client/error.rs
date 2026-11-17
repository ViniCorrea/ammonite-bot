use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Deserialize)]
pub(crate) struct ErrorEnvelope {
    pub error: ErrorBody,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ErrorBody {
    pub code: i32,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum GameError {
    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("JSON parsing error: {0}")]
    Parse(#[from] serde_json::Error),

    #[error("Character is in cooldown: {message}")]
    OnCooldown { message: String },

    #[error("Character not found")]
    CharacterNotFound,

    // Distinta de CharacterNotFound (erro 498 da API, "personagem não existe no
    // servidor"): esta é um bug interno de extração — o próprio nome do bot não
    // apareceu em FightData.characters. Ver src/brain/executor.rs::Step::Fight.
    #[error("Own character missing from fight response: {name}")]
    CharacterMissingFromFight { name: String },

    #[error("Already at destination")]
    AlreadyAtDestination,

    #[error("Inventory is full")]
    InventoryFull,

    #[error("Rate limited: {message}")]
    RateLimited { message: String },

    #[error("Character's skill level is too low: {message}")]
    SkillLevelTooLow { message: String },

    #[error("Missing required item(s): {message}")]
    MissingItems { message: String },

    #[error("Bank is full: {message}")]
    BankFull { message: String },

    #[error("API Error {code}: {message}")]
    Api { code: i32, message: String },
}

pub(crate) fn map_error_code(code: i32, message: String) -> GameError {
    match code {
        429 => GameError::RateLimited { message },
        499 => GameError::OnCooldown { message },
        498 => GameError::CharacterNotFound,
        490 => GameError::AlreadyAtDestination,
        497 => GameError::InventoryFull,
        493 => GameError::SkillLevelTooLow { message },
        478 => GameError::MissingItems { message },
        462 => GameError::BankFull { message },
        _ => GameError::Api { code, message },
    }
}

impl GameError {
    // A API RECUSOU o equip/unequip por regra do jogo (slot, condição, nível, item ausente
    // ou não equipável): repetir não adianta → skip-list. Todo o resto (rede, 5xx, rate
    // limit, cooldown, inventário cheio, parse...) é transitório ou de estado e segue o
    // caminho normal de falha com backoff. 478 chega como MissingItems e 493 como
    // SkillLevelTooLow (ver map_error_code); os demais códigos ficam em Api.
    pub fn is_gear_refusal(&self) -> bool {
        match self {
            GameError::MissingItems { .. } | GameError::SkillLevelTooLow { .. } => true,
            // 404 item não encontrado, 422 payload inválido, 484 máx. de utilities,
            // 485 já equipado, 491 erro de slot, 496 condição não atendida.
            GameError::Api { code, .. } => matches!(code, 404 | 422 | 484 | 485 | 491 | 496),
            _ => false,
        }
    }

    // Falha TRANSITÓRIA do servidor/transporte: rede, HTTP 5xx com envelope de erro, rate limit
    // ou cooldown (estes dois já foram retentados no executor; chegar aqui = orçamento esgotado).
    // Nada no pedido está errado: repetir o MESMO passo depois é o certo (não é motivo para
    // abandonar uma meta). Limite: um 5xx com corpo NÃO-JSON (página HTML de proxy) vira Parse e
    // não entra aqui — fica com o caminho de erro não-transitório.
    // PERF: teste de discriminante + faixa de i32; zero alocação.
    pub fn is_transient_server(&self) -> bool {
        match self {
            GameError::Network(_) | GameError::RateLimited { .. } | GameError::OnCooldown { .. } => true,
            GameError::Api { code, .. } => (500..=599).contains(code),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn gear_refusal_only_for_rule_errors() {
        for code in [404, 422, 478, 484, 485, 491, 493, 496] {
            assert!(map_error_code(code, String::new()).is_gear_refusal(), "{code} é recusa");
        }
        for code in [429, 486, 497, 498, 499, 500, 503] {
            assert!(!map_error_code(code, String::new()).is_gear_refusal(), "{code} não é recusa");
        }
    }

    use super::*;

    #[test]
    fn transient_server_only_for_5xx_and_throttling() {
        for code in [500, 502, 503, 504, 599] {
            assert!(map_error_code(code, String::new()).is_transient_server(), "{code} é transitório");
        }
        for code in [404, 429, 499] {
            // 429/499 chegam como RateLimited/OnCooldown: também transitórios.
            assert_eq!(map_error_code(code, String::new()).is_transient_server(), code != 404, "{code}");
        }
        for code in [422, 462, 478, 486, 490, 493, 497, 498, 600] {
            assert!(!map_error_code(code, String::new()).is_transient_server(), "{code} não é transitório");
        }
    }

    #[test]
    fn maps_499_to_on_cooldown_with_message() {
        let err = map_error_code(499, "Character is in cooldown.".to_string());
        assert!(matches!(err, GameError::OnCooldown { message } if message == "Character is in cooldown."));
    }

    #[test]
    fn maps_498_to_character_not_found() {
        let err = map_error_code(498, "Character not found.".to_string());
        assert!(matches!(err, GameError::CharacterNotFound));
    }

    #[test]
    fn maps_490_to_already_at_destination() {
        let err = map_error_code(490, "Already at destination.".to_string());
        assert!(matches!(err, GameError::AlreadyAtDestination));
    }

    #[test]
    fn maps_497_to_inventory_full() {
        let err = map_error_code(497, "Inventory is full.".to_string());
        assert!(matches!(err, GameError::InventoryFull));
    }

    #[test]
    fn maps_unknown_code_to_generic_api_error() {
        let err = map_error_code(404, "Not found.".to_string());
        assert!(matches!(err, GameError::Api { code: 404, .. }));
    }

    #[test]
    fn maps_429_to_rate_limited() {
        let err = map_error_code(429, "Too many requests.".to_string());
        assert!(matches!(err, GameError::RateLimited { message } if message == "Too many requests."));
    }

    #[test]
    fn maps_493_to_skill_level_too_low() {
        let err = map_error_code(493, "The character's skill level is too low.".to_string());
        assert!(matches!(err, GameError::SkillLevelTooLow { message } if message == "The character's skill level is too low."));
    }

    #[test]
    fn maps_478_to_missing_items() {
        let err = map_error_code(478, "Missing required item(s).".to_string());
        assert!(matches!(err, GameError::MissingItems { message } if message == "Missing required item(s)."));
    }

    #[test]
    fn maps_462_to_bank_full() {
        let err = map_error_code(462, "Your bank is full.".to_string());
        assert!(matches!(err, GameError::BankFull { message } if message == "Your bank is full."));
    }
}