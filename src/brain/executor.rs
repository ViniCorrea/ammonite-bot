use crate::brain::step::Step;
use crate::client::{GameClient, GameError};
use crate::game;
use crate::models::Character;

// Traduz UM Step no chamado real correspondente. Reusa game::move_to/gather, que
// já fazem a chamada HTTP E esperam o cooldown (game::wait_for_cooldown) — logo o
// Executor "espera" transitivamente, satisfazendo o §3 do design sem duplicar a
// lógica de cooldown.
//
// PERF: `match` sobre enum vira um salto por discriminante (jump table) — O(1),
// sem alocação. É o mesmo custo de um switch em C#/C. Nada a otimizar aqui.
pub(crate) async fn execute_step<C: GameClient>(
    client: &C,
    name: &str,
    step: &Step,
) -> Result<Character, GameError> {
    match step {
        Step::Move { x, y } => game::move_to(client, name, *x, *y).await,
        Step::Gather => game::gather(client, name).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::step::Step;
    use crate::client::{character_at, gather_ok, move_ok, MockGameClient};

    #[tokio::test]
    async fn move_step_calls_move_and_returns_updated_character() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(3, -2)));

        let c = execute_step(&mock, "hero", &Step::Move { x: 3, y: -2 }).await.unwrap();

        assert_eq!((c.x, c.y), (3, -2));
        assert_eq!(mock.calls(), vec!["move_character(3,-2)".to_string()]);
    }

    #[tokio::test]
    async fn gather_step_calls_gather() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_gather(Ok(gather_ok()));

        execute_step(&mock, "hero", &Step::Gather).await.unwrap();

        assert_eq!(mock.calls(), vec!["gather()".to_string()]);
    }
}
