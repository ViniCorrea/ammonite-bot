// Step é o PRIMITIVO EXECUTÁVEL: um enum de dados puro (sum type), igual ao
// `Command` do REPL. Um "plano" é só um Vec<Step>. Repare que Step NÃO tem
// método async nem toca na rede — é dado inerte. Todo o async vive no Executor,
// que faz `match` sobre o Step. Essa separação (dado sync × execução async) é o
// que, na L2, deixará o `dyn Action` do planejador livre do problema de
// async-fn-em-trait-object (ver design §7.2 / ADR-0006).
//
// Analogia: em C# seria um `record`/enum de comando (padrão Command); em Python,
// um dataclass; em TS, uma discriminated union `{ kind: 'move', x, y } | ...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Move { x: i32, y: i32 },
    Gather,
    Rest,   // descansa no tile atual: restaura HP, gasta cooldown (L1 Utility)
    Deposit, // deposita TODO o inventário no banco do tile atual (L1 Utility)
    // Deposita tudo MENOS até `keep` unidades de cada código (cadeia de gear ativa; slice 3).
    DepositExcept { keep: Vec<(String, i32)> },
    Fight,  // luta no monstro do tile atual (resolve server-side; L1 Utility / L2 GOAP)
    Craft { code: String },
    Withdraw { items: Vec<(String, i32)> },
    Equip { code: String, slot: String, quantity: i32 }, // equipa um item do inventário (L1); quantity só p/ utilities
    Unequip { slot: String, quantity: i32 }, // desequipa o slot (L1); quantity = pilha da utility (1 no resto)
    AcceptTask,   // aceita task no Tasks Master do tile atual (L1)
    TradeTask { code: String, quantity: i32 }, // entrega itens ao mestre de ITENS (L1)
    CancelTask,   // cancela a task ativa (custa 1 tasks_coin)
    CompleteTask, // entrega a task concluída no Tasks Master do tile atual (L1)
    // ---- Mercado (slice 4). Todos exigem estar no tile (GE ou o NPC); a L1 move antes. ----
    GeBuy { id: String, quantity: i32 },                    // compra de uma ordem de VENDA alheia
    GeCreateSell { code: String, quantity: i32, price: i32 }, // posta ordem de venda (itens saem já)
    GeCancel { id: String },                                // cancela ordem própria (itens voltam)
    NpcBuy { code: String, quantity: i32 },                 // compra do NPC do tile
    NpcSell { code: String, quantity: i32 },                // vende ao NPC do tile
    WithdrawGold { quantity: i32 },                         // saca ouro do banco (no tile do banco), p/ uma compra
    // ---- Conquistas (slice 6). NÃO idempotentes (consomem itens): sem retry de rede. ----
    Use { code: String, quantity: i32 },     // consome um item do inventário (comida, poção...) onde estiver
    Recycle { code: String, quantity: i32 }, // recicla itens no workshop da skill da receita
}

/// Id estável de cada ação, para o log (`action`).
pub fn action_name(step: &Step) -> &'static str {
    match step {
        Step::Move { .. } => "move",
        Step::Gather => "gather",
        Step::Rest => "rest",
        Step::Deposit => "deposit",
        Step::DepositExcept { .. } => "deposit_except",
        Step::Fight => "fight",
        Step::Craft { .. } => "craft",
        Step::Withdraw { .. } => "withdraw",
        Step::Equip { .. } => "equip",
        Step::Unequip { .. } => "unequip",
        Step::AcceptTask => "accept_task",
        Step::TradeTask { .. } => "trade_task",
        Step::CancelTask => "cancel_task",
        Step::CompleteTask => "complete_task",
        Step::GeBuy { .. } => "ge_buy",
        Step::GeCreateSell { .. } => "ge_create_sell",
        Step::GeCancel { .. } => "ge_cancel",
        Step::NpcBuy { .. } => "npc_buy",
        Step::NpcSell { .. } => "npc_sell",
        Step::WithdrawGold { .. } => "withdraw_gold",
        Step::Use { .. } => "use",
        Step::Recycle { .. } => "recycle",
    }
}

#[cfg(test)]
mod action_name_tests {
    use super::*;

    #[test]
    fn action_name_is_snake_case_per_variant() {
        assert_eq!(action_name(&Step::Move { x: 1, y: 2 }), "move");
        assert_eq!(action_name(&Step::DepositExcept { keep: vec![] }), "deposit_except");
        assert_eq!(action_name(&Step::GeCreateSell { code: "x".into(), quantity: 1, price: 2 }), "ge_create_sell");
    }
}
