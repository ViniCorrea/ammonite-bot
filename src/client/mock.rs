use std::collections::VecDeque;
use std::sync::Mutex;

use crate::client::{ActionClient, GameError};
use crate::models::{
    Character, Cooldown, Empty, GatherData, MoveData, RestData, RestPayload, DepositData,
    FightData, FightResult, CraftData, WithdrawData, RecycleData, TaskData, TaskCompleteData, TaskInfo, TaskPayload, EquipData, TaskTradeData, TaskCancelData, UnequipData,
    SkillPayload, SkillInfo, BankPayload, RecyclePayload, RecyclingItems, ItemStack,
};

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
    bank_items: Mutex<Vec<ItemStack>>,
    calls: Mutex<Vec<String>>,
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
            bank_items: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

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
        let r = self
            .moves
            .lock()
            .unwrap()
            .pop_front()
            .expect("MockGameClient: nenhuma resposta de move enfileirada");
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
        // Fila opcional: se um teste enfileirou uma resposta, usa-a; senão, o fallback
        // fixo determinístico (win contra "dummy") que os testes de largura de API usam.
        if let Some(r) = self.fights.lock().unwrap().pop_front() {
            return r;
        }
        Ok(FightData {
            cooldown: past_cooldown("fight"),
            fight: FightResult { result: "win".into(), turns: 1, opponent: "dummy".into(), logs: vec![], characters: vec![] },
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
        Ok(RecycleData {
            cooldown: past_cooldown("recycling"),
            character: self.character.lock().unwrap().clone(),
            extra: RecyclePayload { details: RecyclingItems { items: vec![], enhanced: false, gold: 0 } },
        })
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
