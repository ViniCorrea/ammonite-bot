mod capture;
mod error;
mod http;

pub use error::GameError;
pub use http::HttpGameClient;

use crate::models::{Character, MoveData, GatherData, RestData, DepositData, FightData, CraftData, WithdrawData, RecycleData, ItemStack, TaskData, TaskCompleteData, EquipData, TaskTradeData, TaskCancelData, UnequipData};

// Decisão consciente: usamos `async fn` puro na trait. O lint alerta que o
// Future gerado não é garantidamente `Send` — o que só importaria se fôssemos
// mandá-lo pra outra thread (tokio::spawn num runtime multi-thread). Este crate
// é interno, sempre consumido por genéricos (dispatch estático, sem `dyn`) e num
// loop single-task gated por cooldown, então nunca precisamos de `Send` aqui.
// Silenciado só nesta trait (não no crate todo) pra não esconder o mesmo alerta
// caso ele importe em outro lugar no futuro.
//
// ADR-0011 (segregação de interface): esta trait é o cliente do *personagem* —
// estado + ações (mover, coletar). `get_character` fica aqui mesmo sendo um GET,
// porque é estado volátil (posição, HP, cooldown), não dado estático do mundo
// (mapas, itens, receitas). O equivalente seria separar uma `IPlayerClient` de
// uma `IWorldDataClient` em C#, ou dois clients HTTP distintos em Python/JS: um
// pra ações do jogador, outro pra consultas de catálogo/mundo. Um `DataClient`
// futuro cobre esse segundo caso.
#[allow(async_fn_in_trait)]
pub trait ActionClient {
    async fn get_character(&self, name: &str) -> Result<Character, GameError>;
    async fn move_character(&self, name: &str, x: i32, y: i32) -> Result<MoveData, GameError>;
    async fn gather(&self, name: &str) -> Result<GatherData, GameError>;
    async fn rest(&self, name: &str) -> Result<RestData, GameError>;
    async fn deposit_item(&self, name: &str, code: &str, quantity: i32) -> Result<DepositData, GameError>;
    async fn fight(&self, name: &str) -> Result<FightData, GameError>;
    async fn craft(&self, name: &str, code: &str, quantity: i32) -> Result<CraftData, GameError>;
    async fn withdraw(&self, name: &str, code: &str, quantity: i32) -> Result<WithdrawData, GameError>;
    async fn recycle(&self, name: &str, code: &str, quantity: i32) -> Result<RecycleData, GameError>;
    // Conteúdo do banco é estado volátil de conta (muda por depósito/retirada) —
    // por isso fica em ActionClient, não em DataClient (ADR-0011). Um item_code
    // por chamada, espelhando o filtro real do endpoint (GET /my/bank/items?item_code=...).
    // `item_code` vazio ("") = sem filtro: o banco inteiro (paginado).
    async fn get_bank_items(&self, item_code: &str) -> Result<Vec<ItemStack>, GameError>;
    // Tasks Master: ambas sem corpo; o personagem precisa estar no tile do mestre certo.
    // Equipa `code` no `slot` (ex.: "weapon"). A API recebe um ARRAY de itens; mandamos 1.
    // `quantity` só vale para utilities (1–100); para os demais slots use 1.
    async fn equip(&self, name: &str, code: &str, slot: &str, quantity: i32) -> Result<EquipData, GameError>;
    // Desequipa o `slot` (ex.: "helmet"). Mesmo formato de body (array de 1) e resposta do equip.
    async fn unequip(&self, name: &str, slot: &str, quantity: i32) -> Result<UnequipData, GameError>;
    async fn task_new(&self, name: &str) -> Result<TaskData, GameError>;
    async fn task_complete(&self, name: &str) -> Result<TaskCompleteData, GameError>;
    // Entrega `quantity` de `code` ao mestre de ITENS (parcial permitido; 475 se exceder).
    async fn task_trade(&self, name: &str, code: &str, quantity: i32) -> Result<TaskTradeData, GameError>;
    // Cancela a task ativa (custa 1 tasks_coin; no mestre do tipo da task).
    async fn task_cancel(&self, name: &str) -> Result<TaskCancelData, GameError>;
}

use crate::world::models::{Resource, MapTile, Item, Monster, Npc, Task};

// GETs do mundo (dados estáticos). Segregado de ActionClient (ADR-0011): o
// carregador de conhecimento/planejador depende só disto. Mesmo padrão de
// genéricos/dispatch estático — HttpGameClient implementa as duas traits.
#[allow(async_fn_in_trait)]
pub trait DataClient {
    async fn get_resources(&self) -> Result<Vec<Resource>, GameError>;
    async fn get_maps(&self) -> Result<Vec<MapTile>, GameError>;
    async fn get_server_version(&self) -> Result<String, GameError>;
    async fn get_items(&self) -> Result<Vec<Item>, GameError>;
    async fn get_monsters(&self) -> Result<Vec<Monster>, GameError>;
    async fn get_npcs(&self) -> Result<Vec<Npc>, GameError>;
    async fn get_tasks(&self) -> Result<Vec<Task>, GameError>;
}

// Dublê de teste (equivalente a um Mock<IGameClient> do Moq em C#, ou um
// unittest.mock com side_effect em Python). Só compilado em `cargo test`,
// então não pesa no binário de produção.
#[cfg(test)]
mod mock;
#[cfg(test)]
pub(crate) use mock::{character_at, deposit_ok, gather_ok, move_ok, rest_ok, MockGameClient, MockDataClient};
