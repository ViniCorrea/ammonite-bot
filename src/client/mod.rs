mod capture;
mod error;
mod http;
mod limiter;

pub use error::GameError;
// Só os testes da telemetria conferem a ida e volta código ↔ variante.
#[cfg(test)]
pub(crate) use error::map_error_code;
pub use http::HttpGameClient;
pub use limiter::{metered, timeout_excluding_limiter, Bucket, RateBudget, WaitMeter};

use crate::models::{Character, MoveData, GatherData, RestData, DepositData, FightData, CraftData, WithdrawData, RecycleData, ItemStack, TaskData, TaskCompleteData, EquipData, TaskTradeData, TaskCancelData, UnequipData,
    GeTransactionData, GeOrderCreatedData, NpcTransactionData, BankGoldData, BankDetails, UseData};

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

    // ---- Mercado (slice 4). Todas exigem estar no tile (GE: `grand_exchange`; NPC: o tile do
    // mercador; ouro: um banco) — fora dele a API responde 598 (GameError::NotOnTile). ----
    // Compra `quantity` (1–100) de uma ordem de VENDA `id` de outra conta. Os itens vão direto
    // para o inventário (a resposta lista 497 inventário cheio entre os erros possíveis).
    async fn ge_buy(&self, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError>;
    // Cria uma ordem de VENDA: os itens saem do inventário já na criação (478 se faltar).
    async fn ge_create_sell_order(&self, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError>;
    // Cria uma ordem de COMPRA: price×quantity em ouro fica retido; os itens chegam como
    // pending items quando alguém a preenche.
    async fn ge_create_buy_order(&self, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError>;
    // Cancela uma ordem PRÓPRIA: venda → itens voltam ao inventário; compra → ouro devolvido.
    async fn ge_cancel(&self, name: &str, id: &str) -> Result<GeTransactionData, GameError>;
    // Vende `quantity` (1–100) para uma ordem de COMPRA `id` de outra conta; o ouro vem na hora.
    async fn ge_fill(&self, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError>;
    // Consome `quantity` de um consumível do inventário (POST /my/{name}/action/use).
    async fn use_item(&self, name: &str, code: &str, quantity: i32) -> Result<UseData, GameError>;
    async fn npc_buy(&self, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError>;
    async fn npc_sell(&self, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError>;
    async fn deposit_gold(&self, name: &str, quantity: i32) -> Result<BankGoldData, GameError>;
    async fn withdraw_gold(&self, name: &str, quantity: i32) -> Result<BankGoldData, GameError>;
    // Ordens ativas da CONTA (GET /my/grandexchange/orders, paginado). Sem `name`: a rota é
    // por conta, não por personagem. Fica aqui (não em DataClient) pelo mesmo motivo do banco:
    // estado volátil da conta, autenticado (ADR-0011).
    async fn get_my_ge_orders(&self) -> Result<Vec<GeOrder>, GameError>;
    // Detalhes do banco da CONTA (GET /my/bank): o ouro do banco. Estado volátil autenticado,
    // como get_bank_items (ADR-0011).
    async fn get_bank_details(&self) -> Result<BankDetails, GameError>;
    // Aba Economia (só exibição): negócios da conta nos últimos 7 dias, itens a resgatar e
    // nº de itens distintos no banco.
    async fn get_my_ge_history(&self) -> Result<Vec<GeHistoryEntry>, GameError>;
    async fn get_pending_items(&self) -> Result<Vec<PendingItem>, GameError>;
    async fn get_bank_slots_used(&self) -> Result<u32, GameError>;
}

use crate::world::models::{ActiveEvent, PendingItem, Resource, MapTile, Item, Monster, Npc, Task, GeOrder, GeHistoryEntry, NpcItem, Achievement, AccountAchievement};

// GETs do mundo (dados estáticos). Segregado de ActionClient (ADR-0011): o
// carregador de conhecimento/planejador depende só disto. Mesmo padrão de
// genéricos/dispatch estático — HttpGameClient implementa as duas traits.
#[allow(async_fn_in_trait)]
pub trait DataClient {
    // Orçamento de taxa do processo, se o cliente tiver um (slice 5): o refresh do mercado olha a
    // folga da janela de 1 h antes de ler. Padrão: sem limitador.
    // PERF: devolve o Arc clonado (1 incremento atômico por refresh) em vez de uma referência —
    // o dublê de teste guarda o seu atrás de um Mutex.
    fn rate_budget(&self) -> Option<std::sync::Arc<RateBudget>> { None }
    async fn get_resources(&self) -> Result<Vec<Resource>, GameError>;
    async fn get_maps(&self) -> Result<Vec<MapTile>, GameError>;
    async fn get_server_version(&self) -> Result<String, GameError>;
    async fn get_items(&self) -> Result<Vec<Item>, GameError>;
    async fn get_monsters(&self) -> Result<Vec<Monster>, GameError>;
    async fn get_npcs(&self) -> Result<Vec<Npc>, GameError>;
    async fn get_tasks(&self) -> Result<Vec<Task>, GameError>;
    // ---- Mercado (slice 4): GETs PÚBLICOS, mas voláteis (overlay dinâmico — nunca vão para o
    // cache de disco do mundo). Todos paginados como os demais catálogos. ----
    // Livro de ordens inteiro do GE (venda e compra, todas as contas).
    async fn get_ge_orders(&self) -> Result<Vec<GeOrder>, GameError>;
    // Vendas concluídas de `code` nos últimos 7 dias. Sem histórico (404 da API) → Vec vazio.
    async fn get_ge_history(&self, code: &str) -> Result<Vec<GeHistoryEntry>, GameError>;
    // Todos os itens que os NPCs mercadores vendem/compram, com preço (nullable) e moeda.
    async fn get_npc_items(&self) -> Result<Vec<NpcItem>, GameError>;
    async fn get_active_events(&self) -> Result<Vec<ActiveEvent>, GameError>;
    // ---- Conquistas (slice 6): catálogo e progresso da conta, GETs públicos, paginados. ----
    async fn get_achievements(&self) -> Result<Vec<Achievement>, GameError>;
    // O progresso é volátil (muda a cada ação): nunca vai para o cache de disco do mundo.
    async fn get_account_achievements(&self, account: &str) -> Result<Vec<AccountAchievement>, GameError>;
}

// Dublê de teste (equivalente a um Mock<IGameClient> do Moq em C#, ou um
// unittest.mock com side_effect em Python). Só compilado em `cargo test`,
// então não pesa no binário de produção.
#[cfg(test)]
mod mock;
#[cfg(test)]
pub(crate) use mock::{character_at, deposit_ok, gather_ok, move_ok, network_error, rest_ok, MockGameClient, MockDataClient, SimClient};
