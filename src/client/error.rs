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

    #[error("Already at destination")]
    AlreadyAtDestination,

    #[error("Inventory is full")]
    InventoryFull,

    #[error("Rate limited: {message}")]
    RateLimited { message: String },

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
        _ => GameError::Api { code, message },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}