use std::collections::VecDeque;
use std::sync::Mutex;

use crate::client::{ActionClient, GameError};
use crate::models::{
    Character, Cooldown, Empty, GatherData, MoveData, RestData, RestPayload, DepositData,
    FightData, FightResult, CraftData, WithdrawData, RecycleData, TaskData, TaskCompleteData, TaskInfo, TaskPayload, EquipData, TaskTradeData, TaskCancelData, UnequipData,
    SkillPayload, SkillInfo, BankPayload, RecyclePayload, RecyclingItems, ItemStack,
    GeTransactionData, GeTransactionPayload, GeTransaction, GeOrderCreatedData, GeOrderCreatedPayload,
    GeOrderCreated, NpcTransactionData, NpcTransactionPayload, NpcTransaction, BankGoldData, BankGoldPayload, GoldAmount, UseData,
};
use crate::world::models::{GeOrder, GeHistoryEntry, NpcItem, Achievement, AccountAchievement};

// Respostas são consumidas da frente de uma fila (VecDeque = Queue<T> do C# /
// collections.deque do Python). Guardamos por VALOR e damos pop_front (move de
// ownership) — assim não precisamos que GameError seja Clone (ele encapsula
// reqwest::Error/serde_json::Error, que não são Clone).
pub(crate) struct MockGameClient {
    // PERF: Mutex aqui é overkill — os testes rodam single-thread. Mas `&self` nos
    // métodos da trait exige interior mutability, e Mutex é o caminho óbvio/seguro;
    // um RefCell seria mais barato (sem syscall de lock) porém não Sync. Como é só
    // teste e o custo é irrelevante, fico no Mutex pela simplicidade.
    character: Mutex<Character>,
    moves: Mutex<VecDeque<Result<MoveData, GameError>>>,
    gathers: Mutex<VecDeque<Result<GatherData, GameError>>>,
    rests: Mutex<VecDeque<Result<RestData, GameError>>>,
    deposits: Mutex<VecDeque<Result<DepositData, GameError>>>,
    fights: Mutex<VecDeque<Result<FightData, GameError>>>,
    task_news: Mutex<VecDeque<Result<TaskData, GameError>>>,
    equips: Mutex<VecDeque<Result<EquipData, GameError>>>,
    withdraws: Mutex<VecDeque<Result<WithdrawData, GameError>>>,
    crafts: Mutex<VecDeque<Result<CraftData, GameError>>>,
    recycles: Mutex<VecDeque<Result<RecycleData, GameError>>>,
    bank_items: Mutex<Vec<ItemStack>>,
    // Códigos que o banco recusa com 462 (banco cheio: código NOVO sem slot livre).
    bank_full_codes: Mutex<Vec<String>>,
    // ---- Mercado (slice 4) ----
    // Livro do GE visto pelas ações (ordens de OUTRAS contas: ge_buy/ge_fill consultam aqui),
    // ordens próprias (get_my_ge_orders; create_*/cancel mantêm coerente), tabela de preços
    // dos NPCs (npc_buy/npc_sell) e ouro no banco. Filas opcionais por ação para injetar
    // erros/respostas; sem fila, o dublê simula o efeito real no personagem.
    ge_book: Mutex<Vec<GeOrder>>,
    // Leituras da aba Economia.
    my_ge_history: Mutex<Vec<GeHistoryEntry>>,
    pending_items: Mutex<Vec<crate::world::models::PendingItem>>,
    active_events: Mutex<Vec<crate::world::models::ActiveEvent>>,
    bank_slots_used: Mutex<u32>,
    fail_events: Mutex<bool>,
    my_ge_orders: Mutex<Vec<GeOrder>>,
    npc_items: Mutex<Vec<NpcItem>>,
    bank_gold: Mutex<i32>,
    next_order_id: Mutex<u32>,
    ge_buys: Mutex<VecDeque<Result<GeTransactionData, GameError>>>,
    // Compra que o SERVIDOR executa mas cuja resposta se perde: aplica o efeito e devolve o erro.
    ge_buys_lost: Mutex<VecDeque<GameError>>,
    withdraw_golds: Mutex<VecDeque<Result<BankGoldData, GameError>>>,
    // Saque que o SERVIDOR executa com a resposta perdida; ao consumir, as leituras de mercado
    // (inclusive GET /my/bank) passam a falhar — o pior caso da review.
    withdraw_golds_lost: Mutex<VecDeque<GameError>>,
    ge_sell_orders: Mutex<VecDeque<Result<GeOrderCreatedData, GameError>>>,
    ge_cancels: Mutex<VecDeque<Result<GeTransactionData, GameError>>>,
    npc_buys: Mutex<VecDeque<Result<NpcTransactionData, GameError>>>,
    npc_sells: Mutex<VecDeque<Result<NpcTransactionData, GameError>>>,
    calls: Mutex<Vec<String>>,
    // DataClient do dublê (live_loop lê o mercado pelo MESMO cliente): histórico por código,
    // log de chamadas de DADOS separado de `calls` (os testes antigos comparam `calls` exatas) e
    // uma chave para simular falha de leitura do mercado.
    ge_history: Mutex<std::collections::HashMap<String, Vec<GeHistoryEntry>>>,
    data_calls: Mutex<Vec<String>>,
    // Conquistas (slice 6): log PRÓPRIO — `data_calls` é comparado pelos oráculos antigos.
    achievements: Mutex<Vec<Achievement>>,
    account_achievements: Mutex<Vec<AccountAchievement>>,
    achievement_calls: Mutex<Vec<String>>,
    fail_achievement_reads: Mutex<bool>,
    achievement_delay: Mutex<std::time::Duration>,
    fail_market_reads: Mutex<bool>,
    // Oráculo de venda (slice 5): move sem resposta enfileirada só move o personagem atual, e
    // leituras do banco seguem um roteiro (venda creditada no meio da execução).
    auto_moves: Mutex<bool>,
    bank_reads: Mutex<VecDeque<i32>>,
    fights_won: Mutex<u32>,
    lose_after: Mutex<Option<u32>>,
    // Latência simulada (slice 5): leituras de mercado e lutas esperam isto (tempo do tokio —
    // pausado nos testes) para personagens concorrentes se intercalarem. O valor lido é o do
    // INÍCIO da chamada (como um GET que sai antes de uma mudança e volta depois).
    read_delay: Mutex<Option<std::time::Duration>>,
    action_delay: Mutex<Option<std::time::Duration>>,
    // Limitador opcional (slice 5, Task 5): leituras de mercado pegam ficha de Data antes do atraso.
    limiter: Mutex<Option<std::sync::Arc<crate::client::RateBudget>>>,
}

impl MockGameClient {
    pub(crate) fn new(character: Character) -> Self {
        MockGameClient {
            character: Mutex::new(character),
            moves: Mutex::new(VecDeque::new()),
            gathers: Mutex::new(VecDeque::new()),
            rests: Mutex::new(VecDeque::new()),
            deposits: Mutex::new(VecDeque::new()),
            fights: Mutex::new(VecDeque::new()),
            task_news: Mutex::new(VecDeque::new()),
            equips: Mutex::new(VecDeque::new()),
            withdraws: Mutex::new(VecDeque::new()),
            crafts: Mutex::new(VecDeque::new()),
            recycles: Mutex::new(VecDeque::new()),
            bank_items: Mutex::new(Vec::new()),
            bank_full_codes: Mutex::new(Vec::new()),
            ge_book: Mutex::new(Vec::new()),
            my_ge_orders: Mutex::new(Vec::new()),
            my_ge_history: Mutex::new(Vec::new()),
            pending_items: Mutex::new(Vec::new()),
            active_events: Mutex::new(Vec::new()),
            bank_slots_used: Mutex::new(0),
            fail_events: Mutex::new(false),
            npc_items: Mutex::new(Vec::new()),
            bank_gold: Mutex::new(0),
            next_order_id: Mutex::new(0),
            ge_buys: Mutex::new(VecDeque::new()),
            ge_buys_lost: Mutex::new(VecDeque::new()),
            withdraw_golds: Mutex::new(VecDeque::new()),
            withdraw_golds_lost: Mutex::new(VecDeque::new()),
            ge_sell_orders: Mutex::new(VecDeque::new()),
            ge_cancels: Mutex::new(VecDeque::new()),
            npc_buys: Mutex::new(VecDeque::new()),
            npc_sells: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
            ge_history: Mutex::new(std::collections::HashMap::new()),
            data_calls: Mutex::new(Vec::new()),
            achievements: Mutex::new(Vec::new()),
            account_achievements: Mutex::new(Vec::new()),
            achievement_calls: Mutex::new(Vec::new()),
            fail_achievement_reads: Mutex::new(false),
            achievement_delay: Mutex::new(std::time::Duration::ZERO),
            fail_market_reads: Mutex::new(false),
            auto_moves: Mutex::new(false),
            bank_reads: Mutex::new(VecDeque::new()),
            fights_won: Mutex::new(0),
            lose_after: Mutex::new(None),
            read_delay: Mutex::new(None),
            action_delay: Mutex::new(None),
            limiter: Mutex::new(None),
        }
    }

    // DataClient do dublê (slice 4, Task 5).
    pub(crate) fn set_ge_history(&self, code: &str, h: Vec<GeHistoryEntry>) { self.ge_history.lock().unwrap().insert(code.to_string(), h); }
    pub(crate) fn data_calls(&self) -> Vec<String> { self.data_calls.lock().unwrap().clone() }
    pub(crate) fn set_achievements(&self, a: Vec<Achievement>) { *self.achievements.lock().unwrap() = a; }
    pub(crate) fn set_account_achievements(&self, a: Vec<AccountAchievement>) { *self.account_achievements.lock().unwrap() = a; }
    pub(crate) fn achievement_calls(&self) -> Vec<String> { self.achievement_calls.lock().unwrap().clone() }
    pub(crate) fn fail_achievement_reads(&self, fail: bool) { *self.fail_achievement_reads.lock().unwrap() = fail; }
    pub(crate) fn set_achievement_delay(&self, d: std::time::Duration) { *self.achievement_delay.lock().unwrap() = d; }
    async fn achievement_read(&self, call: String) -> Result<(), GameError> {
        self.achievement_calls.lock().unwrap().push(call);
        let d = *self.achievement_delay.lock().unwrap();
        if !d.is_zero() { tokio::time::sleep(d).await; }
        if *self.fail_achievement_reads.lock().unwrap() { return Err(network_error()); }
        Ok(())
    }
    pub(crate) fn set_my_ge_history(&self, h: Vec<GeHistoryEntry>) { *self.my_ge_history.lock().unwrap() = h; }
    pub(crate) fn set_pending_items(&self, p: Vec<crate::world::models::PendingItem>) { *self.pending_items.lock().unwrap() = p; }
    pub(crate) fn set_active_events(&self, e: Vec<crate::world::models::ActiveEvent>) { *self.active_events.lock().unwrap() = e; }
    pub(crate) fn set_bank_slots_used(&self, n: u32) { *self.bank_slots_used.lock().unwrap() = n; }
    pub(crate) fn fail_events(&self, fail: bool) { *self.fail_events.lock().unwrap() = fail; }
    pub(crate) fn fail_market_reads(&self, fail: bool) { *self.fail_market_reads.lock().unwrap() = fail; }
    pub(crate) fn set_read_delay(&self, d: std::time::Duration) { *self.read_delay.lock().unwrap() = Some(d); }
    pub(crate) fn set_action_delay(&self, d: std::time::Duration) { *self.action_delay.lock().unwrap() = Some(d); }
    pub(crate) fn set_limiter(&self, b: std::sync::Arc<crate::client::RateBudget>) { *self.limiter.lock().unwrap() = Some(b); }
    async fn read_pause(&self) {
        let limiter = self.limiter.lock().unwrap().clone();
        if let Some(b) = limiter { b.acquire_request(crate::client::Bucket::Data).await; }
        let d = *self.read_delay.lock().unwrap();
        if let Some(d) = d { tokio::time::sleep(d).await; }
    }
    async fn action_pause(&self) {
        let d = *self.action_delay.lock().unwrap();
        if let Some(d) = d { tokio::time::sleep(d).await; }
    }

    fn market_read(&self, call: String) -> Result<(), GameError> {
        self.data_calls.lock().unwrap().push(call);
        if *self.fail_market_reads.lock().unwrap() {
            return Err(GameError::Api { code: 503, message: "mercado indisponível (mock)".into() });
        }
        Ok(())
    }

    // ---- Mercado (slice 4): estado e filas opcionais ----
    pub(crate) fn set_ge_book(&self, orders: Vec<GeOrder>) { *self.ge_book.lock().unwrap() = orders; }
    pub(crate) fn set_my_ge_orders(&self, orders: Vec<GeOrder>) { *self.my_ge_orders.lock().unwrap() = orders; }
    pub(crate) fn set_npc_items(&self, items: Vec<NpcItem>) { *self.npc_items.lock().unwrap() = items; }
    pub(crate) fn set_bank_gold(&self, gold: i32) { *self.bank_gold.lock().unwrap() = gold; }
    pub(crate) fn push_ge_buy(&self, r: Result<GeTransactionData, GameError>) { self.ge_buys.lock().unwrap().push_back(r); }
    pub(crate) fn push_ge_buy_lost(&self, e: GameError) { self.ge_buys_lost.lock().unwrap().push_back(e); }
    pub(crate) fn push_withdraw_gold_lost_then_reads_fail(&self, e: GameError) { self.withdraw_golds_lost.lock().unwrap().push_back(e); }
    pub(crate) fn push_withdraw_gold(&self, r: Result<BankGoldData, GameError>) { self.withdraw_golds.lock().unwrap().push_back(r); }
    pub(crate) fn push_ge_sell_order(&self, r: Result<GeOrderCreatedData, GameError>) { self.ge_sell_orders.lock().unwrap().push_back(r); }
    pub(crate) fn push_ge_cancel(&self, r: Result<GeTransactionData, GameError>) { self.ge_cancels.lock().unwrap().push_back(r); }
    pub(crate) fn push_npc_buy(&self, r: Result<NpcTransactionData, GameError>) { self.npc_buys.lock().unwrap().push_back(r); }
    pub(crate) fn push_npc_sell(&self, r: Result<NpcTransactionData, GameError>) { self.npc_sells.lock().unwrap().push_back(r); }

    // Nova ordem própria (id determinístico "mock-order-N") e devolve o payload de criação.
    fn post_own_order(&self, type_: &str, code: &str, quantity: i32, price: i32) -> GeOrderCreated {
        let mut n = self.next_order_id.lock().unwrap();
        *n += 1;
        let id = format!("mock-order-{}", *n);
        self.my_ge_orders.lock().unwrap().push(GeOrder {
            id: id.clone(), type_: type_.into(), account: Some("mock-account".into()), code: code.into(),
            quantity, price, created_at: "t".into(),
        });
        GeOrderCreated { id, created_at: "t".into(), code: code.into(), quantity, price, total_price: price * quantity }
    }

    pub(crate) fn set_auto_moves(&self, on: bool) { *self.auto_moves.lock().unwrap() = on; }
    pub(crate) fn push_bank_gold_reads(&self, golds: &[i32]) { self.bank_reads.lock().unwrap().extend(golds.iter().copied()); }
    // Luta do fallback: vence `n` vezes e depois perde sempre.
    pub(crate) fn lose_fights_after(&self, n: u32) { *self.lose_after.lock().unwrap() = Some(n); }

    pub(crate) fn push_move(&self, r: Result<MoveData, GameError>) {
        self.moves.lock().unwrap().push_back(r);
    }

    pub(crate) fn push_gather(&self, r: Result<GatherData, GameError>) {
        self.gathers.lock().unwrap().push_back(r);
    }

    pub(crate) fn push_rest(&self, r: Result<RestData, GameError>) {
        self.rests.lock().unwrap().push_back(r);
    }

    pub(crate) fn push_deposit(&self, r: Result<DepositData, GameError>) {
        self.deposits.lock().unwrap().push_back(r);
    }

    pub(crate) fn push_fight(&self, r: Result<FightData, GameError>) {
        self.fights.lock().unwrap().push_back(r);
    }

    pub(crate) fn push_task_new(&self, r: Result<TaskData, GameError>) {
        self.task_news.lock().unwrap().push_back(r);
    }

    // Fila opcional de equip (ex.: um erro da API). Sem fila, o equip "dá certo" e o mock
    // atualiza slot + inventário.
    pub(crate) fn push_equip(&self, r: Result<EquipData, GameError>) {
        self.equips.lock().unwrap().push_back(r);
    }

    // Fila opcional de withdraw (ex.: erro por cache de banco velho). Sem fila: sucesso fixo.
    pub(crate) fn push_withdraw(&self, r: Result<WithdrawData, GameError>) {
        self.withdraws.lock().unwrap().push_back(r);
    }

    // Fila opcional de craft (ex.: recusa da API). Sem fila: sucesso fixo.
    pub(crate) fn push_craft(&self, r: Result<CraftData, GameError>) {
        self.crafts.lock().unwrap().push_back(r);
    }

    // Fila opcional de reciclagem. Sem fila: sucesso sem itens.
    pub(crate) fn push_recycle(&self, r: Result<RecycleData, GameError>) {
        self.recycles.lock().unwrap().push_back(r);
    }

    pub(crate) fn set_bank_full_codes(&self, codes: &[&str]) {
        *self.bank_full_codes.lock().unwrap() = codes.iter().map(|c| c.to_string()).collect();
    }

    pub(crate) fn set_bank_items(&self, items: Vec<ItemStack>) {
        *self.bank_items.lock().unwrap() = items;
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl ActionClient for MockGameClient {
    async fn get_character(&self, name: &str) -> Result<Character, GameError> {
        // PERF: format! aloca uma String nova no heap por chamada. Aqui é log de
        // teste (irrelevante); num hot path real, escrever num buffer reusado
        // (write!) evitaria a alocação. Marco só pra treinar o olho.
        self.calls.lock().unwrap().push(format!("get_character({name})"));
        // PERF: clone() copia o Character (campos Copy + uma String → 1 alocação).
        // A trait pede owned, então devolvemos por valor; sem o clone teríamos que
        // emprestar sob o lock. Custo desprezível neste dublê.
        Ok(self.character.lock().unwrap().clone())
    }

    async fn move_character(&self, _name: &str, x: i32, y: i32) -> Result<MoveData, GameError> {
        // PERF: idem get_character — format! aloca uma String; irrelevante em teste.
        self.calls.lock().unwrap().push(format!("move_character({x},{y})"));
        let queued = self.moves.lock().unwrap().pop_front();
        let r = match queued {
            Some(r) => r,
            None if *self.auto_moves.lock().unwrap() => {
                let mut d = move_ok(x, y);
                d.character = Character { x, y, ..self.character.lock().unwrap().clone() };
                Ok(d)
            }
            None => panic!("MockGameClient: nenhuma resposta de move enfileirada"),
        };
        // Mantém o "estado" do personagem coerente: um move bem-sucedido move o mock.
        if let Ok(ref data) = r {
            // PERF: clone do Character para gravar o novo estado do mock; cópia
            // rasa e barata, só em teste.
            *self.character.lock().unwrap() = data.character.clone();
        }
        r
    }

    async fn gather(&self, _name: &str) -> Result<GatherData, GameError> {
        // PERF: .to_string() aloca. Poderia ser um literal &'static empurrado como
        // Cow<str>, mas o log é Vec<String> (tipo fixo). Irrelevante em teste.
        self.calls.lock().unwrap().push("gather()".to_string());
        self.gathers
            .lock()
            .unwrap()
            .pop_front()
            .expect("MockGameClient: nenhuma resposta de gather enfileirada")
    }

    async fn rest(&self, _name: &str) -> Result<RestData, GameError> {
        self.calls.lock().unwrap().push("rest()".to_string());
        let r = self.rests.lock().unwrap().pop_front()
            .expect("MockGameClient: nenhuma resposta de rest enfileirada");
        // Mantém o "estado" do personagem coerente: um rest bem-sucedido restaura HP.
        if let Ok(ref data) = r {
            *self.character.lock().unwrap() = data.character.clone();
        }
        r
    }

    async fn deposit_item(&self, _name: &str, code: &str, quantity: i32) -> Result<DepositData, GameError> {
        self.calls.lock().unwrap().push(format!("deposit_item({code},{quantity})"));
        if self.bank_full_codes.lock().unwrap().iter().any(|c| c == code) {
            return Err(GameError::BankFull { message: "Your bank is full. (mock)".into() });
        }
        let r = self.deposits.lock().unwrap().pop_front()
            .expect("MockGameClient: nenhuma resposta de deposit enfileirada");
        // Mantém o "estado" do personagem coerente: um deposit bem-sucedido esvazia o slot.
        if let Ok(ref data) = r {
            *self.character.lock().unwrap() = data.character.clone();
        }
        r
    }

    // craft/withdraw/recycle: SEM fila — devolvem um valor fixo determinístico
    // direto (diferente do padrão pop_front dos métodos acima). Motivo: um teste
    // futuro (Task 7) chama estas ações sem enfileirar nada primeiro, e não pode
    // panicar por fila vazia. `fight`, abaixo, ganhou fila própria na Task 5
    // (o executor precisa controlar o FightData — resultado/personagens — por teste).
    async fn fight(&self, name: &str) -> Result<FightData, GameError> {
        self.calls.lock().unwrap().push(format!("fight({name})"));
        self.action_pause().await;
        // Fila opcional: se um teste enfileirou uma resposta, usa-a; senão, o fallback
        // fixo determinístico (win contra "dummy") que os testes de largura de API usam.
        if let Some(r) = self.fights.lock().unwrap().pop_front() {
            return r;
        }
        let result = {
            let mut won = self.fights_won.lock().unwrap();
            if self.lose_after.lock().unwrap().is_some_and(|n| *won >= n) { "loss" } else { *won += 1; "win" }
        };
        Ok(FightData {
            cooldown: past_cooldown("fight"),
            fight: FightResult { result: result.into(), turns: 1, opponent: "dummy".into(), logs: vec![], characters: vec![] },
            characters: vec![self.character.lock().unwrap().clone()],
        })
    }

    async fn craft(&self, name: &str, _code: &str, _quantity: i32) -> Result<CraftData, GameError> {
        // Fixo determinístico: code/quantity não afetam a resposta do dublê.
        self.calls.lock().unwrap().push(format!("craft({name})"));
        if let Some(r) = self.crafts.lock().unwrap().pop_front() {
            return r;
        }
        Ok(CraftData {
            cooldown: past_cooldown("crafting"),
            character: self.character.lock().unwrap().clone(),
            extra: SkillPayload { details: SkillInfo { xp: 0, items: vec![] } },
        })
    }

    async fn withdraw(&self, name: &str, _code: &str, _quantity: i32) -> Result<WithdrawData, GameError> {
        self.calls.lock().unwrap().push(format!("withdraw({name})"));
        if let Some(r) = self.withdraws.lock().unwrap().pop_front() {
            return r;
        }
        Ok(WithdrawData {
            cooldown: past_cooldown("withdraw"),
            character: self.character.lock().unwrap().clone(),
            extra: BankPayload { items: vec![], bank: vec![] },
        })
    }

    async fn recycle(&self, name: &str, _code: &str, _quantity: i32) -> Result<RecycleData, GameError> {
        self.calls.lock().unwrap().push(format!("recycle({name})"));
        if let Some(r) = self.recycles.lock().unwrap().pop_front() {
            return r;
        }
        Ok(RecycleData {
            cooldown: past_cooldown("recycling"),
            character: self.character.lock().unwrap().clone(),
            extra: RecyclePayload { details: RecyclingItems { items: vec![], enhanced: false, gold: 0 } },
        })
    }

    // use: tira as unidades consumidas do inventário do dublê.
    async fn use_item(&self, name: &str, code: &str, quantity: i32) -> Result<UseData, GameError> {
        self.calls.lock().unwrap().push(format!("use({name},{code},{quantity})"));
        let mut c = self.character.lock().unwrap();
        take_from_inventory(&mut c, code, quantity);
        Ok(UseData { cooldown: past_cooldown("use"), character: c.clone(), extra: Empty {} })
    }

    // task_trade: remove `quantity` de `code` do inventário e soma ao task_progress (estado coerente).
    async fn task_trade(&self, name: &str, code: &str, quantity: i32) -> Result<TaskTradeData, GameError> {
        self.calls.lock().unwrap().push(format!("task_trade({name},{code},{quantity})"));
        let mut c = self.character.lock().unwrap().clone();
        if let Some(slot) = c.inventory.iter_mut().find(|s| s.code == code) {
            slot.quantity -= quantity;
        }
        c.task_progress += quantity;
        *self.character.lock().unwrap() = c.clone();
        Ok(TaskTradeData { cooldown: past_cooldown("task"), character: c, extra: Empty {} })
    }

    // task_cancel: zera a task e gasta 1 tasks_coin do inventário (como a API real).
    async fn task_cancel(&self, name: &str) -> Result<TaskCancelData, GameError> {
        self.calls.lock().unwrap().push(format!("task_cancel({name})"));
        let mut c = self.character.lock().unwrap().clone();
        c.task.clear(); c.task_type.clear(); c.task_progress = 0; c.task_total = 0;
        if let Some(slot) = c.inventory.iter_mut().find(|s| s.code == crate::models::TASKS_COIN) {
            slot.quantity -= 1;
        }
        *self.character.lock().unwrap() = c.clone();
        Ok(TaskCancelData { cooldown: past_cooldown("task"), character: c, extra: Empty {} })
    }

    // equip: fila opcional (erros da API); sem fila, grava `code` no slot e move os itens
    // como o jogo real: sai `quantity` do inventário, o item que estava no slot volta para lá.
    async fn equip(&self, name: &str, code: &str, slot: &str, quantity: i32) -> Result<EquipData, GameError> {
        self.calls.lock().unwrap().push(format!("equip({name},{code},{slot},{quantity})"));
        if let Some(r) = self.equips.lock().unwrap().pop_front() {
            return r;
        }
        let mut c = self.character.lock().unwrap().clone();
        if let Some(s) = crate::gear::Slot::from_api(slot) {
            let (old, old_qty) = c.set_slot(s, code.to_string(), quantity);
            take_from_inventory(&mut c, code, quantity);
            if !old.is_empty() { add_to_inventory(&mut c, &old, old_qty); }
        }
        *self.character.lock().unwrap() = c.clone();
        Ok(EquipData { cooldown: past_cooldown("equip"), character: c, extra: Empty {} })
    }

    // unequip: sem fila — esvazia o slot e devolve o item (com a pilha) ao inventário.
    async fn unequip(&self, name: &str, slot: &str, quantity: i32) -> Result<UnequipData, GameError> {
        self.calls.lock().unwrap().push(format!("unequip({name},{slot},{quantity})"));
        let mut c = self.character.lock().unwrap().clone();
        if let Some(s) = crate::gear::Slot::from_api(slot) {
            let (old, old_qty) = c.set_slot(s, String::new(), 0);
            if !old.is_empty() { add_to_inventory(&mut c, &old, old_qty); }
        }
        *self.character.lock().unwrap() = c.clone();
        Ok(UnequipData { cooldown: past_cooldown("unequip"), character: c, extra: Empty {} })
    }

    // task_new: fila opcional; sem fila, sorteia determinístico "chicken" x10 e grava a
    // task no personagem do mock. task_complete: devolve o personagem com a task zerada.
    async fn task_new(&self, name: &str) -> Result<TaskData, GameError> {
        self.calls.lock().unwrap().push(format!("task_new({name})"));
        let r = match self.task_news.lock().unwrap().pop_front() {
            Some(r) => r,
            None => {
                let mut c = self.character.lock().unwrap().clone();
                c.task = "chicken".into(); c.task_type = "monsters".into();
                c.task_progress = 0; c.task_total = 10;
                Ok(TaskData {
                    cooldown: past_cooldown("task"),
                    character: c,
                    extra: TaskPayload { task: TaskInfo { code: "chicken".into(), type_: "monsters".into(), total: 10 } },
                })
            }
        };
        if let Ok(ref data) = r {
            *self.character.lock().unwrap() = data.character.clone();
        }
        r
    }

    async fn task_complete(&self, name: &str) -> Result<TaskCompleteData, GameError> {
        self.calls.lock().unwrap().push(format!("task_complete({name})"));
        let mut c = self.character.lock().unwrap().clone();
        c.task.clear(); c.task_type.clear(); c.task_progress = 0; c.task_total = 0;
        *self.character.lock().unwrap() = c.clone();
        Ok(TaskCompleteData { cooldown: past_cooldown("task"), character: c, extra: Empty {} })
    }

    // Filtra por item_code, simulando o filtro real do servidor — sem fila
    // (fixo/determinístico como craft/withdraw/recycle): o teste configura o
    // estado do banco via set_bank_items ANTES de chamar live_loop/decide.
    async fn get_bank_items(&self, item_code: &str) -> Result<Vec<ItemStack>, GameError> {
        self.calls.lock().unwrap().push(format!("get_bank_items({item_code})"));
        // "" = banco inteiro, como a API sem o filtro item_code.
        Ok(self.bank_items.lock().unwrap().iter().filter(|i| item_code.is_empty() || i.code == item_code).cloned().collect())
    }

    // ---- Mercado (slice 4) ----
    // Sem fila, cada ação aplica no personagem do mock o efeito que a API real aplicaria e
    // recusa com o MESMO GameError que map_error_code produziria (404/441/478/492/460).
    // PERF: clones de Character/ordens por chamada — dublê de teste, irrelevante.

    async fn ge_buy(&self, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError> {
        self.calls.lock().unwrap().push(format!("ge_buy({name},{id},{quantity})"));
        self.action_pause().await;
        if let Some(r) = self.ge_buys.lock().unwrap().pop_front() { return r; }
        let mut book = self.ge_book.lock().unwrap();
        let Some(order) = book.iter_mut().find(|o| o.id == id && o.is_sell()) else {
            return Err(GameError::Api { code: 404, message: "Order not found.".into() });
        };
        if order.quantity < quantity {
            return Err(GameError::GeNotEnoughInOrder { message: "This offer does not contain that many items.".into() });
        }
        let total = order.price * quantity;
        let mut c = self.character.lock().unwrap().clone();
        if c.gold < total {
            return Err(GameError::InsufficientGold { message: "The character does not have enough gold.".into() });
        }
        c.gold -= total;
        add_to_inventory(&mut c, &order.code, quantity);
        order.quantity -= quantity;
        let tx = GeTransaction { id: id.into(), code: order.code.clone(), quantity, price: order.price, total_price: total };
        *self.character.lock().unwrap() = c.clone();
        if let Some(e) = self.ge_buys_lost.lock().unwrap().pop_front() { return Err(e); }
        Ok(GeTransactionData { cooldown: past_cooldown("buy_ge"), character: c, extra: GeTransactionPayload { order: tx } })
    }

    async fn ge_create_sell_order(&self, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError> {
        self.calls.lock().unwrap().push(format!("ge_create_sell_order({name},{code},{quantity},{price})"));
        if let Some(r) = self.ge_sell_orders.lock().unwrap().pop_front() { return r; }
        let mut c = self.character.lock().unwrap().clone();
        if c.quantity_of(code) < quantity {
            return Err(GameError::MissingItems { message: "Missing required item(s).".into() });
        }
        take_from_inventory(&mut c, code, quantity);
        let order = self.post_own_order("sell", code, quantity, price);
        *self.character.lock().unwrap() = c.clone();
        Ok(GeOrderCreatedData { cooldown: past_cooldown("sell_ge"), character: c, extra: GeOrderCreatedPayload { order } })
    }

    async fn ge_create_buy_order(&self, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError> {
        self.calls.lock().unwrap().push(format!("ge_create_buy_order({name},{code},{quantity},{price})"));
        let mut c = self.character.lock().unwrap().clone();
        if c.gold < price * quantity {
            return Err(GameError::InsufficientGold { message: "The character does not have enough gold.".into() });
        }
        c.gold -= price * quantity; // ouro retido na ordem
        let order = self.post_own_order("buy", code, quantity, price);
        *self.character.lock().unwrap() = c.clone();
        Ok(GeOrderCreatedData { cooldown: past_cooldown("buy_order_ge"), character: c, extra: GeOrderCreatedPayload { order } })
    }

    async fn ge_cancel(&self, name: &str, id: &str) -> Result<GeTransactionData, GameError> {
        self.calls.lock().unwrap().push(format!("ge_cancel({name},{id})"));
        if let Some(r) = self.ge_cancels.lock().unwrap().pop_front() { return r; }
        let mut mine = self.my_ge_orders.lock().unwrap();
        let Some(pos) = mine.iter().position(|o| o.id == id) else {
            return Err(GameError::Api { code: 404, message: "Order not found.".into() });
        };
        let o = mine.remove(pos);
        let mut c = self.character.lock().unwrap().clone();
        // Venda → itens voltam ao inventário; compra → ouro retido volta.
        if o.is_sell() { add_to_inventory(&mut c, &o.code, o.quantity); } else { c.gold += o.price * o.quantity; }
        *self.character.lock().unwrap() = c.clone();
        let tx = GeTransaction { id: o.id, code: o.code, quantity: o.quantity, price: o.price, total_price: o.price * o.quantity };
        Ok(GeTransactionData { cooldown: past_cooldown("cancel_ge"), character: c, extra: GeTransactionPayload { order: tx } })
    }

    async fn ge_fill(&self, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError> {
        self.calls.lock().unwrap().push(format!("ge_fill({name},{id},{quantity})"));
        let mut book = self.ge_book.lock().unwrap();
        let Some(order) = book.iter_mut().find(|o| o.id == id && o.is_buy()) else {
            return Err(GameError::Api { code: 404, message: "Buy order not found.".into() });
        };
        if order.quantity < quantity {
            return Err(GameError::GeNotEnoughInOrder { message: "This offer does not contain that many items.".into() });
        }
        let mut c = self.character.lock().unwrap().clone();
        if c.quantity_of(&order.code) < quantity {
            return Err(GameError::MissingItems { message: "Missing required item(s).".into() });
        }
        take_from_inventory(&mut c, &order.code, quantity);
        let total = order.price * quantity;
        c.gold += total;
        order.quantity -= quantity;
        let tx = GeTransaction { id: id.into(), code: order.code.clone(), quantity, price: order.price, total_price: total };
        *self.character.lock().unwrap() = c.clone();
        Ok(GeTransactionData { cooldown: past_cooldown("fill_ge"), character: c, extra: GeTransactionPayload { order: tx } })
    }

    async fn npc_buy(&self, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError> {
        self.calls.lock().unwrap().push(format!("npc_buy({name},{code},{quantity})"));
        self.action_pause().await;
        if let Some(r) = self.npc_buys.lock().unwrap().pop_front() { return r; }
        // buy_price = o que o NPC cobra; null/ausente → o NPC não vende (441).
        let Some((price, currency)) = self.npc_items.lock().unwrap().iter()
            .find(|i| i.code == code).and_then(|i| i.buy_price.map(|p| (p, i.currency.clone())))
        else {
            return Err(GameError::NpcItemUnavailable { message: "This item is not available for purchase.".into() });
        };
        let total = price * quantity;
        let mut c = self.character.lock().unwrap().clone();
        if currency == "gold" {
            if c.gold < total {
                return Err(GameError::InsufficientGold { message: "The character does not have enough gold.".into() });
            }
            c.gold -= total;
        } else {
            if c.quantity_of(&currency) < total {
                return Err(GameError::MissingItems { message: "Missing required item(s).".into() });
            }
            take_from_inventory(&mut c, &currency, total);
        }
        add_to_inventory(&mut c, code, quantity);
        *self.character.lock().unwrap() = c.clone();
        let tx = NpcTransaction { code: code.into(), quantity, currency, price, total_price: total };
        Ok(NpcTransactionData { cooldown: past_cooldown("buy_npc"), character: c, extra: NpcTransactionPayload { transaction: tx } })
    }

    async fn npc_sell(&self, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError> {
        self.calls.lock().unwrap().push(format!("npc_sell({name},{code},{quantity})"));
        if let Some(r) = self.npc_sells.lock().unwrap().pop_front() { return r; }
        // sell_price = o que o NPC paga; null/ausente → o NPC não compra (441).
        let Some((price, currency)) = self.npc_items.lock().unwrap().iter()
            .find(|i| i.code == code).and_then(|i| i.sell_price.map(|p| (p, i.currency.clone())))
        else {
            return Err(GameError::NpcItemUnavailable { message: "This item is not available to be sold.".into() });
        };
        let mut c = self.character.lock().unwrap().clone();
        if c.quantity_of(code) < quantity {
            return Err(GameError::MissingItems { message: "Missing required item(s).".into() });
        }
        take_from_inventory(&mut c, code, quantity);
        let total = price * quantity;
        if currency == "gold" { c.gold += total; } else { add_to_inventory(&mut c, &currency, total); }
        *self.character.lock().unwrap() = c.clone();
        let tx = NpcTransaction { code: code.into(), quantity, currency, price, total_price: total };
        Ok(NpcTransactionData { cooldown: past_cooldown("sell_npc"), character: c, extra: NpcTransactionPayload { transaction: tx } })
    }

    async fn deposit_gold(&self, name: &str, quantity: i32) -> Result<BankGoldData, GameError> {
        self.calls.lock().unwrap().push(format!("deposit_gold({name},{quantity})"));
        let mut c = self.character.lock().unwrap().clone();
        if c.gold < quantity {
            return Err(GameError::InsufficientGold { message: "The character does not have enough gold.".into() });
        }
        c.gold -= quantity;
        let mut bank = self.bank_gold.lock().unwrap();
        *bank += quantity;
        *self.character.lock().unwrap() = c.clone();
        Ok(BankGoldData { cooldown: past_cooldown("deposit_gold"), character: c, extra: BankGoldPayload { bank: GoldAmount { quantity: *bank } } })
    }

    async fn withdraw_gold(&self, name: &str, quantity: i32) -> Result<BankGoldData, GameError> {
        self.calls.lock().unwrap().push(format!("withdraw_gold({name},{quantity})"));
        if let Some(r) = self.withdraw_golds.lock().unwrap().pop_front() { return r; }
        let mut bank = self.bank_gold.lock().unwrap();
        if *bank < quantity {
            return Err(GameError::InsufficientBankGold { message: "Insufficient gold in your bank.".into() });
        }
        *bank -= quantity;
        let mut c = self.character.lock().unwrap().clone();
        c.gold += quantity;
        *self.character.lock().unwrap() = c.clone();
        if let Some(e) = self.withdraw_golds_lost.lock().unwrap().pop_front() {
            *self.fail_market_reads.lock().unwrap() = true;
            return Err(e);
        }
        Ok(BankGoldData { cooldown: past_cooldown("withdraw_gold"), character: c, extra: BankGoldPayload { bank: GoldAmount { quantity: *bank } } })
    }

    async fn get_my_ge_orders(&self) -> Result<Vec<GeOrder>, GameError> {
        self.calls.lock().unwrap().push("get_my_ge_orders()".to_string());
        if *self.fail_market_reads.lock().unwrap() {
            return Err(GameError::Api { code: 503, message: "mercado indisponível (mock)".into() });
        }
        let mine = self.my_ge_orders.lock().unwrap().clone();
        self.read_pause().await;
        Ok(mine)
    }

    // Ouro do banco = o mesmo `bank_gold` que deposit/withdraw_gold movem. Vai para data_calls.
    async fn get_bank_details(&self) -> Result<crate::models::BankDetails, GameError> {
        self.market_read("get_bank_details".into())?;
        if let Some(g) = self.bank_reads.lock().unwrap().pop_front() { *self.bank_gold.lock().unwrap() = g; }
        let gold = *self.bank_gold.lock().unwrap();
        self.read_pause().await;
        Ok(crate::models::BankDetails { slots: 50, gold, ..Default::default() })
    }

    async fn get_my_ge_history(&self) -> Result<Vec<GeHistoryEntry>, GameError> {
        self.market_read("get_my_ge_history".into())?;
        Ok(self.my_ge_history.lock().unwrap().clone())
    }
    async fn get_pending_items(&self) -> Result<Vec<crate::world::models::PendingItem>, GameError> {
        self.market_read("get_pending_items".into())?;
        Ok(self.pending_items.lock().unwrap().clone())
    }
    async fn get_bank_slots_used(&self) -> Result<u32, GameError> {
        self.market_read("get_bank_slots_used".into())?;
        Ok(*self.bank_slots_used.lock().unwrap())
    }
}

// O live_loop lê o mercado pelo mesmo cliente das ações (HttpGameClient implementa as duas
// traits). Catálogos do mundo: vazios (o Knowledge dos testes é montado à mão). Mercado: o book
// público = ordens alheias (`ge_book`) + as próprias (`my_ge_orders`, conta "mock-account"), como
// a API real (que lista todas as contas). Chamadas vão para `data_calls`.
impl crate::client::DataClient for MockGameClient {
    fn rate_budget(&self) -> Option<std::sync::Arc<crate::client::RateBudget>> { self.limiter.lock().unwrap().clone() }
    async fn get_resources(&self) -> Result<Vec<crate::world::models::Resource>, GameError> { Ok(Vec::new()) }
    async fn get_maps(&self) -> Result<Vec<crate::world::models::MapTile>, GameError> { Ok(Vec::new()) }
    async fn get_server_version(&self) -> Result<String, GameError> { Ok("mock".into()) }
    async fn get_items(&self) -> Result<Vec<crate::world::models::Item>, GameError> { Ok(Vec::new()) }
    async fn get_monsters(&self) -> Result<Vec<crate::world::models::Monster>, GameError> { Ok(Vec::new()) }
    async fn get_npcs(&self) -> Result<Vec<crate::world::models::Npc>, GameError> { Ok(Vec::new()) }
    async fn get_tasks(&self) -> Result<Vec<crate::world::models::Task>, GameError> { Ok(Vec::new()) }
    async fn get_ge_orders(&self) -> Result<Vec<GeOrder>, GameError> {
        self.market_read("get_ge_orders".into())?;
        let mut all = self.ge_book.lock().unwrap().clone();
        all.extend(self.my_ge_orders.lock().unwrap().iter().cloned());
        self.read_pause().await;
        Ok(all)
    }
    async fn get_ge_history(&self, code: &str) -> Result<Vec<GeHistoryEntry>, GameError> {
        self.market_read(format!("get_ge_history({code})"))?;
        let h = self.ge_history.lock().unwrap().get(code).cloned().unwrap_or_default();
        self.read_pause().await;
        Ok(h)
    }
    async fn get_npc_items(&self) -> Result<Vec<NpcItem>, GameError> {
        self.market_read("get_npc_items".into())?;
        let items = self.npc_items.lock().unwrap().clone();
        self.read_pause().await;
        Ok(items)
    }
    async fn get_active_events(&self) -> Result<Vec<crate::world::models::ActiveEvent>, GameError> {
        self.market_read("get_active_events".into())?;
        if *self.fail_events.lock().unwrap() {
            return Err(GameError::Api { code: 503, message: "eventos indisponíveis (mock)".into() });
        }
        Ok(self.active_events.lock().unwrap().clone())
    }
    async fn get_achievements(&self) -> Result<Vec<Achievement>, GameError> {
        self.achievement_read("get_achievements".into()).await?;
        Ok(self.achievements.lock().unwrap().clone())
    }
    async fn get_account_achievements(&self, account: &str) -> Result<Vec<AccountAchievement>, GameError> {
        self.achievement_read(format!("get_account_achievements({account})")).await?;
        Ok(self.account_achievements.lock().unwrap().clone())
    }
}

// Inventário do dublê: tira/põe unidades de `code` (slot zerado vira vazio; sem slot, cria).
fn take_from_inventory(c: &mut Character, code: &str, q: i32) {
    if let Some(s) = c.inventory.iter_mut().find(|s| s.code == code) {
        s.quantity -= q;
        if s.quantity <= 0 { s.code.clear(); s.quantity = 0; }
    }
}

fn add_to_inventory(c: &mut Character, code: &str, q: i32) {
    if let Some(s) = c.inventory.iter_mut().find(|s| s.code == code) {
        s.quantity += q;
    } else if let Some(s) = c.inventory.iter_mut().find(|s| s.code.is_empty()) {
        s.code = code.to_string();
        s.quantity = q;
    } else {
        let slot = c.inventory.len() as i32;
        c.inventory.push(crate::models::InventorySlot { slot, code: code.to_string(), quantity: q });
    }
}

// ---- Helpers de construção (fábricas de dados de teste) ----

// GameError::Network de verdade SEM rede: um reqwest::Error de URL inválida (falha no build).
pub(crate) fn network_error() -> GameError {
    GameError::Network(reqwest::Client::new().get("::url inválida::").build().unwrap_err())
}

pub(crate) fn character_at(x: i32, y: i32) -> Character {
    Character {
        name: "hero".to_string(), level: 1, hp: 100, max_hp: 100, x, y,
        // Inventário vazio + capacidade 100 por padrão nos testes. Casos que
        // precisam de itens constroem o Character à mão (ver Task 4/5).
        inventory: Vec::new(), inventory_max_items: 100,
        attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
        res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
        ..Default::default() // task*: sem task ativa
    }
}

// Cooldown já expirado: expiration no passado → wait_for_cooldown vê remaining < 0
// e não dorme. É o truque que deixa os testes instantâneos sem tocar no relógio.
fn past_cooldown(reason: &str) -> Cooldown {
    Cooldown {
        total_seconds: 0,
        remaining_seconds: 0,
        expiration: "2000-01-01T00:00:00Z".to_string(),
        reason: reason.to_string(),
    }
}

pub(crate) fn move_ok(x: i32, y: i32) -> MoveData {
    MoveData { cooldown: past_cooldown("movement"), character: character_at(x, y), extra: Empty {} }
}

pub(crate) fn gather_ok() -> GatherData {
    GatherData {
        cooldown: past_cooldown("gathering"),
        character: character_at(0, 0),
        extra: SkillPayload { details: SkillInfo { xp: 0, items: vec![] } },
    }
}

pub(crate) fn rest_ok() -> RestData {
    RestData { cooldown: past_cooldown("rest"), character: character_at(0, 0), extra: RestPayload { hp_restored: 0 } }
}

pub(crate) fn deposit_ok() -> DepositData {
    DepositData { cooldown: past_cooldown("deposit"), character: character_at(0, 0), extra: Empty {} }
}

// Dublê de teste para `DataClient` (GETs de mundo). Filas de páginas + versão
// + call-log, no mesmo espírito do MockGameClient acima, mas para o segundo
// segregado (ADR-0011). `add_resource`/`add_map` empurram itens individuais
// (não páginas) — quem chama `get_resources`/`get_maps` recebe tudo enfileirado
// concatenado, simulando o `get_all_pages` já achatado.
pub(crate) struct MockDataClient {
    resources: std::sync::Mutex<Vec<crate::world::models::Resource>>,
    maps: std::sync::Mutex<Vec<crate::world::models::MapTile>>,
    monsters: std::sync::Mutex<Vec<crate::world::models::Monster>>,
    items: std::sync::Mutex<Vec<crate::world::models::Item>>,
    // Mercado (slice 4): livro do GE, histórico por código e itens de NPC.
    ge_orders: std::sync::Mutex<Vec<GeOrder>>,
    ge_history: std::sync::Mutex<std::collections::HashMap<String, Vec<GeHistoryEntry>>>,
    npc_items: std::sync::Mutex<Vec<NpcItem>>,
    version: std::sync::Mutex<String>,
    calls: std::sync::Mutex<Vec<String>>,
    version_error: std::sync::Mutex<bool>,
}

impl MockDataClient {
    pub(crate) fn new() -> Self {
        MockDataClient {
            resources: std::sync::Mutex::new(Vec::new()),
            maps: std::sync::Mutex::new(Vec::new()),
            monsters: std::sync::Mutex::new(Vec::new()),
            items: std::sync::Mutex::new(Vec::new()),
            ge_orders: std::sync::Mutex::new(Vec::new()),
            ge_history: std::sync::Mutex::new(std::collections::HashMap::new()),
            npc_items: std::sync::Mutex::new(Vec::new()),
            version: std::sync::Mutex::new("v1".to_string()),
            calls: std::sync::Mutex::new(Vec::new()),
            version_error: std::sync::Mutex::new(false),
        }
    }
    // PERF: v.to_string() aloca uma String nova a partir do &str recebido (cópia
    // dos bytes pro heap). Igual ao gather() do MockGameClient acima: dublê de
    // teste, então é irrelevante — em C# seria um `string` (sempre heap) de
    // qualquer forma; em Python/JS não há distinção owned/borrowed pra notar.
    pub(crate) fn set_version(&self, v: &str) { *self.version.lock().unwrap() = v.to_string(); }
    // Faz get_server_version falhar na próxima (e em toda) chamada — simula um
    // blip de rede no GET de versão, sem afetar get_resources/get_maps/etc.
    pub(crate) fn fail_version(&self) {
        *self.version_error.lock().unwrap() = true;
    }
    // PERF: sem alocação extra aqui — `r`/`t`/`m` já chegam por valor (owned),
    // então push() só move pro Vec (sem clone/copy adicional). Diferente do
    // set_version acima, que recebe emprestado e precisa alocar pra virar owned.
    pub(crate) fn add_resource(&self, r: crate::world::models::Resource) { self.resources.lock().unwrap().push(r); }
    pub(crate) fn add_map(&self, t: crate::world::models::MapTile) { self.maps.lock().unwrap().push(t); }
    pub(crate) fn add_monster(&self, m: crate::world::models::Monster) { self.monsters.lock().unwrap().push(m); }
    pub(crate) fn add_item(&self, i: crate::world::models::Item) { self.items.lock().unwrap().push(i); }
    pub(crate) fn set_ge_orders(&self, o: Vec<GeOrder>) { *self.ge_orders.lock().unwrap() = o; }
    pub(crate) fn set_ge_history(&self, code: &str, h: Vec<GeHistoryEntry>) { self.ge_history.lock().unwrap().insert(code.to_string(), h); }
    pub(crate) fn set_npc_items(&self, i: Vec<NpcItem>) { *self.npc_items.lock().unwrap() = i; }
    // PERF: clone() do Vec<String> inteiro (log de chamadas) — igual ao
    // MockGameClient, custo desprezível em teste. Só existe pra devolver por
    // valor sem manter o lock do Mutex emprestado além do escopo da chamada.
    pub(crate) fn calls(&self) -> Vec<String> { self.calls.lock().unwrap().clone() }
}

impl crate::client::DataClient for MockDataClient {
    async fn get_resources(&self) -> Result<Vec<crate::world::models::Resource>, crate::client::GameError> {
        // PERF: "...".to_string() aloca uma String por chamada só pro log de
        // teste. Igual ao gather() do MockGameClient (mesmo arquivo): num hot
        // path real um buffer reusado (write!) evitaria a alocação; aqui é
        // dublê de teste, custo irrelevante (em C# seria um `string` de
        // qualquer forma; em Python/JS não haveria alocação a "evitar").
        self.calls.lock().unwrap().push("get_resources".to_string());
        // PERF: clone() copia o Vec<Resource> inteiro (Vec + heap de cada
        // String de code/skill) toda vez que o mock é consultado. A trait pede
        // owned, e devolver sem clonar exigiria mover pra fora do Mutex (o que
        // esvaziaria o dublê a cada chamada). Cold path de teste — irrelevante;
        // equivalente a um `List<T>.ToList()` em C# ou `list(x)` em Python.
        Ok(self.resources.lock().unwrap().clone())
    }
    async fn get_maps(&self) -> Result<Vec<crate::world::models::MapTile>, crate::client::GameError> {
        // PERF: idem get_resources — alocação de String só pro log, irrelevante em teste.
        self.calls.lock().unwrap().push("get_maps".to_string());
        // PERF: idem get_resources — clone-on-read do Vec<MapTile> guardado sob o Mutex.
        Ok(self.maps.lock().unwrap().clone())
    }
    async fn get_server_version(&self) -> Result<String, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_server_version".to_string());
        if *self.version_error.lock().unwrap() {
            // Qualquer variante de GameError serve para o teste: loader::load só
            // reage a "foi Err", não ao tipo específico do erro.
            return Err(crate::client::GameError::CharacterNotFound);
        }
        Ok(self.version.lock().unwrap().clone())
    }

    async fn get_items(&self) -> Result<Vec<crate::world::models::Item>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_items".to_string());
        Ok(self.items.lock().unwrap().clone())
    }
    async fn get_monsters(&self) -> Result<Vec<crate::world::models::Monster>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_monsters".to_string());
        // PERF: clone-on-read do Vec<Monster> guardado sob o Mutex — idem get_resources/get_maps.
        Ok(self.monsters.lock().unwrap().clone())
    }
    async fn get_npcs(&self) -> Result<Vec<crate::world::models::Npc>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_npcs".to_string());
        Ok(Vec::new())
    }
    async fn get_tasks(&self) -> Result<Vec<crate::world::models::Task>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_tasks".to_string());
        Ok(Vec::new())
    }
    async fn get_ge_orders(&self) -> Result<Vec<GeOrder>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_ge_orders".to_string());
        Ok(self.ge_orders.lock().unwrap().clone())
    }
    // Código sem histórico → vazio (espelha o 404→vazio do HttpGameClient).
    async fn get_ge_history(&self, code: &str) -> Result<Vec<GeHistoryEntry>, crate::client::GameError> {
        self.calls.lock().unwrap().push(format!("get_ge_history({code})"));
        Ok(self.ge_history.lock().unwrap().get(code).cloned().unwrap_or_default())
    }
    async fn get_npc_items(&self) -> Result<Vec<NpcItem>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_npc_items".to_string());
        Ok(self.npc_items.lock().unwrap().clone())
    }
    async fn get_active_events(&self) -> Result<Vec<crate::world::models::ActiveEvent>, crate::client::GameError> { Ok(Vec::new()) }
    async fn get_achievements(&self) -> Result<Vec<Achievement>, crate::client::GameError> {
        self.calls.lock().unwrap().push("get_achievements".to_string());
        Ok(Vec::new())
    }
    async fn get_account_achievements(&self, account: &str) -> Result<Vec<AccountAchievement>, crate::client::GameError> {
        self.calls.lock().unwrap().push(format!("get_account_achievements({account})"));
        Ok(Vec::new())
    }
}

// ---------------------------------------------------------------------------------------------
// Simulador multi-personagem (slice 5, Task 4): UM mundo compartilhado — banco de itens da CONTA
// e vários personagens — servido por um único cliente (o `name` de cada chamada escolhe o
// personagem). Aplica o efeito real de mover/coletar/fabricar/depositar/sacar/equipar segundo o
// `Knowledge` do teste e recusa como a API (493 skill, 478 itens, 404 banco sem o item, 497
// inventário cheio). Mercado: nada (economia desligada nos testes que o usam — ouro intocado).
// PERF: tudo sob um Mutex e clones de Character por chamada — dublê de teste.
pub(crate) struct SimWorld {
    pub(crate) chars: std::collections::HashMap<String, Character>,
    pub(crate) bank: Vec<ItemStack>,
    pub(crate) bank_gold: i32,
    // (personagem, chamada) na ordem em que aconteceram.
    pub(crate) calls: Vec<(String, String)>,
    pub(crate) withdraw_errors: std::collections::HashMap<String, u32>,
    // Próximos saques de cada personagem que respondem 478 (outro personagem levou o estoque antes).
    pub(crate) withdraw_478: std::collections::HashMap<String, u32>,
    // Idem, mas com o 404 "Item not found." que a API real devolve quando o código sumiu do banco.
    pub(crate) withdraw_race_404: std::collections::HashMap<String, u32>,
    // GET /characters/{name} por personagem (laço quente = leituras sem ações).
    pub(crate) reads: std::collections::HashMap<String, u32>,
    // Depósitos deste código respondem 462 (banco cheio).
    pub(crate) bank_full_for: Vec<String>,
    // Conquistas (slice 6, Task 4): catálogo e progresso da conta; luta ganha num tile de monstro soma
    // no combat_kill dele, coleta soma no gathering do item coletado (progresso da conta inteira).
    pub(crate) achievements: Vec<Achievement>,
    pub(crate) progress: Vec<AccountAchievement>,
}

pub(crate) struct SimClient {
    pub(crate) world: Mutex<SimWorld>,
    k: &'static crate::world::knowledge::Knowledge,
}

impl SimClient {
    pub(crate) fn new(k: &'static crate::world::knowledge::Knowledge, chars: Vec<Character>, bank: Vec<ItemStack>) -> SimClient {
        SimClient { k, world: Mutex::new(SimWorld {
            chars: chars.into_iter().map(|c| (c.name.clone(), c)).collect(), bank, bank_gold: 0, calls: vec![],
            withdraw_errors: Default::default(), withdraw_478: Default::default(), withdraw_race_404: Default::default(), reads: Default::default(), bank_full_for: Vec::new(),
            achievements: Vec::new(), progress: Vec::new(),
        }) }
    }
    // Os próximos `n` saques de `name` são recusados (404).
    pub(crate) fn refuse_withdraws(&self, name: &str, n: u32) { self.world.lock().unwrap().withdraw_errors.insert(name.into(), n); }
    pub(crate) fn reads_of(&self, name: &str) -> u32 { self.world.lock().unwrap().reads.get(name).copied().unwrap_or(0) }
    pub(crate) fn race_withdraws(&self, name: &str, n: u32) { self.world.lock().unwrap().withdraw_478.insert(name.into(), n); }
    pub(crate) fn race_withdraws_404(&self, name: &str, n: u32) { self.world.lock().unwrap().withdraw_race_404.insert(name.into(), n); }
    pub(crate) fn bank_full_for(&self, code: &str) { self.world.lock().unwrap().bank_full_for.push(code.into()); }
    pub(crate) fn set_inv_max(&self, name: &str, max: i32) { self.world.lock().unwrap().chars.get_mut(name).unwrap().inventory_max_items = max; }
    pub(crate) fn calls_of(&self, name: &str) -> Vec<String> {
        self.world.lock().unwrap().calls.iter().filter(|(n, _)| n == name).map(|(_, c)| c.clone()).collect()
    }
    pub(crate) fn character(&self, name: &str) -> Character { self.world.lock().unwrap().chars[name].clone() }
    pub(crate) fn set_achievements(&self, catalog: Vec<Achievement>, progress: Vec<AccountAchievement>) {
        let mut w = self.world.lock().unwrap();
        w.achievements = catalog;
        w.progress = progress;
    }
    // Progresso somado dos objetivos da conquista `code` (0 se não existe).
    pub(crate) fn achievement_progress(&self, code: &str) -> i32 {
        self.world.lock().unwrap().progress.iter().filter(|p| p.code == code).flat_map(|p| p.objectives.iter()).map(|o| o.progress).sum()
    }
    pub(crate) fn bank_qty(&self, code: &str) -> i32 {
        self.world.lock().unwrap().bank.iter().filter(|b| b.code == code).map(|b| b.quantity).sum()
    }
    fn with_char<R>(&self, name: &str, call: String, f: impl FnOnce(&mut Character, &mut Vec<ItemStack>) -> Result<R, GameError>) -> Result<(R, Character), GameError> {
        let mut w = self.world.lock().unwrap();
        w.calls.push((name.to_string(), call));
        let SimWorld { chars, bank, .. } = &mut *w;
        let c = chars.get_mut(name).expect("SimClient: personagem desconhecido");
        let r = f(c, bank)?;
        Ok((r, c.clone()))
    }
}

// Soma 1 ao progresso dos objetivos (tipo, alvo) da conta; marca completed_at quando tudo fecha.
fn sim_progress(progress: &mut [AccountAchievement], type_: &str, target: &str) {
    for p in progress.iter_mut() {
        for o in p.objectives.iter_mut().filter(|o| o.type_ == type_ && o.target.as_deref() == Some(target)) {
            o.progress = (o.progress + 1).min(o.total);
        }
        if p.completed_at.is_none() && p.objectives.iter().all(|o| o.progress >= o.total) {
            p.completed_at = Some("sim".into());
        }
    }
}

// Cada ação leva 1 s de relógio do tokio (pausado nos testes): os personagens se intercalam.
async fn sim_pause() { tokio::time::sleep(std::time::Duration::from_secs(1)).await; }

fn sim_full(c: &Character, add: i32) -> bool { c.inv_count() as i32 + add > c.inventory_max_items }

impl ActionClient for SimClient {
    async fn get_character(&self, name: &str) -> Result<Character, GameError> {
        // Personagem que não existe: o mesmo 498 da API.
        let mut w = self.world.lock().unwrap();
        *w.reads.entry(name.to_string()).or_default() += 1;
        w.chars.get(name).cloned().ok_or(GameError::CharacterNotFound)
    }
    async fn move_character(&self, name: &str, x: i32, y: i32) -> Result<MoveData, GameError> {
        sim_pause().await;
        let (_, c) = self.with_char(name, format!("move({x},{y})"), |c, _| {
            if (c.x, c.y) == (x, y) { return Err(GameError::AlreadyAtDestination); }
            c.x = x; c.y = y; Ok(())
        })?;
        Ok(MoveData { cooldown: past_cooldown("movement"), character: c, extra: Empty {} })
    }
    async fn gather(&self, name: &str) -> Result<GatherData, GameError> {
        sim_pause().await;
        let k = self.k;
        let (_, c) = self.with_char(name, "gather".into(), |c, _| {
            let res = k.resources().find(|r| k.resource_tiles(&r.code).contains(&(c.x, c.y)))
                .ok_or(GameError::Api { code: 598, message: "sem recurso aqui (sim)".into() })?;
            if sim_full(c, 1) { return Err(GameError::InventoryFull); }
            add_to_inventory(c, &res.drops[0].code, 1);
            Ok(res.drops[0].code.clone())
        }).map(|(item, c)| { sim_progress(&mut self.world.lock().unwrap().progress, "gathering", &item); ((), c) })?;
        Ok(GatherData { cooldown: past_cooldown("gathering"), character: c, extra: SkillPayload { details: SkillInfo { xp: 0, items: vec![] } } })
    }
    async fn rest(&self, name: &str) -> Result<RestData, GameError> {
        sim_pause().await;
        let (_, c) = self.with_char(name, "rest".into(), |c, _| { c.hp = c.max_hp; Ok(()) })?;
        Ok(RestData { cooldown: past_cooldown("rest"), character: c, extra: RestPayload { hp_restored: 0 } })
    }
    async fn deposit_item(&self, name: &str, code: &str, quantity: i32) -> Result<DepositData, GameError> {
        sim_pause().await;
        let k = self.k;
        let full = self.world.lock().unwrap().bank_full_for.iter().any(|c| c == code);
        let (_, c) = self.with_char(name, format!("deposit({code},{quantity})"), |c, bank| {
            if full { return Err(GameError::BankFull { message: "Your bank is full. (sim)".into() }); }
            if k.nearest_bank((c.x, c.y)) != Some((c.x, c.y)) { return Err(GameError::Api { code: 598, message: "fora do banco (sim)".into() }); }
            if c.quantity_of(code) < quantity { return Err(GameError::MissingItems { message: "sim".into() }); }
            take_from_inventory(c, code, quantity);
            match bank.iter_mut().find(|b| b.code == code) {
                Some(b) => b.quantity += quantity,
                None => bank.push(ItemStack { code: code.into(), quantity }),
            }
            Ok(())
        })?;
        Ok(DepositData { cooldown: past_cooldown("deposit"), character: c, extra: Empty {} })
    }
    async fn fight(&self, name: &str) -> Result<FightData, GameError> {
        sim_pause().await;
        // A API também recusa luta com a mochila cheia (497): os drops não caberiam.
        let k = self.k;
        let (mob, c) = self.with_char(name, "fight".into(), |c, _| if sim_full(c, 1) { Err(GameError::InventoryFull) } else {
            Ok(k.monsters().find(|m| k.monster_tiles(&m.code).contains(&(c.x, c.y))).map(|m| m.code.clone()))
        })?;
        if let Some(m) = mob { sim_progress(&mut self.world.lock().unwrap().progress, "combat_kill", &m); }
        Ok(FightData { cooldown: past_cooldown("fight"),
            fight: FightResult { result: "win".into(), turns: 1, opponent: "sim".into(), logs: vec![], characters: vec![] },
            characters: vec![c] })
    }
    async fn craft(&self, name: &str, code: &str, quantity: i32) -> Result<CraftData, GameError> {
        sim_pause().await;
        let k = self.k;
        let (_, c) = self.with_char(name, format!("craft({code},{quantity})"), |c, _| {
            let r = k.recipe(code).ok_or(GameError::Api { code: 404, message: "sem receita (sim)".into() })?;
            if !k.workshop_tiles(&r.skill).contains(&(c.x, c.y)) { return Err(GameError::Api { code: 598, message: "fora do workshop (sim)".into() }); }
            if c.skills().level(&r.skill) < r.level { return Err(GameError::SkillLevelTooLow { message: "sim".into() }); }
            if r.items.iter().any(|i| c.quantity_of(&i.code) < i.quantity * quantity) { return Err(GameError::MissingItems { message: "sim".into() }); }
            for i in &r.items { take_from_inventory(c, &i.code, i.quantity * quantity); }
            add_to_inventory(c, code, r.quantity * quantity);
            Ok(())
        })?;
        Ok(CraftData { cooldown: past_cooldown("crafting"), character: c, extra: SkillPayload { details: SkillInfo { xp: 0, items: vec![] } } })
    }
    async fn withdraw(&self, name: &str, code: &str, quantity: i32) -> Result<WithdrawData, GameError> {
        sim_pause().await;
        let k = self.k;
        {
            let mut w = self.world.lock().unwrap();
            if let Some(n) = w.withdraw_errors.get_mut(name) && *n > 0 {
                *n -= 1;
                w.calls.push((name.to_string(), format!("withdraw({code},{quantity}) RECUSADO")));
                return Err(GameError::Api { code: 404, message: "item não está no banco (sim)".into() });
            }
            if let Some(n) = w.withdraw_478.get_mut(name) && *n > 0 {
                *n -= 1;
                w.calls.push((name.to_string(), format!("withdraw({code},{quantity}) 478")));
                return Err(GameError::MissingItems { message: "Missing required item(s). (sim: outro personagem sacou antes)".into() });
            }
            if let Some(n) = w.withdraw_race_404.get_mut(name) && *n > 0 {
                *n -= 1;
                w.calls.push((name.to_string(), format!("withdraw({code},{quantity}) 404")));
                return Err(GameError::Api { code: 404, message: "Item not found.".into() });
            }
        }
        let (_, c) = self.with_char(name, format!("withdraw({code},{quantity})"), |c, bank| {
            if k.nearest_bank((c.x, c.y)) != Some((c.x, c.y)) { return Err(GameError::Api { code: 598, message: "fora do banco (sim)".into() }); }
            let b = bank.iter_mut().find(|b| b.code == code && b.quantity >= quantity)
                .ok_or(GameError::Api { code: 404, message: "item não está no banco (sim)".into() })?;
            if sim_full(c, quantity) { return Err(GameError::InventoryFull); }
            b.quantity -= quantity;
            add_to_inventory(c, code, quantity);
            Ok(())
        })?;
        self.world.lock().unwrap().bank.retain(|b| b.quantity > 0);
        Ok(WithdrawData { cooldown: past_cooldown("withdraw"), character: c, extra: BankPayload { items: vec![], bank: vec![] } })
    }
    async fn recycle(&self, _name: &str, _code: &str, _quantity: i32) -> Result<RecycleData, GameError> { panic!("sim: recycle") }
    async fn use_item(&self, name: &str, code: &str, quantity: i32) -> Result<UseData, GameError> {
        sim_pause().await;
        let (_, c) = self.with_char(name, format!("use({code},{quantity})"), |c, _| {
            if c.quantity_of(code) < quantity { return Err(GameError::MissingItems { message: "sim".into() }); }
            take_from_inventory(c, code, quantity);
            Ok(())
        })?;
        Ok(UseData { cooldown: past_cooldown("use"), character: c, extra: Empty {} })
    }
    async fn get_bank_items(&self, item_code: &str) -> Result<Vec<ItemStack>, GameError> {
        Ok(self.world.lock().unwrap().bank.iter().filter(|i| item_code.is_empty() || i.code == item_code).cloned().collect())
    }
    async fn equip(&self, name: &str, code: &str, slot: &str, quantity: i32) -> Result<EquipData, GameError> {
        sim_pause().await;
        let (_, c) = self.with_char(name, format!("equip({code},{slot})"), |c, _| {
            if c.quantity_of(code) < quantity { return Err(GameError::MissingItems { message: "sim".into() }); }
            let s = crate::gear::Slot::from_api(slot).ok_or(GameError::Api { code: 491, message: "slot".into() })?;
            let (old, old_qty) = c.set_slot(s, code.to_string(), quantity);
            take_from_inventory(c, code, quantity);
            if !old.is_empty() { add_to_inventory(c, &old, old_qty); }
            Ok(())
        })?;
        Ok(EquipData { cooldown: past_cooldown("equip"), character: c, extra: Empty {} })
    }
    async fn unequip(&self, name: &str, slot: &str, _quantity: i32) -> Result<UnequipData, GameError> {
        sim_pause().await;
        let (_, c) = self.with_char(name, format!("unequip({slot})"), |c, _| {
            let s = crate::gear::Slot::from_api(slot).ok_or(GameError::Api { code: 491, message: "slot".into() })?;
            let (old, old_qty) = c.set_slot(s, String::new(), 0);
            if !old.is_empty() { add_to_inventory(c, &old, old_qty); }
            Ok(())
        })?;
        Ok(UnequipData { cooldown: past_cooldown("unequip"), character: c, extra: Empty {} })
    }
    async fn task_new(&self, _n: &str) -> Result<TaskData, GameError> { panic!("sim: task_new") }
    async fn task_complete(&self, _n: &str) -> Result<TaskCompleteData, GameError> { panic!("sim: task_complete") }
    async fn task_trade(&self, _n: &str, _c: &str, _q: i32) -> Result<TaskTradeData, GameError> { panic!("sim: task_trade") }
    async fn task_cancel(&self, _n: &str) -> Result<TaskCancelData, GameError> { panic!("sim: task_cancel") }
    async fn ge_buy(&self, _n: &str, _i: &str, _q: i32) -> Result<GeTransactionData, GameError> { panic!("sim: ouro intocado (ge_buy)") }
    async fn ge_create_sell_order(&self, _n: &str, _c: &str, _q: i32, _p: i32) -> Result<GeOrderCreatedData, GameError> { panic!("sim: ge_sell") }
    async fn ge_create_buy_order(&self, _n: &str, _c: &str, _q: i32, _p: i32) -> Result<GeOrderCreatedData, GameError> { panic!("sim: ge_buy_order") }
    async fn ge_cancel(&self, _n: &str, _i: &str) -> Result<GeTransactionData, GameError> { panic!("sim: ge_cancel") }
    async fn ge_fill(&self, _n: &str, _i: &str, _q: i32) -> Result<GeTransactionData, GameError> { panic!("sim: ge_fill") }
    async fn npc_buy(&self, _n: &str, _c: &str, _q: i32) -> Result<NpcTransactionData, GameError> { panic!("sim: npc_buy") }
    async fn npc_sell(&self, _n: &str, _c: &str, _q: i32) -> Result<NpcTransactionData, GameError> { panic!("sim: npc_sell") }
    async fn deposit_gold(&self, _n: &str, _q: i32) -> Result<BankGoldData, GameError> { panic!("sim: deposit_gold") }
    async fn withdraw_gold(&self, _n: &str, _q: i32) -> Result<BankGoldData, GameError> { panic!("sim: withdraw_gold") }
    async fn get_my_ge_orders(&self) -> Result<Vec<GeOrder>, GameError> { Ok(vec![]) }
    async fn get_my_ge_history(&self) -> Result<Vec<GeHistoryEntry>, GameError> { Ok(vec![]) }
    async fn get_pending_items(&self) -> Result<Vec<crate::world::models::PendingItem>, GameError> { Ok(vec![]) }
    async fn get_bank_slots_used(&self) -> Result<u32, GameError> { Ok(0) }
    async fn get_bank_details(&self) -> Result<crate::models::BankDetails, GameError> {
        Ok(crate::models::BankDetails { slots: 50, gold: self.world.lock().unwrap().bank_gold, ..Default::default() })
    }
}

impl crate::client::DataClient for SimClient {
    async fn get_resources(&self) -> Result<Vec<crate::world::models::Resource>, GameError> { Ok(Vec::new()) }
    async fn get_maps(&self) -> Result<Vec<crate::world::models::MapTile>, GameError> { Ok(Vec::new()) }
    async fn get_server_version(&self) -> Result<String, GameError> { Ok("sim".into()) }
    async fn get_items(&self) -> Result<Vec<crate::world::models::Item>, GameError> { Ok(Vec::new()) }
    async fn get_monsters(&self) -> Result<Vec<crate::world::models::Monster>, GameError> { Ok(Vec::new()) }
    async fn get_npcs(&self) -> Result<Vec<crate::world::models::Npc>, GameError> { Ok(Vec::new()) }
    async fn get_tasks(&self) -> Result<Vec<crate::world::models::Task>, GameError> { Ok(Vec::new()) }
    async fn get_ge_orders(&self) -> Result<Vec<GeOrder>, GameError> { Ok(Vec::new()) }
    async fn get_ge_history(&self, _code: &str) -> Result<Vec<GeHistoryEntry>, GameError> { Ok(Vec::new()) }
    async fn get_npc_items(&self) -> Result<Vec<NpcItem>, GameError> { Ok(Vec::new()) }
    async fn get_active_events(&self) -> Result<Vec<crate::world::models::ActiveEvent>, GameError> { Ok(Vec::new()) }
    async fn get_achievements(&self) -> Result<Vec<Achievement>, GameError> { Ok(self.world.lock().unwrap().achievements.clone()) }
    async fn get_account_achievements(&self, _account: &str) -> Result<Vec<AccountAchievement>, GameError> { Ok(self.world.lock().unwrap().progress.clone()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_queued_move_and_records_the_call() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(1, 0)));

        let data = mock.move_character("hero", 1, 0).await.unwrap();

        assert_eq!(data.character.x, 1);
        assert_eq!(mock.calls(), vec!["move_character(1,0)".to_string()]);
    }

    // ---- Mercado (slice 4) ----

    use crate::models::InventorySlot;
    use crate::world::models::{GeOrder, NpcItem, GeHistoryEntry};

    fn order(id: &str, type_: &str, account: &str, code: &str, quantity: i32, price: i32) -> GeOrder {
        GeOrder { id: id.into(), type_: type_.into(), account: Some(account.into()), code: code.into(),
                  quantity, price, created_at: "t".into() }
    }

    fn rich_hero(gold: i32, inv: &[(&str, i32)]) -> Character {
        let mut c = character_at(5, 1);
        c.gold = gold;
        c.inventory = inv.iter().enumerate()
            .map(|(i, (code, q))| InventorySlot { slot: i as i32, code: code.to_string(), quantity: *q })
            .collect();
        c
    }

    #[tokio::test]
    async fn mock_ge_buy_takes_gold_and_adds_items_from_book() {
        let mock = MockGameClient::new(rich_hero(1000, &[]));
        mock.set_ge_book(vec![order("o1", "sell", "other", "copper_bar", 10, 80)]);

        let d = mock.ge_buy("hero", "o1", 3).await.unwrap();

        assert_eq!(d.extra.order.total_price, 240);
        assert_eq!(d.character.gold, 760);
        assert_eq!(d.character.quantity_of("copper_bar"), 3);
        assert_eq!(mock.calls(), vec!["ge_buy(hero,o1,3)".to_string()]);
        // Ordem desconhecida → 404 (como a API: "Order not found").
        assert!(matches!(mock.ge_buy("hero", "nope", 1).await, Err(GameError::Api { code: 404, .. })));
    }

    #[tokio::test]
    async fn mock_ge_buy_without_gold_is_refused() {
        let mock = MockGameClient::new(rich_hero(10, &[]));
        mock.set_ge_book(vec![order("o1", "sell", "other", "copper_bar", 10, 80)]);
        assert!(matches!(mock.ge_buy("hero", "o1", 1).await, Err(GameError::InsufficientGold { .. })));
    }

    #[tokio::test]
    async fn mock_ge_sell_order_lists_own_order_and_cancel_returns_items() {
        let mock = MockGameClient::new(rich_hero(0, &[("copper_bar", 5)]));

        let d = mock.ge_create_sell_order("hero", "copper_bar", 5, 80).await.unwrap();
        assert_eq!(d.character.quantity_of("copper_bar"), 0, "item sai do inventário na criação");
        let mine = mock.get_my_ge_orders().await.unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].id, d.extra.order.id);

        let c = mock.ge_cancel("hero", &d.extra.order.id).await.unwrap();
        assert_eq!(c.character.quantity_of("copper_bar"), 5, "cancelar devolve os itens");
        assert!(mock.get_my_ge_orders().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn mock_npc_sell_removes_items_and_adds_gold() {
        let mock = MockGameClient::new(rich_hero(0, &[("feather", 7)]));
        mock.set_npc_items(vec![NpcItem { code: "feather".into(), npc: "merchant".into(), currency: "gold".into(),
                                          buy_price: None, sell_price: Some(2) }]);

        let d = mock.npc_sell("hero", "feather", 7).await.unwrap();

        assert_eq!(d.extra.transaction.total_price, 14);
        assert_eq!(d.character.gold, 14);
        assert_eq!(d.character.quantity_of("feather"), 0);
        assert_eq!(mock.calls(), vec!["npc_sell(hero,feather,7)".to_string()]);
    }

    #[tokio::test]
    async fn mock_npc_buy_unknown_or_null_price_is_refused() {
        let mock = MockGameClient::new(rich_hero(100, &[]));
        mock.set_npc_items(vec![NpcItem { code: "feather".into(), npc: "merchant".into(), currency: "gold".into(),
                                          buy_price: None, sell_price: Some(2) }]);
        // buy_price null = o NPC não vende → 441 como na API.
        assert!(matches!(mock.npc_buy("hero", "feather", 1).await, Err(GameError::NpcItemUnavailable { .. })));
        assert!(matches!(mock.npc_buy("hero", "apple", 1).await, Err(GameError::NpcItemUnavailable { .. })));
    }

    #[tokio::test]
    async fn mock_gold_deposit_and_withdraw_move_gold_between_character_and_bank() {
        let mock = MockGameClient::new(rich_hero(500, &[]));
        let d = mock.deposit_gold("hero", 300).await.unwrap();
        assert_eq!((d.character.gold, d.extra.bank.quantity), (200, 300));
        let w = mock.withdraw_gold("hero", 100).await.unwrap();
        assert_eq!((w.character.gold, w.extra.bank.quantity), (300, 200));
        assert!(matches!(mock.withdraw_gold("hero", 999).await, Err(GameError::InsufficientBankGold { .. })));
        assert!(matches!(mock.deposit_gold("hero", 999).await, Err(GameError::InsufficientGold { .. })));
    }

    #[tokio::test]
    async fn mock_market_errors_can_be_queued() {
        let mock = MockGameClient::new(rich_hero(0, &[("feather", 1)]));
        mock.push_npc_sell(Err(GameError::NotOnTile { message: "NPC not found on this map.".into() }));
        assert!(matches!(mock.npc_sell("hero", "feather", 1).await, Err(GameError::NotOnTile { .. })));
    }

    #[tokio::test]
    async fn mock_market_queues_and_state_setters_take_effect() {
        // Filas têm prioridade sobre a simulação; setters de estado alimentam a simulação.
        let mock = MockGameClient::new(rich_hero(0, &[]));
        let refused = || GameError::NotOnTile { message: "Grand Exchange not found on this map.".into() };
        mock.push_ge_buy(Err(refused()));
        mock.push_ge_sell_order(Err(refused()));
        mock.push_ge_cancel(Err(refused()));
        mock.push_npc_buy(Err(refused()));
        assert!(matches!(mock.ge_buy("hero", "o1", 1).await, Err(GameError::NotOnTile { .. })));
        assert!(matches!(mock.ge_create_sell_order("hero", "x", 1, 1).await, Err(GameError::NotOnTile { .. })));
        assert!(matches!(mock.ge_cancel("hero", "o1").await, Err(GameError::NotOnTile { .. })));
        assert!(matches!(mock.npc_buy("hero", "x", 1).await, Err(GameError::NotOnTile { .. })));

        mock.set_my_ge_orders(vec![order("mine", "buy", "me", "ash_plank", 4, 10)]);
        assert_eq!(mock.get_my_ge_orders().await.unwrap().len(), 1);
        // Cancelar uma ordem de COMPRA devolve o ouro retido.
        assert_eq!(mock.ge_cancel("hero", "mine").await.unwrap().character.gold, 40);
        mock.set_bank_gold(70);
        assert_eq!(mock.withdraw_gold("hero", 70).await.unwrap().character.gold, 110);
    }

    #[tokio::test]
    async fn mock_data_client_serves_market_data() {
        use crate::client::DataClient;
        let data = MockDataClient::new();
        data.set_ge_orders(vec![order("o1", "sell", "other", "copper_bar", 1, 80)]);
        data.set_npc_items(vec![NpcItem { code: "apple".into(), npc: "m".into(), currency: "gold".into(),
                                          buy_price: Some(10), sell_price: None }]);
        data.set_ge_history("copper_bar", vec![GeHistoryEntry { order_id: "h".into(), seller: "s".into(), buyer: "b".into(),
            code: "copper_bar".into(), quantity: 1, price: 70, sold_at: "t".into() }]);

        assert_eq!(data.get_ge_orders().await.unwrap().len(), 1);
        assert_eq!(data.get_npc_items().await.unwrap()[0].buy_price, Some(10));
        assert_eq!(data.get_ge_history("copper_bar").await.unwrap()[0].price, 70);
        assert!(data.get_ge_history("unknown").await.unwrap().is_empty());
        assert_eq!(data.calls(), vec!["get_ge_orders", "get_npc_items", "get_ge_history(copper_bar)", "get_ge_history(unknown)"]);
    }

    #[tokio::test]
    async fn get_bank_items_filters_by_code_and_records_call() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.set_bank_items(vec![
            ItemStack { code: "copper".to_string(), quantity: 50 },
            ItemStack { code: "ash_wood".to_string(), quantity: 10 },
        ]);

        let items = mock.get_bank_items("copper").await.unwrap();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].code, "copper");
        assert_eq!(items[0].quantity, 50);
        assert_eq!(mock.calls(), vec!["get_bank_items(copper)".to_string()]);
    }
}

