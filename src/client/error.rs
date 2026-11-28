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

    // ---- Mercado (slice 4): códigos documentados no OpenAPI de GE / NPC / ouro no banco ----

    // 598 "<Bank|NPC|Grand Exchange|Workshop|...> not found on this map": o personagem não está
    // no tile da ação. Vale para TODAS as ações com tile (não só mercado). Apesar de cair na
    // faixa 5xx, é regra de posição, não pane do servidor (ver is_transient_server).
    #[error("Not on the right tile for this action: {message}")]
    NotOnTile { message: String },

    // 492: ouro do PERSONAGEM insuficiente (ge buy / create_buy_order / npc buy / deposit gold).
    #[error("Not enough gold: {message}")]
    InsufficientGold { message: String },

    // 460: ouro do BANCO insuficiente (withdraw gold).
    #[error("Insufficient gold in bank: {message}")]
    InsufficientBankGold { message: String },

    // 461: itens/ouro do banco já presos numa transação em andamento (contenção, não regra).
    #[error("Bank transaction already in progress: {message}")]
    BankTransactionInProgress { message: String },

    // 441: o NPC não vende (npc/buy) ou não compra (npc/sell) esse item.
    #[error("Item not available from/to this NPC: {message}")]
    NpcItemUnavailable { message: String },

    // 433: limite de 100 ordens ativas por conta.
    #[error("Grand Exchange order limit reached: {message}")]
    GeOrderLimit { message: String },

    // 434: a ordem não tem tantas unidades (já parcialmente/totalmente preenchida).
    #[error("Grand Exchange order does not contain that many items: {message}")]
    GeNotEnoughInOrder { message: String },

    // 435: negociar com a própria conta (comprar a própria ordem de venda).
    #[error("Cannot trade with yourself: {message}")]
    GeSelfTrade { message: String },

    // 436: outro personagem está transacionando a mesma ordem agora (contenção, não regra).
    #[error("Grand Exchange order busy: {message}")]
    GeOrderBusy { message: String },

    // 437: o item não pode ser negociado no GE.
    #[error("Item cannot be traded on the Grand Exchange: {message}")]
    GeItemNotTradeable { message: String },

    // 438: cancelar ordem de outra conta.
    #[error("Not the owner of this Grand Exchange order: {message}")]
    GeNotOrderOwner { message: String },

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
        598 => GameError::NotOnTile { message },
        492 => GameError::InsufficientGold { message },
        460 => GameError::InsufficientBankGold { message },
        461 => GameError::BankTransactionInProgress { message },
        441 => GameError::NpcItemUnavailable { message },
        433 => GameError::GeOrderLimit { message },
        434 => GameError::GeNotEnoughInOrder { message },
        435 => GameError::GeSelfTrade { message },
        436 => GameError::GeOrderBusy { message },
        437 => GameError::GeItemNotTradeable { message },
        438 => GameError::GeNotOrderOwner { message },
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

    // Num SAQUE do banco, 478 (quantidade) ou 404 "Item not found." (o código sumiu do banco —
    // o que a API real devolve quando outro personagem levou a última unidade; visto ao vivo na
    // Task 6) = vista velha do banco, não recusa de regra.
    // PERF: teste de discriminante; zero alocação.
    pub fn is_withdraw_race(&self) -> bool {
        matches!(self, GameError::MissingItems { .. } | GameError::Api { code: 404, .. })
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
            // 598 (tile errado) já virou NotOnTile em map_error_code e não chega aqui como Api.
            GameError::Api { code, .. } => (500..=599).contains(code),
            _ => false,
        }
    }

    // A API RECUSOU uma ação de mercado (GE/NPC/ouro) por regra do jogo: tile errado, ouro
    // insuficiente, item ausente/não negociável, ordem inexistente/esgotada/alheia/própria,
    // limite de ordens, payload inválido. Repetir o MESMO pedido não adianta → skip-list, sem
    // strike no circuit-breaker. NÃO são recusa: contenção (436 ordem ocupada, 461 banco
    // ocupado — passam sozinhas), inventário cheio (o Deposit resolve), rede/5xx/throttle.
    // Mesma filosofia de is_gear_refusal, conjunto de códigos próprio do mercado.
    // PERF: teste de discriminante; zero alocação.
    pub fn is_market_refusal(&self) -> bool {
        match self {
            GameError::NotOnTile { .. }
            | GameError::InsufficientGold { .. }
            | GameError::InsufficientBankGold { .. }
            | GameError::NpcItemUnavailable { .. }
            | GameError::GeOrderLimit { .. }
            | GameError::GeNotEnoughInOrder { .. }
            | GameError::GeSelfTrade { .. }
            | GameError::GeItemNotTradeable { .. }
            | GameError::GeNotOrderOwner { .. }
            | GameError::MissingItems { .. } => true,
            // 404 ordem/item não encontrado, 422 payload inválido.
            GameError::Api { code, .. } => matches!(code, 404 | 422),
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
    fn ge_and_npc_codes_map_to_typed_variants() {
        // Códigos documentados no OpenAPI dos endpoints de GE/NPC/ouro.
        assert!(matches!(map_error_code(598, "x".into()), GameError::NotOnTile { .. }));
        assert!(matches!(map_error_code(492, "x".into()), GameError::InsufficientGold { .. }));
        assert!(matches!(map_error_code(460, "x".into()), GameError::InsufficientBankGold { .. }));
        assert!(matches!(map_error_code(461, "x".into()), GameError::BankTransactionInProgress { .. }));
        assert!(matches!(map_error_code(441, "x".into()), GameError::NpcItemUnavailable { .. }));
        assert!(matches!(map_error_code(433, "x".into()), GameError::GeOrderLimit { .. }));
        assert!(matches!(map_error_code(434, "x".into()), GameError::GeNotEnoughInOrder { .. }));
        assert!(matches!(map_error_code(435, "x".into()), GameError::GeSelfTrade { .. }));
        assert!(matches!(map_error_code(436, "x".into()), GameError::GeOrderBusy { .. }));
        assert!(matches!(map_error_code(437, "x".into()), GameError::GeItemNotTradeable { .. }));
        assert!(matches!(map_error_code(438, "x".into()), GameError::GeNotOrderOwner { .. }));
    }

    #[test]
    fn market_refusal_only_for_rule_errors() {
        // Recusa de regra: repetir não adianta → skip-list (sem strike no circuit-breaker).
        for code in [404, 422, 433, 434, 435, 437, 438, 441, 460, 478, 492, 598] {
            assert!(map_error_code(code, String::new()).is_market_refusal(), "{code} é recusa de mercado");
        }
        // Contenção (436/461), estado (497 inventário cheio), throttle/cooldown, 5xx: não são recusa.
        for code in [429, 436, 461, 486, 497, 498, 499, 500, 503] {
            assert!(!map_error_code(code, String::new()).is_market_refusal(), "{code} não é recusa de mercado");
        }
    }

    #[test]
    fn not_on_tile_598_is_not_transient_server_error() {
        // 598 cai na faixa 5xx mas é "tile errado" (regra de posição), não pane do servidor:
        // repetir o MESMO passo no mesmo lugar nunca resolve.
        let e = map_error_code(598, "Grand Exchange not found on this map.".into());
        assert!(!e.is_transient_server());
        assert!(!e.is_gear_refusal());
    }

    #[test]
    fn maps_462_to_bank_full() {
        let err = map_error_code(462, "Your bank is full.".to_string());
        assert!(matches!(err, GameError::BankFull { message } if message == "Your bank is full."));
    }
}