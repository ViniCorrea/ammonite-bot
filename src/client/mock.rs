use std::collections::VecDeque;
use std::sync::Mutex;

use crate::client::{ActionClient, GameError};
use crate::models::{Character, Cooldown, GatherData, MoveData};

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
    calls: Mutex<Vec<String>>,
}

impl MockGameClient {
    pub(crate) fn new(character: Character) -> Self {
        MockGameClient {
            character: Mutex::new(character),
            moves: Mutex::new(VecDeque::new()),
            gathers: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn push_move(&self, r: Result<MoveData, GameError>) {
        self.moves.lock().unwrap().push_back(r);
    }

    pub(crate) fn push_gather(&self, r: Result<GatherData, GameError>) {
        self.gathers.lock().unwrap().push_back(r);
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
}

// ---- Helpers de construção (fábricas de dados de teste) ----

pub(crate) fn character_at(x: i32, y: i32) -> Character {
    Character { name: "hero".to_string(), level: 1, hp: 100, max_hp: 100, x, y }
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
    MoveData { cooldown: past_cooldown("movement"), character: character_at(x, y) }
}

pub(crate) fn gather_ok() -> GatherData {
    GatherData { cooldown: past_cooldown("gathering"), character: character_at(0, 0) }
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
}
