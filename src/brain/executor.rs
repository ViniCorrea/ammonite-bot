use crate::brain::step::Step;
use crate::client::{ActionClient, GameError};
use crate::game;
use crate::models::{Character, ItemStack};

// Traduz UM Step no chamado real correspondente. Reusa game::move_to/gather, que
// já fazem a chamada HTTP E esperam o cooldown (game::wait_for_cooldown) — logo o
// Executor "espera" transitivamente, satisfazendo o §3 do design sem duplicar a
// lógica de cooldown.
//
// PERF: `match` sobre enum vira um salto por discriminante (jump table) — O(1),
// sem alocação. É o mesmo custo de um switch em C#/C. Nada a otimizar aqui.
#[cfg_attr(not(test), allow(dead_code))] // só testes usam o wrapper; o live_loop usa a versão *_outcome
pub(crate) async fn execute_step<C: ActionClient>(
    client: &C,
    name: &str,
    step: &Step,
) -> Result<Character, GameError> {
    execute_step_outcome(client, name, step).await.map(|o| o.character)
}

// Resultado de um passo: o personagem atualizado + (só para Step::Fight) se a luta foi
// vencida. Derrota não é erro; a L1/live_loop usa `fight_won` para aprender com ela.
pub(crate) struct StepOutcome {
    pub character: Character,
    pub fight_won: Option<bool>,
    // Só Step::Fight: o relato da luta (para conferir os efeitos de combate).
    pub fight: Option<crate::models::FightResult>,
    // Só passos de mercado: o que a API disse que aconteceu (contabilidade de gasto, ordens
    // próprias, log). None nos demais passos.
    pub trade: Option<Trade>,
    // Só Step::WithdrawGold: o saldo de ouro do BANCO depois da ação (resposta `bank.quantity`).
    pub bank_gold: Option<i32>,
    // Só Deposit/DepositExcept: códigos que o banco recusou por estar cheio (462) — pulados.
    pub bank_full: Vec<String>,
    // Houve ação com cooldown no servidor? false: varredura de depósito vazia, Move já no destino
    // (490). O live_loop não deixa um tick sem ação girar sem pausa.
    pub acted: bool,
    // O que a resposta disse que este personagem ganhou (para o histórico; não decide nada).
    pub gain: Gain,
}

// XP, ouro e itens de luta, coleta, craft e reciclagem; vazio nos demais passos.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Gain {
    pub xp: Option<i32>,
    pub gold: Option<i32>,
    pub items: Vec<ItemStack>,
}

// A parte deste personagem no relato da luta (solo: a única).
// PERF: clona os drops porque o `FightResult` segue inteiro no `StepOutcome`; é 1 Vec curto por luta.
fn fight_gain(fight: &crate::models::FightResult, name: &str) -> Gain {
    let mine = match fight.characters.as_slice() {
        [only] => Some(only),
        many => many.iter().find(|c| c.character_name.eq_ignore_ascii_case(name)),
    };
    mine.map_or_else(Gain::default, |c| Gain { xp: Some(c.xp), gold: Some(c.gold), items: c.drops.clone() })
}

fn gained(character: Character, gain: Gain) -> StepOutcome {
    StepOutcome { gain, ..StepOutcome::from(character) }
}

// Resumo de uma transação de mercado, tirado da RESPOSTA da API (não do plano): é o valor real
// cobrado/recebido. `order_id`: a ordem comprada/cancelada, ou a criada (GeCreateSell); None no NPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Trade {
    pub code: String,
    pub quantity: i32,
    pub total_price: i32,
    pub order_id: Option<String>,
}

impl From<Character> for StepOutcome {
    fn from(character: Character) -> Self { StepOutcome { character, fight_won: None, fight: None, trade: None, bank_gold: None, bank_full: Vec::new(), acted: true, gain: Gain::default() } }
}

pub(crate) async fn execute_step_outcome<C: ActionClient>(
    client: &C,
    name: &str,
    step: &Step,
) -> Result<StepOutcome, GameError> {
    let character = match step {
        Step::Move { x, y } => game::move_to(client, name, *x, *y).await,
        // PERF: os itens são movidos da resposta, sem clone (vale para craft e reciclagem).
        Step::Gather => {
            let d = game::gather(client, name).await?;
            let details = d.extra.details;
            return Ok(gained(d.character, Gain { xp: Some(details.xp), gold: None, items: details.items }));
        }
        Step::Rest => game::rest(client, name).await,
        Step::Deposit | Step::DepositExcept { .. } => {
            let keep: &[(String, i32)] = match step { Step::DepositExcept { keep } => keep, _ => &[] };
            let (character, bank_full, deposited) = game::deposit_keeping_report(client, name, keep).await?;
            return Ok(StepOutcome { character, fight_won: None, fight: None, trade: None, bank_gold: None, bank_full, acted: deposited > 0, gain: Gain::default() });
        }
        Step::Fight => {
            // game::fight espera o cooldown e devolve FightData (multi-personagem).
            // Extraímos o Character deste bot por nome (robusto a party; solo → 1 elem).
            // Derrota (result=="loss") NÃO é erro: volta um Character vivo com HP baixo,
            // e a L1 no próximo tick vê o HP e descansa.
            let data = game::fight(client, name).await?;
            let won = data.fight.result == "win";
            let character = data.characters.into_iter().find(|c| c.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| GameError::CharacterMissingFromFight { name: name.to_string() })?;
            let gain = fight_gain(&data.fight, name);
            return Ok(StepOutcome { character, fight_won: Some(won), fight: Some(data.fight), trade: None, bank_gold: None, bank_full: Vec::new(), acted: true, gain });
        }
        // Mercado: devolve o personagem E a transação (PERF: move os campos da resposta, sem clone).
        Step::GeBuy { id, quantity } => {
            let d = game::ge_buy(client, name, id, *quantity).await?;
            let o = d.extra.order;
            return Ok(market_outcome(d.character, o.code, o.quantity, o.total_price, Some(o.id)));
        }
        Step::GeCancel { id } => {
            let d = game::ge_cancel(client, name, id).await?;
            let o = d.extra.order;
            return Ok(market_outcome(d.character, o.code, o.quantity, o.total_price, Some(o.id)));
        }
        Step::GeCreateSell { code, quantity, price } => {
            let d = game::ge_create_sell_order(client, name, code, *quantity, *price).await?;
            let o = d.extra.order;
            return Ok(market_outcome(d.character, o.code, o.quantity, o.total_price, Some(o.id)));
        }
        Step::NpcBuy { code, quantity } => {
            let d = game::npc_buy(client, name, code, *quantity).await?;
            let t = d.extra.transaction;
            return Ok(market_outcome(d.character, t.code, t.quantity, t.total_price, None));
        }
        Step::WithdrawGold { quantity } => {
            let d = game::withdraw_gold(client, name, *quantity).await?;
            return Ok(StepOutcome { character: d.character, fight_won: None, fight: None, trade: None, bank_gold: Some(d.extra.bank.quantity), bank_full: Vec::new(), acted: true, gain: Gain::default() });
        }
        Step::NpcSell { code, quantity } => {
            let d = game::npc_sell(client, name, code, *quantity).await?;
            let t = d.extra.transaction;
            return Ok(market_outcome(d.character, t.code, t.quantity, t.total_price, None));
        }
        Step::Craft { code } => {
            let d = game::craft(client, name, code, 1).await?;
            let details = d.extra.details;
            return Ok(gained(d.character, Gain { xp: Some(details.xp), gold: None, items: details.items }));
        }
        Step::Withdraw { items } => game::withdraw_many(client, name, items).await,
        Step::Equip { code, slot, quantity } => game::equip(client, name, code, slot, *quantity).await,
        Step::Unequip { slot, quantity } => game::unequip(client, name, slot, *quantity).await,
        Step::AcceptTask => game::task_new(client, name).await,
        Step::CompleteTask => game::task_complete(client, name).await,
        Step::TradeTask { code, quantity } => game::task_trade(client, name, code, *quantity).await,
        Step::CancelTask => game::task_cancel(client, name).await,
        Step::Use { code, quantity } => game::use_item(client, name, code, *quantity).await.map(|d| d.character),
        Step::Recycle { code, quantity } => {
            let d = game::recycle(client, name, code, *quantity).await?;
            let details = d.extra.details;
            return Ok(gained(d.character, Gain { xp: None, gold: Some(details.gold), items: details.items }));
        }
    }?;
    Ok(character.into())
}

fn market_outcome(character: Character, code: String, quantity: i32, total_price: i32, order_id: Option<String>) -> StepOutcome {
    StepOutcome { character, fight_won: None, fight: None, trade: Some(Trade { code, quantity, total_price, order_id }), bank_gold: None, bank_full: Vec::new(), acted: true, gain: Gain::default() }
}

// Quantas vezes retentamos um erro transitório antes de desistir, e quanto
// esperamos entre tentativas. Constantes = fáceis de achar e ajustar.
const MAX_RETRIES: u32 = 5;
const BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);

// Erros "transitórios" são os que provavelmente somem se tentarmos de novo:
// rede instável, cooldown (499 — clock skew/corrida), rate limit (RateLimited).
// Tudo o mais é "fatal" para a L0 (que é burra e não sabe se recuperar): borbulha.
//
// COMPOSIÇÃO das duas camadas de retry (ver ADR-0018): a camada de transporte HTTP
// (send_with_retry) já absorve rajadas CURTAS de 429 com 3 tentativas rápidas
// (Retry-After, senão 200/400ms). Se o rate limit PERSISTIR além disso, o 429 vira
// GameError::RateLimited e chega aqui — então a L0 dá uma SEGUNDA rodada, mais lenta
// (MAX_RETRIES × BACKOFF de 2s), como escalada para limite sustentado. Casamos
// `RateLimited`, NÃO `Api { code: 429 }`: map_error_code (client/error.rs) sempre
// mapeia HTTP 429 → RateLimited, então um braço `Api { code: 429 }` aqui seria
// código morto (era o bug de composição que o ADR-0018 anotou como seam a fechar).
//
// PERF: `matches!` vira um teste de discriminante + comparação de i32 — custo
// desprezível. Não há alocação.
fn is_transient(err: &GameError) -> bool {
    matches!(
        err,
        GameError::Network(_) | GameError::OnCooldown { .. } | GameError::RateLimited { .. }
    )
}

// Pode retentar ESTE passo depois DESTE erro? Passos de mercado (compra, venda, cancelamento)
// NÃO são idempotentes: um erro de REDE pode chegar depois de o servidor ter executado (a resposta
// se perdeu) — retentar compraria/venderia de novo (visto na review: 2× abaixo da reserva). Para
// eles só vale retentar o que o servidor rejeitou ANTES de processar: rate limit (429, também já
// retentado na camada HTTP) e cooldown (499). Os demais passos seguem is_transient.
// Usar/reciclar (slice 6) entram na mesma regra: consomem itens, repetir consumiria 2×.
pub(crate) fn retryable(step: &Step, err: &GameError) -> bool {
    let market = matches!(step, Step::GeBuy { .. } | Step::NpcBuy { .. } | Step::GeCreateSell { .. }
        | Step::NpcSell { .. } | Step::GeCancel { .. } | Step::WithdrawGold { .. }
        | Step::Use { .. } | Step::Recycle { .. });
    if market {
        matches!(err, GameError::RateLimited { .. } | GameError::OnCooldown { .. })
    } else {
        is_transient(err)
    }
}

// Executa um passo com resiliência. Laço de retry com backoff limitado.
pub(crate) async fn execute_step_resilient<C: ActionClient>(
    client: &C,
    name: &str,
    step: &Step,
) -> Result<Character, GameError> {
    execute_step_resilient_outcome(client, name, step).await.map(|o| o.character)
}

// Igual a `execute_step_resilient`, mas devolve também o resultado da luta (ver StepOutcome).
pub(crate) async fn execute_step_resilient_outcome<C: ActionClient>(
    client: &C,
    name: &str,
    step: &Step,
) -> Result<StepOutcome, GameError> {
    let mut attempts: u32 = 0;
    loop {
        match execute_step_outcome(client, name, step).await {
            Ok(outcome) => return Ok(outcome),

            // Já estou no destino (490): para um Move isso é sucesso, não erro.
            // O move não devolveu personagem, então releio o estado atual.
            Err(GameError::AlreadyAtDestination) if matches!(step, Step::Move { .. }) => {
                return client.get_character(name).await.map(|c| StepOutcome { acted: false, ..StepOutcome::from(c) });
            }

            // Transitório e ainda dentro do orçamento de tentativas: espera e retenta.
            Err(ref e) if retryable(step, e) && attempts < MAX_RETRIES => {
                attempts += 1;
                // PERF: tokio::time::sleep NÃO ocupa CPU — registra um timer e
                // devolve a thread ao runtime (é I/O-bound puro). Zero busy-wait.
                tokio::time::sleep(BACKOFF).await;
            }

            // Fatal, ou esgotou as tentativas: borbulha.
            Err(e) => return Err(e),
        }
    }
}

// Roda o plano UMA vez, passo a passo, resiliente. Começa relendo as crenças
// (get_character) — na L0 o valor é só logar/retornar o estado; nas camadas
// seguintes essa leitura alimenta as decisões.
pub async fn run_plan<C: ActionClient>(
    client: &C,
    name: &str,
    plan: &[Step],
) -> Result<Character, GameError> {
    let mut last = client.get_character(name).await?;
    // PERF: iterar &[Step] por referência não copia os Steps (empresta). Cada
    // execute_step_resilient recebe &Step. Nada é clonado no loop.
    for step in plan {
        last = execute_step_resilient(client, name, step).await?;
    }
    Ok(last)
}

// Repete o plano `cycles` vezes (útil para demo/teste controlado).
pub async fn run_cycles<C: ActionClient>(
    client: &C,
    name: &str,
    plan: &[Step],
    cycles: usize,
) -> Result<Character, GameError> {
    // Cada run_plan já relê as crenças (get_character) no seu início. Se
    // fizéssemos uma leitura ANTES do laço, ela seria um round-trip jogado fora
    // sempre que cycles >= 1 (o valor seria sobrescrito logo na 1ª volta). Como
    // o cooldown já nos deixa I/O-bound, gastar uma chamada HTTP à toa é
    // justamente o custo que importa evitar. Então só lemos no caso degenerado
    // cycles == 0 (não há plano a rodar → devolvemos o estado atual).
    //
    // PERF: `Option<Character>` evita a leitura extra E qualquer clone — o
    // Character é MOVIDO para dentro do Some a cada volta (sem cópia); a rede só
    // é tocada por run_plan. O laço em si é O(cycles), sem alocação. Em C# seria
    // um `Character?`; em Python/JS, começar em `None`/`null` e reatribuir.
    let mut last: Option<Character> = None;
    for _ in 0..cycles {
        last = Some(run_plan(client, name, plan).await?);
    }
    match last {
        Some(character) => Ok(character),
        None => client.get_character(name).await,
    }
}

// Move ao `tile` UMA vez e então SÓ coleta — `Some(n)` vezes, ou pra sempre se
// `None`. É a forma eficiente do "auto".
//
// POR QUÊ (a otimização): repetir o plano [Move, Gather] a cada ciclo (run_cycles)
// desperdiça ~3 round-trips por gather — o run_plan relê crenças (get_character) no
// início de CADA ciclo, e o Move re-tenta ir pro tile onde já estamos → o servidor
// responde 490 (AlreadyAtDestination) → o executor faz mais uma releitura. A ~0,7s
// por round-trip, isso somava os ~2-4s de espera a mais. Aqui o
// move acontece UMA vez; o laço só tem o gather + o cooldown.
pub async fn run_gather_loop<C: ActionClient>(
    client: &C,
    name: &str,
    tile: (i32, i32),
    count: Option<usize>,
) -> Result<Character, GameError> {
    let mut last = execute_step_resilient(client, name, &Step::Move { x: tile.0, y: tile.1 }).await?;
    match count {
        Some(n) => {
            for _ in 0..n {
                last = execute_step_resilient(client, name, &Step::Gather).await?;
            }
            Ok(last)
        }
        None => loop {
            // Sem `last =` aqui: o loop diverge (tipo `!`, nunca faz break), então o
            // valor guardado seria uma escrita morta — o compilador avisa
            // (unused_assignments). No braço Some, `last` É lido no `Ok(last)`; aqui não.
            execute_step_resilient(client, name, &Step::Gather).await?;
        },
    }
    
}

// Tile de recurso do "auto" demo (L0). Na L2 o GOAP DERIVA o tile a partir do
// Knowledge (plan_gather escolhe o mais perto); aqui é fixo no código.
//
// NOTE: as coordenadas são um exemplo — ajuste para um tile de recurso real do
// seu mapa (ex.: um nó de cobre/freixo próximo ao spawn do seu personagem).
// PERF: `const` de tupla de i32 — vive no binário, zero custo em runtime.
pub const DEMO_GATHER_TILE: (i32, i32) = (2, 0);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::step::Step;
    use crate::client::{character_at, deposit_ok, gather_ok, move_ok, rest_ok, MockGameClient};

    fn character_with_inv(slots: &[(&str, i32)]) -> crate::models::Character {
        crate::models::Character {
            name: "hero".to_string(), level: 1, hp: 100, max_hp: 100, x: 0, y: 0,
            inventory: slots.iter().enumerate().map(|(i, (code, qty))| crate::models::InventorySlot {
                slot: i as i32, code: code.to_string(), quantity: *qty,
            }).collect(),
            inventory_max_items: 100,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            ..Default::default() // task*: sem task ativa
        }
    }

    #[tokio::test]
    async fn accept_task_step_sets_task_and_complete_clears_it() {
        let mock = MockGameClient::new(character_at(1, 2));
        let c = execute_step(&mock, "hero", &Step::AcceptTask).await.unwrap();
        assert_eq!(c.active_task().unwrap().code, "chicken");
        let c = execute_step(&mock, "hero", &Step::CompleteTask).await.unwrap();
        assert!(c.active_task().is_none());
        assert_eq!(mock.calls(), vec!["task_new(hero)".to_string(), "task_complete(hero)".to_string()]);
    }

    #[tokio::test]
    async fn trade_step_moves_items_into_task_progress_and_cancel_spends_a_coin() {
        let mut c = character_with_inv(&[("copper_bar", 10), ("tasks_coin", 1)]);
        c.task = "copper_bar".into(); c.task_type = "items".into(); c.task_total = 30;
        let mock = MockGameClient::new(c);
        let after = execute_step(&mock, "hero", &Step::TradeTask { code: "copper_bar".into(), quantity: 10 }).await.unwrap();
        assert_eq!((after.task_progress, after.quantity_of("copper_bar")), (10, 0));
        let after = execute_step(&mock, "hero", &Step::CancelTask).await.unwrap();
        assert!(after.active_task().is_none());
        assert_eq!(after.quantity_of("tasks_coin"), 0);
    }

    #[tokio::test]
    async fn equip_step_updates_weapon_slot() {
        let mock = MockGameClient::new(character_at(0, 0));
        let step = Step::Equip { code: "copper_dagger".into(), slot: "weapon".into(), quantity: 1 };
        let c = execute_step(&mock, "hero", &step).await.unwrap();
        assert_eq!(c.weapon_slot, "copper_dagger");
        assert_eq!(mock.calls(), vec!["equip(hero,copper_dagger,weapon,1)".to_string()]);
    }

    #[tokio::test]
    async fn executor_step_equip_utility_propaga_quantity() {
        let mock = MockGameClient::new(character_at(0, 0));
        let step = Step::Equip { code: "small_health_potion".into(), slot: "utility1".into(), quantity: 5 };
        execute_step(&mock, "hero", &step).await.unwrap();
        assert_eq!(mock.calls(), vec!["equip(hero,small_health_potion,utility1,5)".to_string()]);
    }

    #[tokio::test]
    async fn executor_step_unequip_chama_client() {
        let mut ch = character_at(0, 0);
        ch.weapon_slot = "copper_dagger".into();
        let mock = MockGameClient::new(ch);
        let step = Step::Unequip { slot: "weapon".into(), quantity: 1 };
        let c = execute_step(&mock, "hero", &step).await.unwrap();
        assert_eq!(c.weapon_slot, "");
        assert_eq!(mock.calls(), vec!["unequip(hero,weapon,1)".to_string()]);
    }

    #[tokio::test]
    async fn rest_step_calls_rest() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_rest(Ok(rest_ok()));

        execute_step(&mock, "hero", &Step::Rest).await.unwrap();

        assert_eq!(mock.calls(), vec!["rest()".to_string()]);
    }

    #[tokio::test]
    async fn deposit_step_sweeps_every_non_empty_slot() {
        // Mock returns this character (2 non-empty slots + 1 empty) on get_character,
        // then accepts 2 deposits. Expect: 1 read + 2 deposit calls (empty slot skipped).
        let mock = MockGameClient::new(character_with_inv(&[("copper_ore", 12), ("", 0), ("ash_wood", 8)]));
        mock.push_deposit(Ok(deposit_ok()));
        mock.push_deposit(Ok(deposit_ok()));

        execute_step(&mock, "hero", &Step::Deposit).await.unwrap();

        assert_eq!(
            mock.calls(),
            vec![
                "get_character(hero)".to_string(),
                "deposit_item(copper_ore,12)".to_string(),
                "deposit_item(ash_wood,8)".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn deposit_except_step_keeps_chain_items() {
        let mock = MockGameClient::new(character_with_inv(&[("copper_ore", 12), ("ash_wood", 8)]));
        mock.push_deposit(Ok(deposit_ok()));

        let step = Step::DepositExcept { keep: vec![("copper_ore".to_string(), 12)] };
        execute_step(&mock, "hero", &step).await.unwrap();

        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string(), "deposit_item(ash_wood,8)".to_string()]);
    }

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

    #[tokio::test(start_paused = true)]
    async fn retries_transient_error_then_succeeds() {
        // start_paused: o tokio usa relógio VIRTUAL. O sleep do backoff é
        // auto-avançado (quando não há mais nada pronto), então o teste é
        // instantâneo mesmo com BACKOFF de 2s. (Equivale a fake timers do
        // Jest/sinon em JS, ou freezegun em Python.)
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_gather(Err(GameError::OnCooldown { message: "cd".to_string() }));
        mock.push_gather(Ok(gather_ok()));

        execute_step_resilient(&mock, "hero", &Step::Gather).await.unwrap();

        assert_eq!(mock.calls().len(), 2); // 1 falha + 1 sucesso
    }

    #[tokio::test(start_paused = true)]
    async fn retries_rate_limited_then_succeeds() {
        // RateLimited é o 429 que SOBREVIVEU ao retry da camada de transporte HTTP
        // (send_with_retry, 3 tentativas rápidas). A L0 lhe dá uma SEGUNDA rodada de
        // retry — prova de que as duas camadas COMPÕEM (ADR-0018, seam fechado).
        // Antes desta mudança, RateLimited era fatal e este Step abortaria na 1ª falha.
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_gather(Err(GameError::RateLimited {
            message: "429 after 3 attempts".to_string(),
        }));
        mock.push_gather(Ok(gather_ok()));

        execute_step_resilient(&mock, "hero", &Step::Gather).await.unwrap();

        assert_eq!(mock.calls().len(), 2); // 1 falha (rate limit sustentado) + 1 sucesso
    }

    #[tokio::test(start_paused = true)]
    async fn gives_up_after_max_retries() {
        let mock = MockGameClient::new(character_at(0, 0));
        for _ in 0..(MAX_RETRIES + 1) {
            mock.push_gather(Err(GameError::OnCooldown { message: "cd".to_string() }));
        }

        let res = execute_step_resilient(&mock, "hero", &Step::Gather).await;

        assert!(res.is_err());
        assert_eq!(mock.calls().len() as u32, MAX_RETRIES + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn fatal_error_bubbles_up() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_gather(Err(GameError::CharacterNotFound));

        let res = execute_step_resilient(&mock, "hero", &Step::Gather).await;

        assert!(matches!(res, Err(GameError::CharacterNotFound)));
        assert_eq!(mock.calls().len(), 1); // não retentou
    }

    #[tokio::test]
    async fn already_at_destination_counts_as_success() {
        let mock = MockGameClient::new(character_at(3, -2));
        mock.push_move(Err(GameError::AlreadyAtDestination));

        let c = execute_step_resilient(&mock, "hero", &Step::Move { x: 3, y: -2 })
            .await
            .unwrap();

        // Voltou via get_character (o mock guarda o personagem em (3,-2)).
        assert_eq!((c.x, c.y), (3, -2));
        assert_eq!(
            mock.calls(),
            vec!["move_character(3,-2)".to_string(), "get_character(hero)".to_string()]
        );
    }

    #[tokio::test]
    async fn run_plan_executes_steps_in_order() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(2, 0)));
        mock.push_gather(Ok(gather_ok()));

        let plan = vec![Step::Move { x: 2, y: 0 }, Step::Gather];
        run_plan(&mock, "hero", &plan).await.unwrap();

        assert_eq!(
            mock.calls(),
            vec![
                "get_character(hero)".to_string(), // leitura inicial de crenças
                "move_character(2,0)".to_string(),
                "gather()".to_string(),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn run_plan_stops_on_fatal_error() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Err(GameError::CharacterNotFound));

        let plan = vec![Step::Move { x: 2, y: 0 }, Step::Gather];
        let res = run_plan(&mock, "hero", &plan).await;

        assert!(res.is_err());
        assert!(!mock.calls().contains(&"gather()".to_string())); // parou antes do gather
    }

    #[tokio::test]
    async fn run_cycles_repeats_the_plan() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_gather(Ok(gather_ok()));
        mock.push_gather(Ok(gather_ok()));

        let plan = vec![Step::Gather];
        run_cycles(&mock, "hero", &plan, 2).await.unwrap();

        let gathers = mock.calls().iter().filter(|c| *c == "gather()").count();
        assert_eq!(gathers, 2);
    }

    #[tokio::test]
    async fn run_cycles_zero_reads_state_once_and_runs_no_steps() {
        // Caso degenerado: 0 ciclos = nada a executar. Deve devolver o estado
        // atual com UMA leitura e sem tocar em move/gather (garante que a leitura
        // pré-loop foi removida sem quebrar o retorno de cycles == 0).
        let mock = MockGameClient::new(character_at(7, 7));

        let c = run_cycles(&mock, "hero", &[Step::Gather], 0).await.unwrap();

        assert_eq!((c.x, c.y), (7, 7));
        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string()]);
    }

    // [HANDS-ON] Este é o contrato do run_gather_loop que você vai escrever. O
    // ponto da otimização está na sequência EXATA de chamadas esperada: UM move,
    // depois só gathers — ZERO get_character entre eles. Compare com run_cycles, que
    // relê crenças e re-move a cada volta. Rode com:
    //   cargo test --lib run_gather_loop_moves_once_then_gathers_n_times
    #[tokio::test]
    async fn run_gather_loop_moves_once_then_gathers_n_times() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(2, 0)));
        mock.push_gather(Ok(gather_ok()));
        mock.push_gather(Ok(gather_ok()));
        mock.push_gather(Ok(gather_ok()));

        run_gather_loop(&mock, "hero", (2, 0), Some(3)).await.unwrap();

        // Move UMA vez, coleta TRÊS vezes, e nenhuma releitura de crenças no meio.
        assert_eq!(
            mock.calls(),
            vec![
                "move_character(2,0)".to_string(),
                "gather()".to_string(),
                "gather()".to_string(),
                "gather()".to_string(),
            ]
        );
    }

    fn fight_data(chars: Vec<crate::models::Character>) -> crate::models::FightData {
        crate::models::FightData {
            cooldown: crate::models::Cooldown {
                total_seconds: 0, remaining_seconds: 0,
                expiration: "2000-01-01T00:00:00Z".to_string(), reason: "fight".to_string(),
            },
            fight: crate::models::FightResult {
                result: "win".to_string(), turns: 1, opponent: "chicken".to_string(),
                logs: vec![], characters: vec![],
            },
            characters: chars,
        }
    }

    #[tokio::test]
    async fn fight_step_extracts_own_character_by_name() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_fight(Ok(fight_data(vec![character_at(3, 0)]))); // 1 personagem, nome "hero"
        let c = execute_step(&mock, "hero", &Step::Fight).await.unwrap();
        assert_eq!((c.x, c.y), (3, 0));
        assert!(mock.calls().iter().any(|c| c == "fight(hero)"));
    }

    #[tokio::test]
    async fn fight_step_picks_the_right_character_in_a_party() {
        let mut other = character_at(9, 9);
        other.name = "ally".to_string();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_fight(Ok(fight_data(vec![other, character_at(3, 0)]))); // "ally" + "hero"
        let c = execute_step(&mock, "hero", &Step::Fight).await.unwrap();
        assert_eq!((c.x, c.y), (3, 0)); // extraiu o "hero", não o "ally"
    }

    #[tokio::test]
    async fn fight_step_missing_name_is_character_missing_from_fight() {
        let mut other = character_at(9, 9);
        other.name = "ally".to_string();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_fight(Ok(fight_data(vec![other]))); // sem "hero"
        let res = execute_step(&mock, "hero", &Step::Fight).await;
        assert!(matches!(res, Err(GameError::CharacterMissingFromFight { name }) if name == "hero"));
    }

    #[tokio::test]
    async fn craft_step_calls_craft_and_returns_character() {
        let mock = MockGameClient::new(character_at(0, 0));
        let c = execute_step(&mock, "hero", &Step::Craft { code: "copper_dagger".to_string() }).await.unwrap();
        assert_eq!((c.x, c.y), (0, 0));
        assert!(mock.calls().iter().any(|c| c == "craft(hero)"));
    }

    // ---- Mercado (slice 4, Task 5): cada Step chama o método certo e devolve a transação ----

    fn market_hero(gold: i32, inv: &[(&str, i32)]) -> crate::models::Character {
        let mut c = character_with_inv(inv);
        c.gold = gold;
        c
    }

    fn sell_order(id: &str, code: &str, qty: i32, price: i32) -> crate::world::models::GeOrder {
        crate::world::models::GeOrder { id: id.into(), type_: "sell".into(), account: Some("other".into()),
            code: code.into(), quantity: qty, price, created_at: "t".into() }
    }

    #[tokio::test]
    async fn ge_buy_step_buys_and_reports_trade() {
        let mock = MockGameClient::new(market_hero(1000, &[]));
        mock.set_ge_book(vec![sell_order("o1", "copper_bar", 10, 80)]);
        let out = execute_step_outcome(&mock, "hero", &Step::GeBuy { id: "o1".into(), quantity: 3 }).await.unwrap();
        assert_eq!(mock.calls(), vec!["ge_buy(hero,o1,3)".to_string()]);
        assert_eq!(out.character.gold, 760);
        assert_eq!(out.trade, Some(Trade { code: "copper_bar".into(), quantity: 3, total_price: 240, order_id: Some("o1".into()) }));
    }

    #[tokio::test]
    async fn npc_buy_and_sell_steps_call_npc_and_report_trade() {
        let mock = MockGameClient::new(market_hero(100, &[("feather", 7)]));
        mock.set_npc_items(vec![crate::world::models::NpcItem { code: "feather".into(), npc: "m".into(),
            currency: "gold".into(), buy_price: Some(5), sell_price: Some(2) }]);
        let out = execute_step_outcome(&mock, "hero", &Step::NpcSell { code: "feather".into(), quantity: 7 }).await.unwrap();
        assert_eq!(out.trade, Some(Trade { code: "feather".into(), quantity: 7, total_price: 14, order_id: None }));
        let out = execute_step_outcome(&mock, "hero", &Step::NpcBuy { code: "feather".into(), quantity: 2 }).await.unwrap();
        assert_eq!(out.trade.unwrap().total_price, 10);
        assert_eq!(out.character.gold, 104);
        assert_eq!(mock.calls(), vec!["npc_sell(hero,feather,7)".to_string(), "npc_buy(hero,feather,2)".to_string()]);
    }

    #[tokio::test]
    async fn ge_sell_and_cancel_steps_post_and_cancel_own_order() {
        let mock = MockGameClient::new(market_hero(0, &[("copper_bar", 5)]));
        let step = Step::GeCreateSell { code: "copper_bar".into(), quantity: 5, price: 80 };
        let out = execute_step_outcome(&mock, "hero", &step).await.unwrap();
        let t = out.trade.unwrap();
        assert_eq!((t.code.as_str(), t.quantity, t.total_price), ("copper_bar", 5, 400));
        let id = t.order_id.expect("ordem criada tem id");
        let out = execute_step_outcome(&mock, "hero", &Step::GeCancel { id: id.clone() }).await.unwrap();
        assert_eq!(out.character.quantity_of("copper_bar"), 5);
        assert_eq!(out.trade.unwrap().order_id, Some(id.clone()));
        assert_eq!(mock.calls(), vec!["ge_create_sell_order(hero,copper_bar,5,80)".to_string(), format!("ge_cancel(hero,{id})")]);
    }

    #[tokio::test]
    async fn market_refusal_bubbles_without_retry() {
        let mock = MockGameClient::new(market_hero(1000, &[]));
        // Ordem que não existe → 404 (recusa de mercado): não é transitório, não retenta.
        let res = execute_step_resilient_outcome(&mock, "hero", &Step::GeBuy { id: "gone".into(), quantity: 1 }).await;
        assert!(matches!(res, Err(ref e) if e.is_market_refusal()));
        assert_eq!(mock.calls().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn network_error_on_buy_is_not_retried() {
        // Compra NÃO é idempotente: a conexão pode cair depois de o servidor comprar. Retentar
        // compraria de novo (abaixo da reserva). Um erro de rede num passo de mercado = 1 tentativa.
        use crate::client::network_error;
        let mock = MockGameClient::new(market_hero(1000, &[]));
        mock.set_ge_book(vec![sell_order("o1", "copper_bar", 10, 80)]);
        mock.push_ge_buy(Err(network_error()));
        let res = execute_step_resilient_outcome(&mock, "hero", &Step::GeBuy { id: "o1".into(), quantity: 1 }).await;
        assert!(matches!(res, Err(GameError::Network(_))));
        assert_eq!(mock.calls(), vec!["ge_buy(hero,o1,1)".to_string()]);
        for step in [Step::NpcBuy { code: "a".into(), quantity: 1 }, Step::NpcSell { code: "a".into(), quantity: 1 },
                     Step::GeCreateSell { code: "a".into(), quantity: 1, price: 1 }, Step::GeCancel { id: "o".into() }] {
            assert!(!retryable(&step, &network_error()), "{step:?}");
            // Rate limit/cooldown = pedido rejeitado ANTES de processar: retentar é seguro.
            assert!(retryable(&step, &GameError::RateLimited { message: "x".into() }), "{step:?}");
        }
        // Passos idempotentes continuam retentando rede.
        assert!(retryable(&Step::Gather, &network_error()));
    }

    #[tokio::test(start_paused = true)]
    async fn withdraw_gold_step_not_retried_on_network_error() {
        use crate::client::network_error;
        let mock = MockGameClient::new(market_hero(10, &[]));
        mock.set_bank_gold(500);
        mock.push_withdraw_gold(Err(network_error()));
        let res = execute_step_resilient_outcome(&mock, "hero", &Step::WithdrawGold { quantity: 40 }).await;
        assert!(matches!(res, Err(GameError::Network(_))));
        assert_eq!(mock.calls(), vec!["withdraw_gold(hero,40)".to_string()]);
        assert!(!retryable(&Step::WithdrawGold { quantity: 1 }, &network_error()));
    }

    #[tokio::test]
    async fn withdraw_gold_step_reports_bank_balance() {
        let mock = MockGameClient::new(market_hero(10, &[]));
        mock.set_bank_gold(500);
        let out = execute_step_outcome(&mock, "hero", &Step::WithdrawGold { quantity: 40 }).await.unwrap();
        assert_eq!((out.character.gold, out.bank_gold), (50, Some(460)));
    }

    #[tokio::test(start_paused = true)]
    async fn use_and_recycle_steps_call_the_client_and_are_never_retried_on_network_error() {
        // Usar/reciclar CONSOME itens: um erro de rede pode chegar depois de o servidor executar —
        // retentar consumiria duas vezes. Só rate limit/cooldown (rejeitados antes) retentam.
        use crate::client::network_error;
        let mock = MockGameClient::new(character_with_inv(&[("stew", 3), ("copper_dagger", 1)]));
        let c = execute_step(&mock, "hero", &Step::Use { code: "stew".into(), quantity: 2 }).await.unwrap();
        assert_eq!(c.quantity_of("stew"), 1);
        execute_step(&mock, "hero", &Step::Recycle { code: "copper_dagger".into(), quantity: 1 }).await.unwrap();
        assert_eq!(mock.calls(), vec!["use(hero,stew,2)".to_string(), "recycle(hero)".to_string()]);
        for step in [Step::Use { code: "a".into(), quantity: 1 }, Step::Recycle { code: "a".into(), quantity: 1 }] {
            assert!(!retryable(&step, &network_error()), "{step:?}");
            assert!(retryable(&step, &GameError::RateLimited { message: "x".into() }), "{step:?}");
        }
    }

    #[tokio::test]
    async fn withdraw_step_calls_withdraw_many() {
        let mock = MockGameClient::new(character_at(0, 0));
        let items = vec![("copper_ore".to_string(), 10)];

        execute_step(&mock, "hero", &Step::Withdraw { items }).await.unwrap();

        assert_eq!(mock.calls(), vec!["withdraw(hero)".to_string()]);
    }

    fn stack(code: &str, quantity: i32) -> crate::models::ItemStack {
        crate::models::ItemStack { code: code.into(), quantity }
    }

    fn done() -> crate::models::Cooldown {
        crate::models::Cooldown { total_seconds: 0, remaining_seconds: 0, expiration: "2000-01-01T00:00:00Z".into(), reason: "test".into() }
    }

    async fn gain_of(mock: &MockGameClient, step: Step) -> Gain {
        execute_step_outcome(mock, "hero", &step).await.unwrap().gain
    }

    #[tokio::test]
    async fn coleta_devolve_xp_e_itens() {
        let mock = MockGameClient::new(character_at(0, 0));
        let mut data = gather_ok();
        data.extra.details = crate::models::SkillInfo { xp: 8, items: vec![stack("copper_ore", 1)] };
        mock.push_gather(Ok(data));
        assert_eq!(gain_of(&mock, Step::Gather).await, Gain { xp: Some(8), gold: None, items: vec![stack("copper_ore", 1)] });
    }

    #[tokio::test]
    async fn craft_devolve_xp_e_itens() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_craft(Ok(crate::models::CraftData {
            cooldown: done(), character: character_at(0, 0),
            extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 20, items: vec![stack("copper_bar", 1)] } },
        }));
        let gain = gain_of(&mock, Step::Craft { code: "copper_bar".into() }).await;
        assert_eq!(gain, Gain { xp: Some(20), gold: None, items: vec![stack("copper_bar", 1)] });
    }

    #[tokio::test]
    async fn reciclagem_devolve_ouro_e_itens_sem_xp() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_recycle(Ok(crate::models::RecycleData {
            cooldown: done(), character: character_at(0, 0),
            extra: crate::models::RecyclePayload {
                details: crate::models::RecyclingItems { items: vec![stack("copper_ore", 3)], enhanced: false, gold: 7 },
            },
        }));
        let gain = gain_of(&mock, Step::Recycle { code: "copper_dagger".into(), quantity: 1 }).await;
        assert_eq!(gain, Gain { xp: None, gold: Some(7), items: vec![stack("copper_ore", 3)] });
    }

    #[tokio::test]
    async fn luta_devolve_so_a_parte_deste_personagem() {
        let mut me = character_at(0, 0);
        me.name = "hero".into();
        let mock = MockGameClient::new(me.clone());
        let part = |name: &str, xp, gold, drops| crate::models::FightCharResult {
            character_name: name.into(), xp, gold, drops, final_hp: 10,
        };
        mock.push_fight(Ok(crate::models::FightData {
            cooldown: done(),
            fight: crate::models::FightResult {
                result: "win".into(), turns: 3, opponent: "chicken".into(), logs: vec![],
                characters: vec![part("outro", 99, 50, vec![stack("egg", 9)]), part("Hero", 12, 3, vec![stack("feather", 2)])],
            },
            characters: vec![me],
        }));
        assert_eq!(gain_of(&mock, Step::Fight).await, Gain { xp: Some(12), gold: Some(3), items: vec![stack("feather", 2)] });
    }

    #[tokio::test]
    async fn luta_aceita_o_nome_com_outra_grafia() {
        let mut me = character_at(0, 0);
        me.name = "Hero".into();
        let mock = MockGameClient::new(me.clone());
        mock.push_fight(Ok(crate::models::FightData {
            cooldown: done(),
            fight: crate::models::FightResult { result: "win".into(), turns: 1, opponent: "chicken".into(), logs: vec![], characters: vec![] },
            characters: vec![me],
        }));
        let outcome = execute_step_outcome(&mock, "hero", &Step::Fight).await.unwrap();
        assert_eq!((outcome.character.name.as_str(), outcome.fight_won), ("Hero", Some(true)));
    }

    #[tokio::test]
    async fn move_nao_tem_ganho() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(1, 1)));
        assert_eq!(gain_of(&mock, Step::Move { x: 1, y: 1 }).await, Gain::default());
    }
}
