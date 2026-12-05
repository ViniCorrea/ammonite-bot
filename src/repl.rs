use tracing::Instrument;
use crate::client::{ActionClient, DataClient};
use protocol::{ChainNode, DecisionOutcome, DecisionSource, DecisionView, OptionView};
use crate::world::knowledge::Knowledge;

// Um enum é um "tipo soma": um valor que é EXATAMENTE UMA das variantes abaixo.
// Cada variante é um rótulo distinto; algumas carregam dados, outras não.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Status,                  // variante "unit": só o rótulo, sem dados
    Move { x: i32, y: i32 }, // variante "struct-like": carrega duas coordenadas
    Gather,                  // unit
    Quit,                    // unit
    Auto { cycles: Option<usize> }, // roda o plano fixo N vezes (ou p/ sempre se None)
    Live { max_ticks: Option<usize> }, // L1 Utility: decide+age a cada tick até n/idle/erro
    Where { code: String }, // imprime os tiles de um recurso (demo do conhecimento de mundo)
    GatherResource { code: String, n: u32 }, // planeja (A*) E executa: coleta n de code
    Plan { code: String, n: u32 }, // dry-run: planeja e mostra o Vec<Step>, sem executar
    PlanFight { code: String, n: u32 }, // dry-run: planeja lutas e mostra o Vec<Step>
    Help,                    // unit: lista os comandos disponíveis
    Fight,                   // unit: luta contra o monstro no tile atual
    Rest,                    // unit: descansa (recupera HP) uma vez
    Craft { code: String, quantity: i32 },    // fabrica quantity unidades de code
    Withdraw { code: String, quantity: i32 }, // saca quantity unidades de code do banco
    Recycle { code: String, quantity: i32 },  // recicla quantity unidades de code
    Use { code: String, quantity: i32 },      // consome quantity unidades de code
    CraftChain { code: String, n: u32 }, // planeja (A*, encadeamento 1 nivel) E executa
    Unequip { slot: String, quantity: i32 }, // desequipa o slot (ex.: helmet); quantity p/ utility
    Equip { code: String, slot: String }, // equipa um item do inventário no slot dado (padrão: weapon)
    TaskTrade { code: String, quantity: i32 }, // entrega itens ao mestre de itens
    TaskCancel,   // cancela a task ativa (1 tasks_coin)
    TaskNew,      // aceita uma task no Tasks Master do tile atual
    TaskComplete, // entrega a task concluída no Tasks Master do tile atual
    // ---- Mercado (slice 4). Ações exigem estar no tile (GE / NPC / banco). ----
    GeOrders { code: String },                           // GET: livro + histórico recente de um item
    GeBuy { id: String, quantity: i32 },                 // compra de uma ordem de venda
    GeSell { code: String, quantity: i32, price: i32 },  // cria ordem de venda (itens saem do inventário)
    GeCancel { id: String },                             // cancela uma ordem própria
    NpcBuy { code: String, quantity: i32 },              // compra do NPC do tile atual
    NpcSell { code: String, quantity: i32 },             // vende ao NPC do tile atual
    GoldDeposit { quantity: i32 },                       // deposita ouro no banco
    GoldWithdraw { quantity: i32 },                      // saca ouro do banco
}

// Fonte ÚNICA de verdade dos comandos: (sintaxe, descrição). Tanto `help` quanto o
// banner de inicialização leem daqui — adicionar um comando futuro é UMA linha aqui
// e a ajuda se atualiza sozinha (DRY). Em C# seria um Dictionary<string,string>; em
// Python uma lista de tuplas; em JS um array de objetos.
// PERF: &'static — vive no binário, zero alocação em runtime.
const COMMANDS: &[(&str, &str)] = &[
    ("status",            "mostra o status do personagem"),
    ("move <x> <y>",      "move para as coordenadas"),
    ("gather",            "coleta uma vez no tile atual"),
    ("gather <code> <n>", "planeja e coleta n unidades de um recurso"),
    ("plan <code> <n>",   "dry-run: mostra o plano sem executar"),
    ("plan-fight <code> <n>", "dry-run: planeja lutar n vezes um monstro, sem executar"),
    ("auto [n]",          "roda o plano fixo n vezes (ou pra sempre se omitido)"),
    ("live [n]",          "L1 utility: decide e age sozinho por n ticks (ou até idle/erro)"),
    ("where <code>",      "mostra os tiles conhecidos de um recurso"),
    ("fight",             "luta contra o monstro no tile atual"),
    ("rest",              "descansa uma vez (recupera HP)"),
    ("equip <code> [slot]", "equipa um item do inventario (slot padrão: weapon; ex.: shield, ring1)"),
    ("unequip <slot> [n]", "desequipa um slot (ex.: helmet); n = pilha da utility (padrão 1)"),
    ("task-trade <code> <n>", "entrega n itens da task (no Tasks Master de itens)"),
    ("task-cancel",       "cancela a task ativa (custa 1 tasks_coin)"),
    ("task-new",          "aceita uma task (precisa estar no Tasks Master)"),
    ("task-complete",     "entrega a task concluida (precisa estar no Tasks Master)"),
    ("craft <code> <n>",  "fabrica n unidades de um item"),
    ("craft-chain <code> <n>", "planeja (coleta+craft intermediario+craft) e executa n unidades do alvo"),
    ("withdraw <code> <n>", "saca n unidades do banco"),
    ("recycle <code> <n>", "recicla n unidades de um item"),
    ("use <code> <qty>",  "consome qty unidades de um item do inventario"),
    ("ge-orders <code>",  "mostra ordens do Grand Exchange e vendas recentes de um item"),
    ("ge-buy <order_id> <n>", "compra n unidades de uma ordem de venda (no tile do GE; n 1-100)"),
    ("ge-sell <code> <n> <preco>", "cria ordem de venda de n itens a preco/unidade (no tile do GE)"),
    ("ge-cancel <order_id>", "cancela uma ordem sua (venda: itens voltam; compra: ouro volta)"),
    ("npc-buy <code> <n>", "compra n unidades do NPC mercador do tile atual"),
    ("npc-sell <code> <n>", "vende n unidades ao NPC mercador do tile atual"),
    ("gold-deposit <n>",  "deposita n de ouro no banco (no tile do banco)"),
    ("gold-withdraw <n>", "saca n de ouro do banco (no tile do banco)"),
    ("help",              "mostra esta ajuda"),
    ("quit / exit",       "sai do REPL"),
];

// Monta o texto de ajuda alinhado. É uma função PURA (devolve String, não imprime) —
// por isso dá pra testar direto, sem capturar stdout. O handler do REPL só faz o
// println! sobre o resultado.
// PERF: aloca uma String por chamada; cold path (comando manual), irrelevante.
fn help_text() -> String {
    // Largura da coluna de sintaxe = a maior, pra alinhar as descrições.
    let largura = COMMANDS.iter().map(|(sintaxe, _)| sintaxe.len()).max().unwrap_or(0);
    let mut out = String::from("Comandos disponíveis:\n");
    for &(sintaxe, descricao) in COMMANDS {
        // {:<largura$} = alinhado à esquerda, preenchido até `largura` (argumento nomeado).
        out.push_str(&format!("  {:<largura$}  {}\n", sintaxe, descricao));
    }
    out
}

// Teto de quantidade por transação no GE (GEBuyOrderSchema/GEOrderCreationSchema/GEFillBuyOrderSchema: 1–100).
const GE_MAX_QUANTITY: i32 = 100;

// Inteiro positivo em 1..=max: quantidades/preços do mercado. Rejeitar aqui dá uma mensagem
// clara em vez de um 422 da API (e nunca manda uma ação de mercado com 0/negativo).
fn parse_count(s: &str, max: i32) -> Result<i32, String> {
    match s.parse::<i32>() {
        Ok(n) if (1..=max).contains(&n) => Ok(n),
        _ => Err(format!("Valor inválido: {} (esperado inteiro entre 1 e {})", s, max)),
    }
}

fn parse_command(input: &str) -> Result<Command, String> {
    // split_whitespace() quebra em palavras (por qualquer espaço), devolvendo um
    // iterador de &str — cada palavra é uma FATIA que aponta pra dentro de `input`,
    // sem copiar texto. collect() junta essas fatias num Vec.
    let parts: Vec<&str> = input.split_whitespace().collect();

    // as_slice() dá um &[&str] pra casar padrões sobre a fatia inteira.
    match parts.as_slice() {
        // fatia com exatamente 1 elemento igual a "status"
        ["status"] => Ok(Command::Status),
        // exatamente 3 elementos: "move" + duas palavras amarradas a x_str/y_str
        ["move", x_str, y_str] => {
            // parse::<i32>() devolve Result; map_err troca o erro pela nossa
            // mensagem; ? retorna cedo com Err se a conversão falhar.
            let x = x_str.parse::<i32>().map_err(|_| format!("Invalid x coordinate: {}", x_str))?;
            let y = y_str.parse::<i32>().map_err(|_| format!("Invalid y coordinate: {}", y_str))?;
            Ok(Command::Move { x, y })
        }
        ["gather"] => Ok(Command::Gather),
        // padrão "ou": casa ["quit"] OU ["exit"]
        ["quit"] | ["exit"] => Ok(Command::Quit),
        ["auto"] => Ok(Command::Auto { cycles: None }),
        ["auto", n] => {
            let cycles = n
                .parse::<usize>()
                .map_err(|_| format!("Invalid cycle count: {}", n))?;
            Ok(Command::Auto { cycles: Some(cycles) })
        }
        ["live"] => Ok(Command::Live { max_ticks: None }),
        ["live", n] => {
            let max_ticks = n.parse::<usize>().map_err(|_| format!("Invalid tick count: {}", n))?;
            Ok(Command::Live { max_ticks: Some(max_ticks) })
        }
        ["where", code] => Ok(Command::Where { code: code.to_string() }),
        ["fight"] => Ok(Command::Fight),
        ["rest"] => Ok(Command::Rest),
        ["equip", code] => Ok(Command::Equip { code: code.to_string(), slot: "weapon".to_string() }),
        ["equip", code, slot] => {
            // Valida contra os 16 slots conhecidos: erro aqui é mais claro que um 422 da API.
            crate::gear::Slot::from_api(slot).ok_or_else(|| format!("Slot desconhecido: {}", slot))?;
            Ok(Command::Equip { code: code.to_string(), slot: slot.to_string() })
        }
        ["unequip", slot] => Ok(Command::Unequip { slot: slot.to_string(), quantity: 1 }),
        ["unequip", slot, n] => {
            let quantity = n.parse::<i32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::Unequip { slot: slot.to_string(), quantity })
        }
        ["task-trade", code, n] => {
            let quantity = n.parse::<i32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::TaskTrade { code: code.to_string(), quantity })
        }
        ["task-cancel"] => Ok(Command::TaskCancel),
        ["task-new"] => Ok(Command::TaskNew),
        ["task-complete"] => Ok(Command::TaskComplete),
        ["craft", code, n] => {
            let quantity = n.parse::<i32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::Craft { code: code.to_string(), quantity })
        }
        ["withdraw", code, n] => {
            let quantity = n.parse::<i32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::Withdraw { code: code.to_string(), quantity })
        }
        ["recycle", code, n] => {
            let quantity = n.parse::<i32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::Recycle { code: code.to_string(), quantity })
        }
        ["use", code, n] => Ok(Command::Use { code: code.to_string(), quantity: parse_count(n, i32::MAX)? }),
        // "gather" + code + n: planejar E executar. O braço ["gather"] acima já
        // capturou a coleta única, então aqui só chega a forma de 3 elementos.
        ["gather", code, n] => {
            let n = n.parse::<u32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::GatherResource { code: code.to_string(), n })
        }
        // "plan" + code + n: dry-run — planeja e imprime, sem executar (sem cooldown).
        ["plan", code, n] => {
            let n = n.parse::<u32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::Plan { code: code.to_string(), n })
        }
        ["plan-fight", code, n] => {
            let n = n.parse::<u32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::PlanFight { code: code.to_string(), n })
        }
        ["craft-chain", code, n] => {
            let n = n.parse::<u32>().map_err(|_| format!("Invalid count: {}", n))?;
            Ok(Command::CraftChain { code: code.to_string(), n })
        }
        ["ge-orders", code] => Ok(Command::GeOrders { code: code.to_string() }),
        ["ge-buy", id, n] => Ok(Command::GeBuy { id: id.to_string(), quantity: parse_count(n, GE_MAX_QUANTITY)? }),
        ["ge-sell", code, n, price] => Ok(Command::GeSell {
            code: code.to_string(),
            quantity: parse_count(n, GE_MAX_QUANTITY)?,
            price: parse_count(price, i32::MAX)?,
        }),
        ["ge-cancel", id] => Ok(Command::GeCancel { id: id.to_string() }),
        ["npc-buy", code, n] => Ok(Command::NpcBuy { code: code.to_string(), quantity: parse_count(n, i32::MAX)? }),
        ["npc-sell", code, n] => Ok(Command::NpcSell { code: code.to_string(), quantity: parse_count(n, i32::MAX)? }),
        ["gold-deposit", n] => Ok(Command::GoldDeposit { quantity: parse_count(n, i32::MAX)? }),
        ["gold-withdraw", n] => Ok(Command::GoldWithdraw { quantity: parse_count(n, i32::MAX)? }),
        ["help"] => Ok(Command::Help),
        // qualquer outra coisa (inclui a lista vazia []) cai aqui. A dica pro `help`
        // só aparece AQUI (comando desconhecido), não nos erros de parse específicos
        // como "coordenada inválida" — onde o problema já está claro.
        _ => Err(format!("Comando desconhecido: {}. Digite `help` para ver os comandos.", input.trim())),
    }
}

// Constantes de supervisão do live_loop. Números escolhidos como ponto de
// partida (knobs de tuning, ajustáveis sem mudar a lógica):
// - Idle: esperar não muda o cenário (sem uma ação, o estado é o mesmo no
//   próximo tick) — então IDLE_MAX_RETRIES é só uma margem contra um "idle"
//   pego bem na borda de uma transição, não uma aposta em que o mundo mude
//   sozinho.
// - Falha: backoff crescente dá chance a um solavanco isolado (ex.: condição
//   de corrida no servidor) sem matar o processo; o circuit-breaker existe
//   para os casos em que não é isolado.
const IDLE_RETRY_SECS: u64 = 30;
const IDLE_MAX_RETRIES: u32 = 3;
const FAIL_BACKOFF_SECS: u64 = 10;
const MAX_CONSECUTIVE_FAILURES: u32 = 5;
// Cache da gear no banco: relida a cada N ticks e logo após Deposit/Withdraw (as únicas
// ações do bot que mudam o banco). Ver o PERF em `live_loop`.
const BANK_GEAR_REFRESH_TICKS: usize = 20;
// Quadro de pedidos (review da Task 4): depósitos do produto recusados por banco cheio (462) antes
// de largar o claim, e ticks seguidos de claim sem passo possível antes de largá-lo.
const DEPOSIT_FULL_MAX_FAILS: u32 = 3;
// Banco cheio (C1): ticks em que um código recusado (462) fica fora do Deposit. 50 ≈ algumas dezenas
// de minutos: dá tempo de vender/abrir espaço sem martelar o banco com o mesmo código.
const BANK_FULL_WINDOW_TICKS: usize = 50;
// Re-review: tick sem ação com cooldown no servidor (varredura de depósito vazia, Move já no
// destino) dorme isto antes do próximo — o laço nunca gira sem cooldown (GET + releitura do banco).
const NOOP_TICK_SECS: u64 = 5;
// Varreduras de depósito vazias seguidas antes de suprimir depósito/staging por BANK_FULL_WINDOW_TICKS.
const EMPTY_SWEEP_MAX: u32 = 3;
// 497 (mochila cheia) numa coleta/luta que escapou da L1: é estado, não falha — sem strike, o
// personagem fica ocioso por esta janela (o depósito/venda/supervisor resolvem depois).
const INVENTORY_FULL_IDLE: std::time::Duration = std::time::Duration::from_secs(300);
const STUCK_CLAIM_TICKS: u32 = 3;
// Metas de conquista (slice 6, Task 4). Ticks seguidos sem passo possível (goal_stuck) antes de pular a
// meta; janelas do pulo em ticks da CONTA: travada/erro de estado/497 → 1 período do plano (o
// próximo plano já não a oferece a este personagem); recusa de regra ou orçamento estourado → 10
// períodos. Nada é pela sessão: o mundo (nível, gear, eventos) muda.
const ACH_STUCK_TICKS: u32 = 3;
const ACH_SKIP_WINDOW: u64 = crate::brain::account::PLAN_REFRESH_TICKS as u64;
const ACH_SKIP_LONG: u64 = 10 * crate::brain::account::PLAN_REFRESH_TICKS as u64;
// Depois de cancelar uma task de monstro impossível, ticks sem outro cancelamento desses: o mestre
// pode sortear o mesmo monstro e cada cancelamento custa 1 tasks_coin (nunca em laço). A janela
// DOBRA a cada cancelamento repetido do personagem (review final, M5), até UNBEATABLE_CANCEL_MAX:
// 100 → 200 → 400 … → 2000 ticks — um mestre que insiste no mesmo monstro não drena as moedas.
const UNBEATABLE_CANCEL_WINDOW: usize = 100;
const UNBEATABLE_CANCEL_MAX: usize = 2000;

// Janela do próximo cancelamento depois de um que usou `prev`.
/// Teto da espera entre recusas seguidas de um passo de meta FIXADA (10 min).
const PINNED_REFUSAL_MAX_SECS: u64 = 600;

/// Espera depois da `n`-ésima recusa seguida (0 = primeira) de um passo de meta fixada:
/// min(NOOP_TICK_SECS × 2^n, 10 min). A meta fixada nunca é pulada, então sem isto a mesma ação
/// recusada iria à API real a cada ~5 s para sempre (review final, I2).
fn pinned_refusal_backoff(n: u32) -> std::time::Duration {
    // checked_shl/checked_mul: n grande satura no teto em vez de estourar.
    let secs = 1u64
        .checked_shl(n)
        .and_then(|f| NOOP_TICK_SECS.checked_mul(f))
        .map_or(PINNED_REFUSAL_MAX_SECS, |s| s.min(PINNED_REFUSAL_MAX_SECS));
    std::time::Duration::from_secs(secs)
}

fn next_cancel_window(prev: usize) -> usize { prev.saturating_mul(2).min(UNBEATABLE_CANCEL_MAX) }

// O claim que eu segurava (`last`) sumiu da vista deste tick (`now`) sem eu tê-lo entregue/largado
// (quem entrega/larga zera `last`): perdi — devolve o item para o skip da sessão.
// `last_now` = o estado atual daquele pedido no quadro: sumiu (completado pelo saque do solicitante)
// ou ficou Ready não é perda; voltou a Open / foi para outro produtor é.
pub(crate) fn claim_lost(last: Option<&(crate::brain::account::RequestId, String)>, now: Option<&crate::brain::account::Request>,
    last_now: Option<&crate::brain::account::Request>) -> Option<String> {
    let (id, item) = last?;
    if now.map(|r| r.id) == Some(*id) { return None; }
    last_now.filter(|r| !r.is_ready()).map(|_| item.clone())
}

// Contagem de quantos Step de cada tipo o loop executou com sucesso — vira
// parte do resumo final. Conta o STEP executado, não o Candidate escolhido:
// um Candidate::Gather/Fight pode resolver em vários ticks de Step::Move antes
// do Step::Gather/Fight propriamente dito.
#[derive(Default)]
struct StepCounts {
    move_: u32,
    gather: u32,
    rest: u32,
    deposit: u32,
    fight: u32,
    craft: u32,
    withdraw: u32,
    equip: u32,
    trade_task: u32,
    cancel_task: u32,
    accept_task: u32,
    complete_task: u32,
    // Passos (coleta/craft, não Move) dados a serviço de um Candidate::Train (slice 3). Também
    // entram em gather/craft: isto só destaca quanto do tempo foi treino de skill.
    train: u32,
    // Mercado (slice 4): compras, vendas e cancelamentos executados.
    ge_buy: u32,
    npc_buy: u32,
    ge_sell: u32,
    npc_sell: u32,
    ge_cancel: u32,
    gold_withdraw: u32,
    // Conquistas (slice 6): usos e reciclagens.
    use_: u32,
    recycle: u32,
}

impl StepCounts {
    // `Step` (src/brain/step.rs) não está importado no topo de repl.rs — o
    // arquivo prefere caminhos totalmente qualificados a `use` avulso para
    // tipos usados numa única função (mesmo estilo de `crate::brain::utility::WorldState`
    // logo abaixo). `use` local dentro da função traz `Step` pro escopo só aqui,
    // sem tocar nos imports do arquivo.
    fn record(&mut self, step: &crate::brain::step::Step) {
        use crate::brain::step::Step;
        match step {
            Step::Move { .. } => self.move_ += 1,
            Step::Gather => self.gather += 1,
            Step::Rest => self.rest += 1,
            Step::Deposit | Step::DepositExcept { .. } => self.deposit += 1,
            Step::Fight => self.fight += 1,
            Step::Craft { .. } => self.craft += 1,
            Step::Withdraw { .. } => self.withdraw += 1,
            Step::Equip { .. } | Step::Unequip { .. } => self.equip += 1,
            Step::TradeTask { .. } => self.trade_task += 1,
            Step::CancelTask => self.cancel_task += 1,
            Step::AcceptTask => self.accept_task += 1,
            Step::CompleteTask => self.complete_task += 1,
            Step::GeBuy { .. } => self.ge_buy += 1,
            Step::NpcBuy { .. } => self.npc_buy += 1,
            Step::GeCreateSell { .. } => self.ge_sell += 1,
            Step::NpcSell { .. } => self.npc_sell += 1,
            Step::GeCancel { .. } => self.ge_cancel += 1,
            Step::WithdrawGold { .. } => self.gold_withdraw += 1,
            Step::Use { .. } => self.use_ += 1,
            Step::Recycle { .. } => self.recycle += 1,
        }
    }

    fn record_train(&mut self) { self.train += 1; }

    fn summary(&self) -> String {
        format!(
            "move={} gather={} rest={} deposit={} fight={} craft={} withdraw={} equip={} trade_task={} cancel_task={} accept_task={} complete_task={} train={} ge_buy={} npc_buy={} ge_sell={} npc_sell={} ge_cancel={} gold_withdraw={}{}",
            self.move_, self.gather, self.rest, self.deposit, self.fight, self.craft, self.withdraw,
            self.equip, self.trade_task, self.cancel_task, self.accept_task, self.complete_task, self.train,
            self.ge_buy, self.npc_buy, self.ge_sell, self.npc_sell, self.ge_cancel, self.gold_withdraw,
            // Só aparecem quando houve: os oráculos de transcrição das slices 4/5 ficam idênticos.
            if self.use_ + self.recycle > 0 { format!(" use={} recycle={}", self.use_, self.recycle) } else { String::new() }
        )
    }
}

// Os três motivos pelos quais o loop supervisionado para sozinho. Cada um vira
// uma frase de log distinta no resumo final — não há um 4º motivo "silencioso".
enum StopReason {
    MaxTicks(usize),
    IdleExhausted,
    CircuitBreaker { last_error: String },
    // Parada pedida de fora (SIGINT/SIGTERM): checada SÓ no limite do tick — o passo em voo
    // termina e é contabilizado antes.
    Shutdown,
}

impl StopReason {
    fn describe(&self) -> String {
        match self {
            StopReason::MaxTicks(n) => format!("atingiu o limite de {} ticks", n),
            StopReason::IdleExhausted => format!(
                "idle esgotado após {} tentativas — nada a fazer, esperar não muda o cenário",
                IDLE_MAX_RETRIES
            ),
            StopReason::Shutdown => "parada pedida (sinal) — passo em curso concluído".to_string(),
            StopReason::CircuitBreaker { last_error } => format!(
                "circuit-breaker: {} falhas consecutivas — último erro: {}",
                MAX_CONSECUTIVE_FAILURES, last_error
            ),
        }
    }
}

// Ponto ÚNICO de log ao sair do loop, para qualquer um dos três motivos —
// antes desta fatia cada `break` logava sua própria mensagem solta; agora todo
// motivo de parada conta a mesma história: por quê, quanto rodou, e em que
// estado o personagem ficou (o que o usuário precisa saber ao voltar depois).
fn log_summary(reason: &StopReason, tick: usize, counts: &StepCounts, character: &crate::models::Character, econ: &str) {
    let line = format!(
        "live: parando — {}. ticks={} ações=[{}] estado: hp={}/{} nivel={} pos=({},{}) inventario={}{}",
        reason.describe(),
        tick,
        counts.summary(),
        character.hp, character.max_hp, character.level,
        character.x, character.y,
        character.inv_count(),
        econ,
    );
    // O circuit-breaker é parada por falha: tem de aparecer em quem filtra por nível.
    match reason {
        StopReason::CircuitBreaker { .. } => tracing::warn!(event = "live", "{line}"),
        _ => tracing::info!(event = "live", "{line}"),
    }
}

// L1 utility: decide+age a cada tick até max_ticks/idle-esgotado/circuit-breaker.
// Extraído do braço Ok(Command::Live) do `run` abaixo para ser testável com
// MockGameClient (o `run` real lê stdin, o que não dá pra dirigir num teste).
// Endurecido (Task 3 do plano de supervisão): idle finito com retry, falhas
// consecutivas com backoff crescente até um circuit-breaker, e resumo
// estruturado logado em qualquer um dos três motivos de parada — pra rodar
// sem supervisão humana (ver Task 4, que chama isso de main.rs).
//
// Economia (slice 4): o mesmo cliente lê o mercado (DataClient) — ver brain::economy. O relógio
// (UTC) só serve à contabilidade do gasto diário; é injetável para os testes da virada do dia.
//
// Multi-personagem (slice 5): devolve COMO terminou (RunEnd) para o supervisor decidir se
// reinicia, e todo log do loop (inclusive economia/executor) sai prefixado com `[nome]` via o
// span de `logging::character_span`.
// REPL (e testes): conta nova, só deste personagem, nesta execução.
// Orçamento do treino de papel (slice 5), 1x por tick: a entrada de cada chave role-train:<skill>
// fica presa ao alvo do INÍCIO (`starts`: chave, skill, alvo); alcançado, a entrada é esquecida e
// a meta reavaliada (alvo novo) ganha orçamento novo — sem isso um papel saudável esgotaria o
// orçamento da sessão depois de poucas rodadas. Depois registra a meta do tick (se houver), com o
// orçamento do papel (budget::role_budget_for, teto 300), e anota o produto do treino em `products`
// (lixo para a venda nas rodadas seguintes; ver WorldState.role_junk).
pub(crate) fn track_role_train(
    budget: &mut crate::brain::budget::GoalBudget, starts: &mut Vec<(String, String, i32)>,
    products: &mut Vec<String>, skills: &crate::models::Skills, goal: Option<&crate::brain::utility::RoleTrainGoal>, tick: usize,
) {
    starts.retain(|(key, skill, target)| {
        let reached = skills.level(skill) >= *target;
        if reached { budget.forget_owned(|k| k == key); }
        !reached
    });
    if let Some(rg) = goal {
        let key = rg.key();
        if !starts.iter().any(|(k, _, _)| *k == key) {
            starts.push((key.clone(), rg.skill.clone(), rg.target_level));
        }
        budget.observe_with_budget(&key, rg.effort(), tick, crate::brain::budget::role_budget_for(rg.effort()));
        if let Some(p) = rg.product() && !products.iter().any(|x| x == p) {
            products.push(p.to_string());
        }
    }
}

pub async fn live_loop<C: ActionClient + DataClient>(client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile, max_ticks: Option<usize>) -> crate::supervisor::RunEnd {
    live_loop_shared(client, name, knowledge, profile, max_ticks, &crate::brain::account::AccountHandle::new()).await
}

// Versão do supervisor: `account` vem de `main` (criado 1x por processo, fora da closure
// reiniciável) e é o MESMO para todos os personagens — banco, ordens, snapshot do mercado,
// teto diário e reserva são da conta, e sobrevivem aos reinícios.
pub async fn live_loop_shared<C: ActionClient + DataClient>(
    client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile,
    max_ticks: Option<usize>, account: &crate::brain::account::AccountHandle,
) -> crate::supervisor::RunEnd {
    live_loop_with_clock_shared(client, name, knowledge, profile, max_ticks, &chrono::Utc::now, account).await.end
}

// PERF: o corpo do loop é uma máquina de estados enorme; passado por valor pelas camadas de
// escopo, o debug o copia na pilha a cada uma e estoura os 2 MB de uma thread. `Box::pin` o põe
// no heap uma vez por execução (uma alocação por partida; nada no caminho quente).
// Versão de `main` (slice 5, Task 5): como `live_loop_shared`, com a flag de parada cooperativa
// do processo. Ligada → o loop sai no PRÓXIMO limite de tick (o passo em curso, inclusive uma
// compra/venda, completa e é lançado no livro), loga o resumo e devolve Finished.
pub async fn live_loop_until<C: ActionClient + DataClient>(
    client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile,
    max_ticks: Option<usize>, account: &crate::brain::account::AccountHandle, stop: &std::sync::atomic::AtomicBool,
) -> crate::supervisor::RunEnd {
    crate::telemetry::scope(account.telemetry().clone(), name,
        Box::pin(live_loop_body(client, name, knowledge, profile, max_ticks, &chrono::Utc::now, account, stop)).instrument(crate::logging::character_span(name))).await.end
}

// Flag que nunca liga: REPL e testes antigos (sem parada externa).
static NEVER_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn live_loop_with_clock_stop<C: ActionClient + DataClient>(
    client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile,
    max_ticks: Option<usize>, clock: &(dyn Fn() -> chrono::DateTime<chrono::Utc> + Sync),
    account: &crate::brain::account::AccountHandle, stop: &std::sync::atomic::AtomicBool,
) -> LoopOutcome {
    crate::telemetry::scope(account.telemetry().clone(), name,
        Box::pin(live_loop_body(client, name, knowledge, profile, max_ticks, clock, account, stop)).instrument(crate::logging::character_span(name))).await
}

// Resultado do loop: como terminou + o gasto do dia ao sair (observabilidade dos testes; o
// live_loop de produção o descarta — o resumo final já está no log).
pub(crate) struct LoopOutcome {
    pub(crate) end: crate::supervisor::RunEnd,
    // Só os testes leem o gasto (o binário usa só `end`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) spent: i32,
}

// Corpo do live_loop com o relógio injetado. O relógio é `+ Sync` para o future ser `Send`
// (o `&dyn Fn` fica vivo através dos `.await`; sem Sync o supervisor não poderia dar spawn).
// Só testes (relógio fixo, conta nova por chamada).
#[cfg(test)]
pub(crate) async fn live_loop_with_clock<C: ActionClient + DataClient>(
    client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile,
    max_ticks: Option<usize>, clock: &(dyn Fn() -> chrono::DateTime<chrono::Utc> + Sync),
) -> LoopOutcome {
    live_loop_with_clock_shared(client, name, knowledge, profile, max_ticks, clock, &crate::brain::account::AccountHandle::new()).await
}

pub(crate) async fn live_loop_with_clock_shared<C: ActionClient + DataClient>(
    client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile,
    max_ticks: Option<usize>, clock: &(dyn Fn() -> chrono::DateTime<chrono::Utc> + Sync),
    account: &crate::brain::account::AccountHandle,
) -> LoopOutcome {
    crate::telemetry::scope(account.telemetry().clone(), name,
        Box::pin(live_loop_body(client, name, knowledge, profile, max_ticks, clock, account, &NEVER_STOP)).instrument(crate::logging::character_span(name))).await
}

const STUCK_NO_STEP: &str = "sem passo possível";

/// Passos de prova que falharam nesta execução antes de o personagem desistir dela (sem isto um
/// erro permanente viraria tentativa sem fim).
const PROOF_MAX_FAILURES: u32 = 3;

// O contexto de uma decisão, tirado do personagem no momento em que ela é tomada.
fn decision_of(c: &crate::models::Character, tick: usize, source: DecisionSource, label: String) -> DecisionView {
    DecisionView {
        tick: tick as u32,
        source,
        label,
        hp: c.hp,
        max_hp: c.max_hp,
        // A mesma conta do Deposit: com os 20 slots ocupados a mochila está cheia.
        bag_used: c.room_count() as i32,
        bag_max: c.inventory_max_items,
        x: c.x,
        y: c.y,
        ..Default::default()
    }
}

// Um tick que não manda ação nenhuma ainda aparece no histórico, com o motivo (chave fixa que a
// UI traduz) e o que foi pontuado: a espera vem depois da disputa.
#[allow(clippy::too_many_arguments)]
fn record_wait(
    telemetry: &crate::telemetry::Telemetry,
    name: &str,
    c: &crate::models::Character,
    tick: usize,
    reason: &str,
    mut options: Vec<OptionView>,
    chain: Vec<ChainNode>,
) {
    if !telemetry.is_enabled() {
        return;
    }
    // Nada foi executado: a vencedora (se houve) continua marcada; sem vencedora, nenhuma.
    if reason == "idle" {
        options.iter_mut().for_each(|o| o.chosen = false);
    }
    let mut view = DecisionView { options, chain, ..decision_of(c, tick, DecisionSource::Wait, reason.to_string()) };
    view.outcome = Some(DecisionOutcome { ok: false, message: None });
    telemetry.decision(name, view);
}

// Resultado de um passo: fecha o passo na tela e a decisão no histórico.
/// Um registro por ação executada, só no JSON (o texto já tem a linha da decisão).
/// `duration_ms` vai do envio ao resultado final: inclui o cooldown e os retries do executor.
fn log_action<T>(tick: usize, step: &crate::brain::step::Step, started: tokio::time::Instant, result: &Result<T, crate::client::GameError>) {
    let action = crate::brain::step::action_name(step);
    // PERF: `as_millis` devolve u128; o corte para u64 só importaria depois de milhões de anos.
    let duration_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(_) => tracing::info!(
            target: crate::logging::ACTION_TARGET,
            event = "action", tick, action, ok = true, duration_ms, "ação {action}"
        ),
        Err(e) => tracing::warn!(
            target: crate::logging::ACTION_TARGET,
            event = "action", tick, action, ok = false, duration_ms,
            error_code = crate::telemetry::convert::error_code(e), error = %e, "ação {action} falhou"
        ),
    }
}

// O alvo do passo para o histórico. Luta e coleta: o monstro/recurso desenhado no tile do
// personagem ANTES do envio (uma derrota o teleporta). Craft e reciclagem: o item.
fn history_target(knowledge: &Knowledge, before: &crate::models::Character, step: &crate::brain::step::Step) -> Option<String> {
    use crate::brain::step::Step;
    let kind = match step {
        Step::Fight => "monster",
        Step::Gather => "resource",
        Step::Craft { code } | Step::Recycle { code, .. } => return Some(code.clone()),
        _ => return None,
    };
    // PERF: `tile` devolve cópia (skin + conteúdo); 1 por luta/coleta, só com o histórico ativo.
    let content = knowledge.scenery().tile(&before.layer, before.x, before.y)?.content?;
    (content.kind == kind).then_some(content.code)
}

// Uma ação e, no sucesso, os níveis que ela deixou. Passo sem ação no servidor não entra.
fn record_step(
    history: &crate::history::History,
    name: &str,
    step: &crate::brain::step::Step,
    target: Option<String>,
    started: tokio::time::Instant,
    result: &Result<crate::brain::executor::StepOutcome, crate::client::GameError>,
) {
    // PERF: sem histórico ativo, nada é montado.
    if !history.enabled() || result.as_ref().is_ok_and(|o| !o.acted) {
        return;
    }
    let at_ms = chrono::Utc::now().timestamp_millis();
    let outcome = result.as_ref().ok();
    let gain = outcome.map(|o| &o.gain);
    history.record(crate::history::Record::Action(crate::history::ActionRecord {
        at_ms,
        character: name.to_string(),
        kind: crate::brain::step::action_name(step),
        target,
        ok: result.is_ok(),
        error_code: result.as_ref().err().and_then(crate::telemetry::convert::error_code),
        xp: gain.and_then(|g| g.xp),
        gold: gain.and_then(|g| g.gold),
        duration_ms: started.elapsed().as_millis() as u64,
        // PERF: clona os itens porque o `outcome` segue vivo no laço.
        items: gain.map(|g| g.items.clone()).unwrap_or_default(),
    }));
    if let Some(o) = outcome {
        record_levels(history, name, &o.character);
    }
}

fn record_levels(history: &crate::history::History, name: &str, character: &crate::models::Character) {
    if history.enabled() {
        history.record(crate::history::Record::Levels {
            at_ms: chrono::Utc::now().timestamp_millis(),
            character: name.to_string(),
            levels: crate::history::Levels::of(character),
        });
    }
}

// Passo concluído: o ÚNICO lugar que repassa o resultado ao log, à telemetria e ao histórico.
#[allow(clippy::too_many_arguments)]
fn step_done(
    tick: usize,
    name: &str,
    step: &crate::brain::step::Step,
    started: tokio::time::Instant,
    result: &Result<crate::brain::executor::StepOutcome, crate::client::GameError>,
    telemetry: &crate::telemetry::Telemetry,
    decision: Option<f64>,
    history: &crate::history::History,
    target: Option<String>,
) {
    log_action(tick, step, started, result);
    report_step(telemetry, name, decision, result);
    record_step(history, name, step, target, started, result);
}

fn report_step<T>(telemetry: &crate::telemetry::Telemetry, name: &str, decision: Option<f64>, result: &Result<T, crate::client::GameError>) {
    if !telemetry.is_enabled() {
        return;
    }
    let (ok, code, message) = match result {
        Ok(_) => (true, None, None),
        Err(e) => (false, crate::telemetry::convert::error_code(e), Some(e.to_string())),
    };
    telemetry.step_finished(name, ok, code, message.clone());
    if let Some(id) = decision {
        telemetry.decision_finished(name, id, DecisionOutcome { ok, message });
    }
}

// Dorme `total`, acordando cedo em parada externa ou pausa deste personagem.
// Devolve true se interrompido (parada ou pausa); false se o tempo venceu inteiro.
// PERF: acorda a cada ≤ 500 ms e toma o lock da conta para ler a pausa; um `watch` por personagem
// evitaria o polling, mas só roda em esperas ociosas — irrelevante frente ao cooldown.
async fn sleep_loop_wait(
    total: std::time::Duration,
    name: &str,
    account: &crate::brain::account::AccountHandle,
    stop: &std::sync::atomic::AtomicBool,
) -> bool {
    let pause_notify = account.pause_notify();
    let is_paused = |who: String| async move { account.is_paused(&who).await };
    !matches!(
        crate::supervisor::sleep_unless_stopped_or_paused(total, name, &is_paused, &pause_notify, stop).await,
        crate::supervisor::SleepEnd::Elapsed
    )
}

// Espera de recusa de meta fixada: como `sleep_loop_wait` (parada/pausa acordam), mas também
// acaba assim que o controle DESTE personagem muda (pin/unpin/skip/auto) em relação a `seen_gen`.
// Devolve true se acordou por mudança de controle. Sem wakeup perdido: o `notified` é habilitado
// ANTES de reler a geração, e o comando sobe a geração antes de notificar. Notificação sem
// mudança (outro personagem) só relê e volta a dormir o que falta.
// PERF: um lock da conta por notificação (rara, só comandos do operador).
async fn wait_pinned_refusal(
    total: std::time::Duration, name: &str, account: &crate::brain::account::AccountHandle,
    stop: &std::sync::atomic::AtomicBool, seen_gen: u64,
) -> bool {
    let notify = account.control_notify_handle();
    let deadline = tokio::time::Instant::now() + total;
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if account.with(|a| a.control_gen(name)).await != seen_gen {
            return true;
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        tokio::select! {
            _ = sleep_loop_wait(left, name, account, stop) => return false,
            _ = &mut notified => {}
        }
    }
}

// Publica motivo de travamento de uma meta fixada na telemetria e loga UMA vez por mudança de motivo.
// PERF: o chamador aloca a String do motivo a cada tick travado, mesmo sem mudança; comparar antes
// de formatar evitaria, mas são poucos bytes num caminho frio.
fn report_stuck(
    telemetry: &crate::telemetry::Telemetry,
    name: &str,
    stuck_reason: &mut Option<String>,
    tick: usize,
    key: &str,
    reason: String,
) {
    if stuck_reason.as_deref() != Some(reason.as_str()) {
        tracing::warn!(event = "goal", tick = tick + 1, goal = %key, reason = %reason, "[{}] meta fixada {} travada: {}", tick + 1, key, reason);
        *stuck_reason = Some(reason.clone());
        telemetry.character_stuck(name, Some(reason));
    }
}

// Limpa o indicador de travamento da meta fixada (só toma o lock da telemetria se estava marcado).
fn clear_stuck(
    telemetry: &crate::telemetry::Telemetry,
    name: &str,
    stuck_reason: &mut Option<String>,
) {
    if stuck_reason.take().is_some() {
        telemetry.character_stuck(name, None);
    }
}

#[allow(clippy::too_many_arguments)]
async fn live_loop_body<C: ActionClient + DataClient>(
    client: &C, name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile,
    max_ticks: Option<usize>, clock: &(dyn Fn() -> chrono::DateTime<chrono::Utc> + Sync),
    account: &crate::brain::account::AccountHandle, stop: &std::sync::atomic::AtomicBool,
) -> LoopOutcome {
    let mut character = match crate::game::status(client, name).await {
        Ok(c) => c,
        // Personagem não existe (498: nome errado/apagado): 1 linha e para de vez — reiniciar 5× não
        // muda nada (review final, item 4).
        Err(crate::client::GameError::CharacterNotFound) => {
            tracing::error!(event = "live", "live: personagem não existe na conta — parado de vez (confira ARTIFACTSMMO_CHARACTERS)");
            return LoopOutcome { end: crate::supervisor::RunEnd::NotFound, spent: 0 };
        }
        Err(e) => {
            tracing::warn!(event = "live", error = %e, "live: erro lendo estado inicial: {}", e);
            // Erro (rede/API) antes do 1º tick: parada reiniciável — o supervisor tenta de novo.
            return LoopOutcome { end: crate::supervisor::RunEnd::Stopped, spent: 0 };
        }
    };
    let history = account.history();
    record_levels(&history, name, &character);
    // Economia (slice 4): snapshot do mercado, ordens próprias, gasto do dia, skip-list de
    // mercado. Desligada sem conta conhecida (não daria para excluir as ordens próprias) ou sem
    // tile de GE/NPC no mapa — aí a L1 é exatamente a da slice 3 (market None). A parte de CONTA
    // (slice 5) vem de `account`, compartilhada com os outros personagens.
    let mut economy = crate::brain::economy::Economy::attach(knowledge, &character.account, account, name).await;
    if !economy.enabled() && (knowledge.ge_tile().is_some() || !knowledge.npc_tiles().is_empty()) {
        tracing::warn!(event = "economy", "economia: desligada — conta do personagem desconhecida (campo `account` vazio)");
    }
    // Meta de gear do tick anterior: escolhe de quais itens ler histórico no próximo refresh.
    let mut prev_goal: Option<String> = None;
    let mut tick: usize = 0;
    let mut counts = StepCounts::default();
    let mut idle_attempts: u32 = 0;
    let mut consecutive_failures: u32 = 0;
    // (code, slot) cujo equip a API recusou ("" = unequip recusado): não re-oferecer.
    let mut skip_equip: Vec<(String, crate::gear::Slot)> = Vec::new();
    // Banco inteiro (cache) para o pool de gear. None = nunca lido / precisa reler.
    // PERF: 1 GET paginado (banco inteiro, sem filtro) no máx. a cada BANK_GEAR_REFRESH_TICKS
    // ticks ou logo após Deposit/Withdraw — em vez de 1 GET por código de gear candidato
    // (dezenas por tick). Só lemos se há monstro E banco conhecidos: sem monstro, gear não
    // muda nenhuma decisão. O cache pode ficar velho por fora (outro cliente mexendo no
    // banco): no pior caso um Withdraw falha e cai no caminho normal de falha.
    // (slice 5, Task 5 fix) O banco inteiro agora é um snapshot da CONTA (AccountState): 1 leitura
    // por BANK_SNAPSHOT_TICKS da conta para todos os personagens, sujo em qualquer depósito/saque.
    // Códigos cujo saque de gear falhou (code, tick): ficam fora do pool por
    // BANK_GEAR_REFRESH_TICKS ticks, para o mesmo plano não ser repetido em seguida.
    let mut skip_withdraw: Vec<(String, usize)> = Vec::new();
    // Metas de gear (código do ITEM) cujo passo GearCraft/GearGather/GearWithdraw/Train falhou. Política:
    // recusa de regra (is_gear_refusal: 478 itens faltando, 493 skill, 404/422/496...) → fora
    // pela sessão inteira (repetir não muda nada); erro transitório do servidor
    // (is_transient_server: 5xx, rede, rate limit/cooldown esgotados) → a meta FICA e o passo
    // se repete no próximo tick (só conta strike no circuit-breaker); outro erro de estado
    // (tile, inventário cheio...) → fora por BANK_GEAR_REFRESH_TICKS ticks bem-sucedidos (mesma
    // janela do skip_withdraw), depois volta a ser considerada. Passos que DÃO CERTO sem progresso
    // são limitados pelo orçamento de ações por meta (`budget`, abaixo): estourou → sessão.
    let mut skip_gear_session: Vec<String> = Vec::new();
    let mut skip_gear_window: Vec<(String, usize)> = Vec::new();
    // Luta de prova de um efeito de combate em andamento (ver brain::proof). Uma reserva que
    // tenha ficado deste personagem numa execução anterior é solta.
    let mut proving: Option<crate::brain::proof::ProofPlan> = None;
    let mut proof_failures: u32 = 0;
    for effect in [crate::world::effects::CombatEffect::Barrier, crate::world::effects::CombatEffect::Poison] {
        knowledge.effects().release(effect, name);
    }
    // Lutas PERDIDAS (monstro, gear_signature): o simulador previu vitória e errou. A L1 exclui
    // o par enquanto o equipamento vestido tiver a mesma assinatura (ver WorldState.lost_fights).
    // Só cresce por derrota real (1 por luta), então fica minúscula; sem limpeza explícita.
    let mut lost: Vec<(String, u64)> = Vec::new();
    let gear_matters = knowledge.nearest_bank((0, 0)).is_some()
        && !knowledge.monsters_by_priority((0, 0)).is_empty();
    // Última descrição da meta de gear logada: só loga quando muda (observabilidade sem spam).
    let mut last_goal = String::new();
    // Orçamento de ações por meta de gear (G1, ver brain::budget): um passo de gear que dá certo
    // sem progredir nunca cai no skip-list; o orçamento tira a meta pela sessão ao estourar.
    let mut budget = crate::brain::budget::GoalBudget::new();
    // Treino de papel (slice 5): o MESMO GoalBudget, chave role-train:<skill>. O alvo é reavaliado
    // a cada tick (nível atual + ROLE_TRAIN_STEP), então a entrada do orçamento fica presa ao alvo
    // do INÍCIO (aqui): alcançado, ela é esquecida e a próxima rodada ganha orçamento novo. Sem
    // isso um papel saudável esgotaria o orçamento da sessão inteira depois de ~2 rodadas.
    let mut role_train_start: Vec<(String, String, i32)> = Vec::new(); // (chave, skill, alvo inicial)
    // Produtos de treino de papel desta sessão (lixo para a venda; ver WorldState.role_junk).
    // PERF: Vec com busca linear — um punhado de códigos por sessão.
    let mut role_products: Vec<String> = Vec::new();
    // Quadro de pedidos (slice 5, Task 4). Papel produtor (Crafter/Miner/Woodcutter) atende pedidos
    // de outros; qualquer um pode pedir. Itens que ESTE produtor não deve mais pegar: sessão (recusa,
    // orçamento estourado, claim que ficou velho) e janela (outro erro de estado).
    let produces = profile.role().produces();
    let mut skip_fulfill_session: Vec<String> = Vec::new();
    let mut skip_fulfill_window: Vec<(String, usize)> = Vec::new();
    // Pedidos MEUS já vistos prontos (forçam 1 releitura do banco: o item está lá).
    let mut seen_ready: Vec<crate::brain::account::RequestId> = Vec::new();
    // Claim que eu segurava no fim do tick anterior: sumiu sem eu entregar/largar → perdi (velho,
    // expirado por quem rodou o `expire`) e o item vai ao meu skip da sessão — detectado do lado do
    // PRODUTOR, independe de qual personagem rodou o expire (review, minor 2).
    let mut last_claim: Option<(crate::brain::account::RequestId, String)> = None;
    // Banco cheio (462) no depósito do produto: falhas seguidas e a janela de espera (minor 3).
    let mut deposit_full_fails: u32 = 0;
    let mut deposit_block_until: Option<usize> = None;
    // Ticks seguidos com claim sem passo possível e nada entregue (minor 6).
    let mut stuck_ticks: u32 = 0;
    // Banco cheio (C1): códigos que o banco recusou (462) e o tick — fora do Deposit por uma janela.
    let mut bank_full_window: Vec<(String, usize)> = Vec::new();
    // Varreduras de depósito VAZIAS seguidas (re-check) e a janela em que passos de depósito/staging
    // ficam suprimidos depois de EMPTY_SWEEP_MAX delas.
    let mut empty_sweeps: u32 = 0;
    let mut deposit_suppressed_until: Option<usize> = None;
    // Metas de conquista (slice 6, Task 4): ticks travados seguidos; (chave, restantes) do início do
    // orçamento de cada meta — o progresso medido (restantes menores num plano novo) renova o
    // orçamento, que então só mede ações SEM progresso; e as unidades contadas localmente (usos,
    // reciclagens, compras, vendas, vitórias de kill) ficam na conta (AccountState::goal_units,
    // compartilhadas entre quem tem a mesma meta).
    let mut ach_stuck: u32 = 0;
    let mut ach_starts: Vec<(String, i32)> = Vec::new();
    // Chave+geração da meta contada zerada que já pediu leitura de progresso (1 pedido por geração).
    let mut ach_read_asked: Option<(String, u64)> = None;
    // Último cancelamento de task de monstro: até quando bloqueia outro e a janela do próximo
    // (cresce a cada repetição; ver next_cancel_window).
    let mut cancel_block_until: Option<usize> = None;
    let mut cancel_window: usize = UNBEATABLE_CANCEL_WINDOW;
    // Chave da meta de pré-requisito cujo degrau já pediu replanejamento (1 pedido por degrau).
    let mut ach_reached: Option<String> = None;
    // Telemetria de travamento em meta fixada (Stage 3, Task 4): último motivo publicado e última
    // chave de meta vista — evita spam de log e limpa `CharacterView.stuck` ao progredir/trocar.
    let mut stuck_reason: Option<String> = None;
    let mut last_ach_key: Option<String> = None;
    // Motivo de orçamento esgotado da meta fixada: sobrevive a passos bem-sucedidos (o orçamento é
    // recriado e eles não medem progresso); só cai com progresso medido, troca de meta ou desfixação.
    let mut budget_stuck: Option<String> = None;
    // Recusas seguidas de passo da meta FIXADA (backoff exponencial): zera em passo bem-sucedido,
    // progresso medido ou troca de meta/desfixação.
    let mut pinned_refusals: u32 = 0;
    // Geração do controle deste personagem vista no último tick: mudou → contador zerado.
    let mut seen_control_gen: u64 = account.with(|a| a.control_gen(name)).await;
    // A telemetria sobrevive a reinícios do supervisor e `stuck_reason` não: sem isto, a marca da
    // execução anterior nunca seria limpa.
    account.telemetry().character_stuck(name, None);
    // Como o loop terminou (cada `break` abaixo define o seu).
    let end;

    loop {
        // Limite do tick = único ponto onde a parada externa é olhada: nada fica pela metade (o
        // passo anterior já voltou da API e já foi lançado na economia/quadro).
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            log_summary(&StopReason::Shutdown, tick, &counts, &character, &economy.summary(clock()).await);
            end = crate::supervisor::RunEnd::Finished;
            break;
        }
        // PERF: 1 lock da conta a mais por tick; um AtomicBool por personagem evitaria, sem ganho
        // mensurável num bot limitado por cooldown.
        if account.is_paused(name).await {
            account.release_for_pause(name).await;
            tracing::info!(event = "live", "live: pausado pelo operador — parando no limite do tick");
            end = crate::supervisor::RunEnd::Paused;
            break;
        }
        if let Some(max) = max_ticks
            && tick >= max {
            log_summary(&StopReason::MaxTicks(max), tick, &counts, &character, &economy.summary(clock()).await);
            end = crate::supervisor::RunEnd::Finished;
            break;
        }
        // Luta de prova: passa na frente da L1 enquanto couber a este personagem. Fixado ou
        // pausado pelo operador não é desviado.
        let next_proof = if proof_failures < PROOF_MAX_FAILURES {
            let (held, fleet) = account.proof_context(name, &character).await;
            if held { None } else { crate::brain::proof::proof_for(knowledge, &character, &fleet) }
        } else {
            None
        };
        if let Some(old) = &proving
            && next_proof.as_ref().map(|p| p.effect) != Some(old.effect)
        {
            knowledge.effects().release(old.effect, name);
        }
        proving = next_proof.filter(|p| knowledge.effects().claim(p.effect, name));
        if let Some(plan) = &proving {
            let telemetry = account.telemetry();
            let step = crate::brain::proof::proof_step(plan, &character);
            let fighting = matches!(step, crate::brain::step::Step::Fight);
            let what = format!("prova de {} contra {}", plan.effect.code(), plan.monster);
            tracing::info!(event = "decision", tick = tick + 1, "[{}] {what} → {:?}", tick + 1, step);
            let mut decision = None;
            if telemetry.is_enabled() {
                let info = crate::telemetry::convert::proof_step_info(tick + 1, &what, &step);
                decision = Some(telemetry.decision(name, decision_of(&character, tick + 1, DecisionSource::Proof, info.label.clone())));
                telemetry.step_started(name, info);
            }
            // A tentativa é contada ANTES do envio: se o processo cair no meio, não se repete. E a
            // luta não passa pelo executor que retenta — um erro de rede viraria 2ª luta.
            let target = history.enabled().then(|| history_target(knowledge, &character, &step)).flatten();
            let started = tokio::time::Instant::now();
            let result = if fighting {
                knowledge.effects().mark_attempted(plan.effect);
                crate::brain::executor::execute_step_outcome(client, name, &step).await
            } else {
                crate::brain::executor::execute_step_resilient_outcome(client, name, &step).await
            };
            step_done(tick + 1, name, &step, started, &result, telemetry, decision, &history, target);
            match result {
                Ok(outcome) => {
                    if let Some(fight) = &outcome.fight {
                        crate::world::judge::apply_fight(knowledge, &character, fight, &crate::world::judge::effects_log_dir());
                    }
                    // Prova perdida: como qualquer derrota, a L1 não volta a este monstro com este
                    // equipamento (o efeito pode ter acabado de virar confiável).
                    if outcome.fight_won == Some(false) {
                        let sig = crate::gear::gear_signature(&outcome.character.loadout());
                        if !lost.iter().any(|(m, g)| *m == plan.monster && *g == sig) {
                            lost.push((plan.monster.clone(), sig));
                        }
                    }
                    character = outcome.character;
                    counts.record(&step);
                    tick += 1;
                    if !outcome.acted {
                        sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
                    }
                }
                Err(e) => {
                    if fighting && crate::brain::proof::fight_was_rejected(&e) {
                        knowledge.effects().clear_attempted(plan.effect);
                    }
                    proof_failures += 1;
                    knowledge.effects().release(plan.effect, name);
                    tracing::warn!(event = "decision", tick = tick + 1, error = %e, "[{}] {what} ✗ ({proof_failures}/{PROOF_MAX_FAILURES}) — {e}", tick + 1);
                    tick += 1;
                    sleep_loop_wait(std::time::Duration::from_secs(FAIL_BACKOFF_SECS), name, account, stop).await;
                    if let Ok(c) = crate::game::status(client, name).await {
                        character = c;
                    }
                }
            }
            continue;
        }
        // Quadro de pedidos: TTLs, registro deste personagem como produtor (ou não) e a vista dele
        // neste tick — tudo numa closure síncrona (o lock nunca atravessa um .await). Unidade de
        // tempo do quadro = tick da CONTA (ver brain::account). Com 1 personagem a vista é vazia.
        let skills_now = character.skills();
        let last_id = last_claim.as_ref().map(|(id, _)| *id);
        let (mut board, board_events, acct_now, reserved, last_now) = account.with(|a| {
            let now = a.observe_tick(name, tick) as u64;
            // Planejador (slice 6): o estado deste personagem para o plano compartilhado da conta.
            // PERF: 1 clone de Character (inventário ~dezenas de slots) por tick sob o lock; cold path.
            a.publish_character(&character);
            let ev = a.requests.expire(now);
            a.requests.register(name, produces, skills_now);
            let reserved = a.requests.reservations_against(name);
            let last_now = last_id.and_then(|id| a.requests.get(id).cloned());
            (a.requests.view(name, now), ev, now, reserved, last_now)
        }).await;
        // UI: o mesmo estado que o planejador acabou de receber, com o nome da SPEC (`name`, o
        // mesmo com que a telemetria conhece o personagem), não o `character.name` da API.
        // PERF: a vista (skills, equipamento) só é montada com a telemetria ligada.
        let telemetry = account.telemetry();
        if telemetry.is_enabled() {
            let mut view = crate::telemetry::convert::character_view(&character);
            view.name = name.to_string();
            telemetry.character(view);
        }
        for ev in &board_events {
            match ev {
                crate::brain::account::BoardEvent::Expired { id, item, requester, was_ready } => tracing::info!(event = "board", tick = tick + 1, request_id = id, item = %item, 
                    "[{}] quadro: pedido {} ({} de {}) expirou{}", tick + 1, id, item, requester,
                    if *was_ready { " pronto e não sacado — reserva largada" } else { " sem ficar pronto" }),
                crate::brain::account::BoardEvent::ClaimReleased { id, item, by } =>
                    tracing::info!(event = "board", tick = tick + 1, request_id = id, item = %item, "[{}] quadro: claim de {} no pedido {} ({}) sem progresso — liberado", tick + 1, by, id, item),
            }
        }
        // Perdi o claim (não pego de novo nesta sessão: pegaria/largaria em ciclo, travando o pedido).
        if let Some(item) = claim_lost(last_claim.as_ref(), board.claim.as_ref(), last_now.as_ref()) {
            tracing::warn!(event = "board", tick = tick + 1, item = %item, "[{}] quadro: perdi o claim de {} — fora pela sessão", tick + 1, item);
            if !skip_fulfill_session.contains(&item) { skip_fulfill_session.push(item.clone()); }
            { let it = item.clone(); account.with(|a| a.requests.note_skip(&it, name, None)).await; }
            deposit_full_fails = 0;
            deposit_block_until = None;
        }
        last_claim = board.claim.as_ref().map(|r| (r.id, r.item.clone()));
        board.deposit_blocked = deposit_block_until.is_some_and(|t| tick < t);
        if let Some(r) = board.mine.iter().find(|r| r.is_ready() && !seen_ready.contains(&r.id)) {
            seen_ready.push(r.id);
            account.with(|a| a.invalidate_bank_items()).await; // o item pedido chegou ao banco: relê já
        }

        // Pré-checagem PURA (sem I/O): só busca bank_items se realmente falta
        // material — evita 1+ request de rede por tick na maioria dos ticks
        // (memória de projeto: rede é o custo real, CPU entre ações é de graça).
        let deficit = knowledge.recipe(crate::brain::utility::CRAFT_TARGET)
            .map(|r| crate::brain::utility::recipe_deficit(r, &character.inventory))
            .unwrap_or_default();

        // Banco do snapshot da CONTA (compartilhado): o déficit do CRAFT_TARGET e o pool de gear
        // saem da mesma leitura — N personagens não multiplicam leituras (antes: 1 GET por código
        // de déficit por tick, por personagem, + o banco inteiro a cada 20 ticks de cada um).
        let bank_all: Vec<crate::models::ItemStack> = if gear_matters || !deficit.is_empty() {
            account.bank_items_snapshot(client, name, tick).await
        } else {
            Vec::new()
        };
        let bank_items_raw: Vec<crate::models::ItemStack> = bank_all.iter()
            .filter(|b| deficit.iter().any(|(c, _)| *c == b.code))
            .cloned().collect();
        // Reservas de OUTROS personagens não existem para mim (nem no caminho legado do CRAFT_TARGET).
        let bank_items = crate::brain::requests::bank_minus_reserved(&bank_items_raw, &reserved);

        // O mesmo cache alimenta a meta de gear e o resolvedor (WorldState.bank_all): uma meta
        // de gear só existe com monstro conhecido (best_gear_goal avalia contra monstros) e
        // banco só serve se há banco no mapa — exatamente `gear_matters`, então não há leitura
        // extra: o snapshot da conta (1 GET por BANK_SNAPSHOT_TICKS da conta, ou após depósito/saque).
        let bank_gear: Vec<crate::models::ItemStack> = if gear_matters { bank_all } else { Vec::new() };
        let loadout = character.loadout();
        skip_withdraw.retain(|(_, t)| tick < t + BANK_GEAR_REFRESH_TICKS);
        // PERF: clona o cache do banco por tick (dezenas de ItemStack) só para filtrar; cold path.
        let bank_unreserved: Vec<crate::models::ItemStack> = bank_gear.iter()
            .filter(|b| !skip_withdraw.iter().any(|(c, _)| *c == b.code))
            .cloned().collect();
        // Banco visto por este personagem: sem as reservas dos outros (resolvedor, pool de gear,
        // treino e EquipLoadout nunca consomem um item reservado para outro).
        let bank_for_pool = crate::brain::requests::bank_minus_reserved(&bank_unreserved, &reserved);
        // Produtor sem claim: escolhe TENTATIVAMENTE um pedido (o claim só vale se a L1 decidir
        // atendê-lo neste tick — reivindicar e não agir só travaria o pedido para os outros).
        skip_fulfill_window.retain(|(_, t)| tick < t + BANK_GEAR_REFRESH_TICKS);
        let mut tentative: Option<(crate::brain::account::RequestId, f64)> = None;
        if produces && board.claim.is_none() {
            let skip: Vec<String> = skip_fulfill_session.iter().cloned().chain(skip_fulfill_window.iter().map(|(c, _)| c.clone())).collect();
            if let Some((id, e)) = crate::brain::requests::pick_request_with_effort(&board.open, name, &skills_now, &bank_for_pool,
                knowledge, crate::brain::requests::FULFILL_MAX_EFFORT_ACTIONS, &skip)
            {
                board.claim = board.open.iter().find(|r| r.id == id).cloned();
                tentative = Some((id, e));
            }
        }
        let mut gear_pool = crate::brain::loadout::build_pool(knowledge, &character, &bank_for_pool);
        // O produto do pedido que eu atendo não é MEU gear (senão o EquipLoadout o vestiria).
        if let Some(r) = &board.claim {
            gear_pool.items.retain(|(c, _, src)| *c != r.item || *src == crate::brain::loadout::Source::Worn);
        }
        let base = character.base_stats(&|code| knowledge.item(code));
        skip_gear_window.retain(|(_, t)| tick < t + BANK_GEAR_REFRESH_TICKS);
        // PERF: junta as duas listas por tick (poucas Strings); cold path.
        let skip_gear: Vec<String> = skip_gear_session.iter().cloned()
            .chain(skip_gear_window.iter().map(|(c, _)| c.clone())).collect();

        // Mercado: lê o que estiver vencido (cadência em brain::economy; falha mantém o snapshot).
        let wanted = crate::brain::economy::history_wanted(knowledge, prev_goal.as_deref(), &character.inventory);
        economy.refresh(client, tick, &wanted).await;
        // Conquistas (slice 6): progresso da CONTA, 1 leitura por período para todos os
        // personagens; com progresso novo (ou uma meta pulada), UM personagem refaz o plano de
        // metas de todos (fora do lock).
        account.refresh_achievements(client, name, tick, &character.account).await;
        account.refresh_plan(knowledge, name, tick).await;
        // Meta de conquista deste personagem (None: sem meta, sem dados ou pulada agora).
        let (assigned, control_gen) = account.with(|a| (a.goal_for(name, acct_now), a.control_gen(name))).await;
        if control_gen != seen_control_gen {
            // Operador mexeu no controle deste personagem: tentativa nova começa do backoff mínimo.
            seen_control_gen = control_gen;
            pinned_refusals = 0;
        }
        let ach_key = assigned.as_ref().map(|g| crate::planner::goal_key(&g.goal));
        // Troca de meta, desfixação ou saída da meta → limpa travamento anterior.
        let pinned_now = assigned.as_ref().is_some_and(|g| g.pinned);
        if ach_key != last_ach_key || !pinned_now {
            clear_stuck(telemetry, name, &mut stuck_reason);
            budget_stuck = None;
            pinned_refusals = 0;
            if ach_key != last_ach_key {
                ach_stuck = 0;
            }
            last_ach_key = ach_key.clone();
        }
        let ach_units = match (&assigned, &ach_key) {
            (Some(g), Some(key)) => account.with(|a| a.goal_units(key, g.generation)).await,
            _ => 0,
        };
        if let (Some(g), Some(key)) = (&assigned, &ach_key) {
            match ach_starts.iter_mut().find(|(k, _)| k == key) {
                Some(e) if g.remaining < e.1 => {
                    budget.forget_owned(|k| k == key);
                    e.1 = g.remaining;
                    clear_stuck(telemetry, name, &mut stuck_reason);
                    budget_stuck = None;
                    pinned_refusals = 0;
                }
                Some(_) => {}
                None => ach_starts.push((key.clone(), g.remaining)),
            }
            budget.observe_with_budget(key, g.seconds / crate::brain::budget::ACH_SECONDS_PER_ACTION, tick,
                crate::brain::budget::ach_budget_for(g.seconds));
        }
        let ach_view = assigned.as_ref().map(|g| crate::brain::achieve::GoalView {
            goal: &g.goal, remaining: g.remaining - ach_units, pinned: g.pinned,
        });
        let spent_today = economy.spent_today(clock()).await;
        // UI: meta deste personagem (None sem meta) e a conta, publicadas sob o lock da conta.
        // Um lock a mais por tick, só ligada.
        account.publish_views(name, assigned.as_ref(), ach_units, &character.account, clock()).await;
        let stale = economy.stale_order(tick);
        let recent = economy.recently_bought(tick);
        let blocked = economy.buy_blocked(&character.inventory, tick);

        bank_full_window.retain(|(_, t)| tick < t + BANK_FULL_WINDOW_TICKS);
        // PERF: poucos códigos por janela; clone por tick.
        let mut bank_full_codes: Vec<String> = bank_full_window.iter().map(|(c, _)| c.clone()).collect();
        // Depósito suprimido (3 varreduras vazias seguidas): para a L1, nada da mochila cabe no banco
        // — nem Deposit nem staging pontuam/são emitidos até a janela passar.
        if deposit_suppressed_until.is_some_and(|t| tick < t) {
            for x in character.inventory.iter().filter(|x| x.quantity > 0 && !x.code.is_empty()) {
                if !bank_full_codes.contains(&x.code) { bank_full_codes.push(x.code.clone()); }
            }
        }
        // Cópia do tick dos produtos de treino (o `state` empresta; track_role_train abaixo anota).
        // PERF: clona um punhado de Strings por tick; cold path.
        let role_junk = role_products.clone();
        // Snapshot puro que a L1 lê.
        let state = crate::brain::utility::WorldState {
            hp: character.hp,
            max_hp: character.max_hp,
            level: character.level,
            pos: (character.x, character.y),
            // Slots esgotados contam como mochila cheia (Task 6, slice 6: 497 em saque/compra).
            inv_count: character.room_count(),
            inv_max: character.inventory_max_items.max(0) as u32,
            stats: character.combat_stats(),
            knowledge,
            inventory: &character.inventory,
            bank_items: &bank_items,
            bank_all: &bank_for_pool,
            task: character.active_task(),
            profile,
            loadout: &loadout,
            gear_pool: &gear_pool,
            base,
            skip_equip: &skip_equip,
            skills: character.skills(),
            skill_xp: character.skill_xp(),
            skip_gear: &skip_gear,
            lost_fights: &lost,
            // Economia: None (desligada / nunca leu) → L1 da slice 3 exata.
            market: economy.market(),
            // Riqueza total (mão + banco): a reserva vale sobre ela. Economia desligada → banco 0.
            gold: character.gold.saturating_add(economy.bank_for_wealth()),
            hand_gold: character.gold,
            bought_cost: economy.bought_cost(),
            role_junk: &role_junk,
            board: Some(&board),
            bank_full_codes: &bank_full_codes,
            spent_today,
            own_orders: economy.own_orders(),
            stale_order: stale.as_deref(),
            recently_bought: &recent,
            buy_blocked: &blocked,
            achievement: ach_view,
            task_cancel_ok: !cancel_block_until.is_some_and(|t| tick < t),
        };
        // Meta travada (sem passo nem com HP cheio e mochila vazia; o equip não resolve) por
        // ACH_STUCK_TICKS ticks → pulada por uma janela (ou marcada `stuck` na telemetria se fixada).
        if let (Some(g), Some(key)) = (&assigned, &ach_key) {
            if crate::brain::achieve::goal_stuck(&state) {
                ach_stuck = ach_stuck.saturating_add(1);
                if ach_stuck >= ACH_STUCK_TICKS {
                    if g.pinned {
                        report_stuck(telemetry, name, &mut stuck_reason, tick, key, STUCK_NO_STEP.to_string());
                    } else {
                        tracing::warn!(event = "goal", tick = tick + 1, goal = %key, "[{}] meta de conquista {} travada há {} ticks (sem passo possível) — pulada por {} ticks da conta",
                            tick + 1, key, ach_stuck, ACH_SKIP_WINDOW);
                        account.with(|a| a.skip_goal(name, g.goal.clone(), acct_now + ACH_SKIP_WINDOW)).await;
                        ach_stuck = 0;
                    }
                }
            } else {
                ach_stuck = 0;
                if stuck_reason.as_deref() == Some(STUCK_NO_STEP) {
                    match (&budget_stuck, &ach_key) {
                        (Some(r), Some(key)) => report_stuck(telemetry, name, &mut stuck_reason, tick, key, r.clone()),
                        _ => clear_stuck(telemetry, name, &mut stuck_reason),
                    }
                }
            }
        } else {
            ach_stuck = 0;
        }
        // Degrau do pré-requisito (nível/skill) alcançado → replaneja já (review final, M2), 1x por
        // degrau: o próximo degrau é uma chave nova (goal_key inclui o alvo). Seguro: o replanejamento
        // sobre o mesmo progresso mantém a contagem local (geração por progresso, I1).
        if let Some(key) = &ach_key
            && crate::brain::achieve::prerequisite_reached(&state)
            && ach_reached.as_deref() != Some(key.as_str())
        {
            ach_reached = Some(key.clone());
            tracing::info!(event = "goal", tick = tick + 1, goal = %key, "[{}] meta de conquista {} alcançada — replanejando", tick + 1, key);
            account.with(|a| a.request_replan()).await;
        }
        // Trabalho contado localmente zerado (Task 6: kill cumprido) → leitura de progresso já, 1x
        // por geração: o plano na geração nova tira a meta (sem esperar o período inteiro).
        if let (Some(key), Some(g)) = (&ach_key, &assigned)
            && crate::brain::achieve::counted_work_done(&state)
            && ach_read_asked.as_ref() != Some(&(key.clone(), g.generation))
        {
            ach_read_asked = Some((key.clone(), g.generation));
            tracing::info!(event = "goal", tick = tick + 1, goal = %key, "[{}] meta de conquista {} cumprida localmente — lendo o progresso", tick + 1, key);
            account.with(|a| a.request_progress_read()).await;
        }
        // Meta de gear do tick, calculada 1x (log, orçamento, skip-list na falha).
        let goal = crate::brain::utility::current_gear_goal(&state);
        // Meta concluída (item possuído: vestido, inventário ou banco) → orçamento esquecido.
        budget.forget_owned(|code| gear_pool.items.iter().any(|(c, q, _)| c == code && *q > 0)
            || crate::gear::Slot::ALL.iter().any(|sl| loadout.get(*sl) == code)
            || bank_gear.iter().any(|b| b.code == code && b.quantity > 0));
        if let Some(g) = &goal {
            budget.observe(&g.item, g.effort, tick);
        }
        // Meta de treino de papel do tick (None para Fighter/Generalist): orçamento + skip-list.
        let role_goal = crate::brain::utility::current_role_train(&state);
        track_role_train(&mut budget, &mut role_train_start, &mut role_products, &character.skills(), role_goal.as_ref(), tick);
        let goal_item = goal.as_ref().map(|g| g.item.clone());
        // Solicitante: a meta bloqueou numa skill de craft que um produtor cobre → posta o nó
        // bloqueado (o quadro deduplica; teto/cooldown recusam e a meta cai no treino de sempre).
        // Meta trocou → pedidos Open da meta anterior saem (Claimed/Ready ficam: expiram sozinhos).
        let wanted = crate::brain::utility::requested_item(&state, goal.as_ref());
        let food = crate::brain::utility::food_request(&state);
        if goal_item != prev_goal {
            // O pedido de comida não depende da meta de gear: fica.
            let keep: Vec<&str> = wanted.iter().chain(&food).map(|(i, _)| i.as_str()).collect();
            let gone = account.with(|a| a.requests.cancel_open_except(name, &keep)).await;
            for r in gone { tracing::info!(event = "board", tick = tick + 1, request_id = r.id, item = %r.item, "[{}] quadro: pedido {} ({}) cancelado — a meta mudou", tick + 1, r.id, r.item); }
        }
        if let Some((item, qty)) = &wanted && board.mine_for(item).is_none() {
            let fighter = profile.role() == crate::brain::profile::Role::Fighter;
            match account.with(|a| a.requests.post_for(item, *qty, name, fighter, acct_now)).await {
                Some(id) => tracing::info!(event = "board", tick = tick + 1, request_id = id, item = %item, "[{}] quadro: pedido {} postado — {}× {} (falta a skill de craft; um produtor da conta faz)", tick + 1, id, qty, item),
                None => tracing::warn!(event = "board", tick = tick + 1, item = %item, "[{}] quadro: pedido de {} recusado (teto/cooldown) — volta ao treino por {} ticks", tick + 1, item, crate::brain::account::REPOST_COOLDOWN_TICKS),
            }
        }
        if let Some((item, qty)) = &food && board.mine_for(item).is_none()
            && let Some(id) = account.with(|a| a.requests.post_for(item, *qty, name, true, acct_now)).await
        {
            tracing::info!(event = "board", tick = tick + 1, request_id = id, item = %item, "[{}] quadro: pedido {} postado — {}× {} (comida acabando; um produtor cozinha)", tick + 1, id, qty, item);
        }
        // Produtor com claim de execução anterior (reinício): orçamento novo pelo esforço de agora.
        if let Some(r) = &board.claim && tentative.is_none() {
            let e = crate::brain::requests::producer_effort(knowledge, &skills_now, &bank_for_pool, &r.item, r.qty,
                crate::brain::requests::FULFILL_MAX_EFFORT_ACTIONS).unwrap_or(crate::brain::requests::FULFILL_MAX_EFFORT_ACTIONS);
            budget.observe_with_budget(&crate::brain::requests::fulfill_key(r.id), e, tick, crate::brain::requests::fulfill_budget_for(e));
        }
        let goal_line = crate::brain::utility::describe_gear_goal(goal.as_ref());
        if goal_line != last_goal {
            tracing::info!(event = "goal", tick = tick + 1, "[{}] {}", tick + 1, goal_line);
            last_goal = goal_line;
        }
        // Claim travado (sem passo possível, nada entregue, sem a espera do 462) por 3 ticks → larga já
        // em vez de segurar o pedido por CLAIM_TTL (minor 6).
        if let Some(r) = state.board.and_then(|b| b.claim.as_ref()).filter(|_| tentative.is_none()) {
            if r.delivered == 0 && !board.deposit_blocked && !crate::brain::utility::fulfill_possible(&state) {
                stuck_ticks += 1;
            } else {
                stuck_ticks = 0;
            }
            if stuck_ticks >= STUCK_CLAIM_TICKS {
                let (id, item) = (r.id, r.item.clone());
                account.with(|a| if a.requests.claim_of(name).is_some_and(|x| x.id == id) { a.requests.release(id) }).await;
                tracing::warn!(event = "board", tick = tick + 1, request_id = id, item = %item, "[{}] quadro: pedido {} ({}) sem passo possível há {} ticks — claim largado, fora pela sessão", tick + 1, id, item, stuck_ticks);
                if !skip_fulfill_session.contains(&item) { skip_fulfill_session.push(item.clone()); }
                { let it = item.clone(); account.with(|a| a.requests.note_skip(&it, name, None)).await; }
                last_claim = None;
                stuck_ticks = 0;
            }
        } else {
            stuck_ticks = 0;
        }
        // Com a UI ligada, a disputa inteira é guardada para a tela de Decisões (a escolha é a mesma).
        let (chosen, options) = if telemetry.is_enabled() {
            let traced = crate::brain::utility::decide_traced(&state);
            let options = crate::brain::trace::options(&traced);
            (traced.chosen, options)
        } else {
            (crate::brain::utility::decide(&state), Vec::new())
        };
        let Some(candidate) = chosen else {
            record_wait(telemetry, name, &character, tick + 1, "idle", options, Vec::new());
            idle_attempts += 1;
            if idle_attempts >= IDLE_MAX_RETRIES {
                log_summary(&StopReason::IdleExhausted, tick, &counts, &character, &economy.summary(clock()).await);
                // Idle ≠ fim: o supervisor dorme IDLE_RESTART e reinicia (o mundo muda).
                end = crate::supervisor::RunEnd::Idle;
                break;
            }
            tracing::info!(event = "live", 
                "live: idle ({}/{}) — reavaliando em {}s",
                idle_attempts, IDLE_MAX_RETRIES, IDLE_RETRY_SECS
            );
            // Espera de idle não é passo: a parada ou pausa a interrompem e saem no topo do laço.
            sleep_loop_wait(std::time::Duration::from_secs(IDLE_RETRY_SECS), name, account, stop).await;
            continue;
        };
        idle_attempts = 0; // reseta: só conta tentativas de idle CONSECUTIVAS
        // Pedido escolhido tentativamente e a L1 decidiu atendê-lo: agora o claim vale (atômico; outro
        // produtor pode ter pego antes — aí nada acontece neste tick e o próximo re-decide).
        if let (crate::brain::utility::Candidate::FulfillRequest { request_id, item, .. }, Some((tid, e))) = (&candidate, tentative)
            && *request_id == tid
        {
            if !account.with(|a| a.requests.claim(tid, name, acct_now)).await {
                tracing::info!(event = "board", tick = tick + 1, request_id = tid, item = %item, "[{}] quadro: pedido {} ({}) já pego por outro produtor", tick + 1, tid, item);
                record_wait(telemetry, name, &character, tick + 1, "claim_taken", options, Vec::new());
                // Sem ação no servidor: pausa de no-op (o próximo tick já não vê o pedido como Open).
                sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
                continue;
            }
            budget.observe_with_budget(&crate::brain::requests::fulfill_key(tid), e, tick, crate::brain::requests::fulfill_budget_for(e));
            last_claim = Some((tid, item.clone()));
            tracing::info!(event = "board", tick = tick + 1, request_id = tid, item = %item, "[{}] quadro: pedido {} ({}) reivindicado (esforço {:.1})", tick + 1, tid, item, e);
        }
        let claim_now = board.claim.clone().filter(|r| tentative.is_none_or(|(tid, _)| tid != r.id || matches!(candidate, crate::brain::utility::Candidate::FulfillRequest { .. })));
        let inv_before = character.inventory.clone();

        let step = crate::brain::utility::next_step(&candidate, &state);
        // A cadeia lê o estado deste tick: calculada aqui, antes de a economia mudar.
        let chain = if telemetry.is_enabled() { crate::brain::trace::chain(&state, &candidate) } else { Vec::new() };
        // `state` empresta o snapshot da economia: daqui em diante só a economia muda (on_*).
        economy.note_goal(goal_item.as_deref());
        prev_goal = goal_item;
        let gold_before = character.gold;
        // Custo planejado da compra (piso da contabilidade se a resposta vier sem total).
        let planned_cost = crate::brain::utility::buy_of(&candidate).map_or(0, |(_, qty, offer)| offer.unit_price.saturating_mul(qty));
        // Código do item de mercado do passo (compra: o item da meta; venda: o do passo) e quanto
        // havia dele antes — para checar se a compra chegou ao inventário (pending items).
        let market_code: Option<String> = match (crate::brain::utility::buy_of(&candidate), &step) {
            (Some((item, _, _)), _) => Some(item.to_string()),
            (_, crate::brain::step::Step::NpcSell { code, .. } | crate::brain::step::Step::GeCreateSell { code, .. }) => Some(code.clone()),
            _ => None,
        };
        let qty_before = market_code.as_deref().map_or(0, |c| character.quantity_of(c));
        // Defesa: passo de depósito/staging dentro da supressão (a L1 já não deveria emiti-lo) — não vai
        // ao servidor; tick sem progresso (as janelas andam) com a pausa de no-op.
        if deposit_suppressed_until.is_some_and(|t| tick < t)
            && matches!(step, crate::brain::step::Step::Deposit | crate::brain::step::Step::DepositExcept { .. })
        {
            record_wait(telemetry, name, &character, tick + 1, "deposit_suppressed", options, chain);
            tick += 1;
            sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
            continue;
        }
        // Compra: reserva ATÔMICA no teto e na riqueza da CONTA logo antes de executar (outro
        // personagem pode ter gastado desde o início deste tick). Negada → a compra não vai, sai
        // por uma janela e conta como recusa (sem strike); o próximo tick re-decide.
        if let (Some((_, qty, offer)), crate::brain::step::Step::GeBuy { .. } | crate::brain::step::Step::NpcBuy { .. }) =
                (crate::brain::utility::buy_of(&candidate), &step)
            && !economy.reserve_spend(clock(), character.gold, offer.unit_price, qty).await
        {
            tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), 
                "[{}] {:?} → {:?} ✗ teto/reserva da conta já comprometidos por outro personagem; compra fora por {} ticks",
                tick + 1, candidate, step, crate::brain::economy::MARKET_SKIP_WINDOW
            );
            economy.on_reserve_refused(&step, tick);
            record_wait(telemetry, name, &character, tick + 1, "spend_refused", options, chain);
            continue;
        }
        // UI: o tick é o mesmo `[n]` das linhas de log (tick + 1).
        let mut decision = None;
        if telemetry.is_enabled() {
            let info = crate::telemetry::convert::step_info(tick + 1, &candidate, &step);
            let view = decision_of(&character, tick + 1, DecisionSource::Contest, info.label.clone());
            decision = Some(telemetry.decision(name, DecisionView { options, chain, ..view }));
            telemetry.step_started(name, info);
        }
        let target = history.enabled().then(|| history_target(knowledge, &character, &step)).flatten();
        let started = tokio::time::Instant::now();
        let result = crate::brain::executor::execute_step_resilient_outcome(client, name, &step).await;
        // Um só ponto antes do `match`: cobre todo braço de sucesso e de falha.
        step_done(tick + 1, name, &step, started, &result, telemetry, decision, &history, target);
        match result {
            Ok(outcome) => {
                // Luta com efeito de combate: confere o relato contra o simulador (`character`
                // aqui ainda é o de ANTES da luta).
                if let Some(fight) = &outcome.fight {
                    crate::world::judge::apply_fight(knowledge, &character, fight, &crate::world::judge::effects_log_dir());
                }
                // Produto do pedido recusado por banco cheio: não larga nem conta strike — o produto
                // fica protegido na mão e o depósito volta depois de uma janela; na 3ª seguida larga o
                // claim, o item vai ao skip da sessão e o produto vira excedente comum.
                if let crate::brain::utility::Candidate::FulfillRequest { request_id, item, step: crate::brain::utility::FulfillStep::Deposit, .. } = &candidate
                    && outcome.bank_full.contains(item)
                {
                    let id = *request_id;
                    deposit_full_fails += 1;
                    if deposit_full_fails >= DEPOSIT_FULL_MAX_FAILS {
                        account.with(|a| if a.requests.claim_of(name).is_some_and(|x| x.id == id) { a.requests.release(id) }).await;
                        if !skip_fulfill_session.contains(item) { skip_fulfill_session.push(item.clone()); }
                        { let it = item.clone(); account.with(|a| a.requests.note_skip(&it, name, None)).await; }
                        last_claim = None;
                        deposit_full_fails = 0;
                        deposit_block_until = None;
                        tracing::warn!(event = "board", tick = tick + 1, request_id = id, item = %item, "[{}] quadro: banco cheio {}× no depósito de {} — pedido {} largado, fora pela sessão", tick + 1, DEPOSIT_FULL_MAX_FAILS, item, id);
                    } else {
                        deposit_block_until = Some(tick + BANK_GEAR_REFRESH_TICKS);
                        tracing::warn!(event = "board", tick = tick + 1, item = %item, "[{}] quadro: banco cheio no depósito de {} ({}/{}) — tenta de novo em {} ticks", tick + 1, item, deposit_full_fails, DEPOSIT_FULL_MAX_FAILS, BANK_GEAR_REFRESH_TICKS);
                    }
                }
                // Varredura de depósito que não depositou NADA: não é tick bem-sucedido. Os códigos
                // da mochila saem do Deposit pela janela do banco cheio (não repete), sem avançar o
                // tick, com a pausa de no-op (re-review: laço quente).
                if !outcome.acted && matches!(step, crate::brain::step::Step::Deposit | crate::brain::step::Step::DepositExcept { .. }) {
                    for x in outcome.character.inventory.iter().filter(|x| x.quantity > 0 && !x.code.is_empty()) {
                        if !bank_full_window.iter().any(|(c, _)| *c == x.code) { bank_full_window.push((x.code.clone(), tick)); }
                    }
                    tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), "[{}] {:?} → {:?} — nada depositado; Deposit fora por {} ticks", tick + 1, candidate, step, BANK_FULL_WINDOW_TICKS);
                    character = outcome.character;
                    // Conta como tick SEM progresso (re-check): o tick avança, então toda janela medida
                    // em ticks expira mesmo se nada mais der certo; 3 seguidas suprimem depósito/staging.
                    tick += 1;
                    empty_sweeps += 1;
                    if empty_sweeps >= EMPTY_SWEEP_MAX {
                        deposit_suppressed_until = Some(tick + BANK_FULL_WINDOW_TICKS);
                        empty_sweeps = 0;
                        tracing::warn!(event = "decision", tick, "[{}] {} varreduras de depósito vazias seguidas — depósito/staging fora por {} ticks", tick, EMPTY_SWEEP_MAX, BANK_FULL_WINDOW_TICKS);
                    }
                    // Parada/pausa durante a espera: o topo do laço vê de qualquer jeito.
                    sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
                    continue;
                }
                if outcome.acted { empty_sweeps = 0; }
                if !outcome.acted {
                    // Sem cooldown no servidor (ex.: 490): nunca gira sem pausa.
                    sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
                }
                let c = outcome.character;
                if outcome.acted {
                    let bought = crate::brain::utility::buy_of(&candidate).map(|(item, _, _)| item);
                    let goal = matches!(candidate, crate::brain::utility::Candidate::BuyItem { .. })
                        .then(|| prev_goal.as_deref())
                        .flatten();
                    economy.record_trade(&step, outcome.trade.as_ref(), goal, bought, clock());
                }
                log_market_success(&mut economy, &step, outcome.trade.as_ref(), planned_cost, gold_before, &c, tick, clock()).await;
                if let (crate::brain::step::Step::WithdrawGold { quantity }, Some(bank)) = (&step, outcome.bank_gold) {
                    economy.set_bank_gold_from_response(bank).await;
                    tracing::info!(event = "economy", tick = tick + 1, 
                        "[{}] saque de ouro: {} — na mão {}, banco {}", tick + 1, quantity, c.gold, bank
                    );
                }
                if let (crate::brain::step::Step::GeBuy { .. } | crate::brain::step::Step::NpcBuy { .. }, Some(code)) = (&step, &market_code) {
                    economy.track_delivery(code, qty_before, c.quantity_of(code), tick);
                }
                tracing::info!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), "[{}] {:?} → {:?} ✓", tick + 1, candidate, step);
                counts.record(&step);
                if matches!(candidate, crate::brain::utility::Candidate::Train { .. } | crate::brain::utility::Candidate::RoleTrain { .. })
                    && !matches!(step, crate::brain::step::Step::Move { .. })
                {
                    counts.record_train();
                }
                if matches!(step, crate::brain::step::Step::Deposit | crate::brain::step::Step::DepositExcept { .. } | crate::brain::step::Step::Withdraw { .. }) {
                    account.with(|a| a.invalidate_bank_items()).await; // banco mudou (para TODOS): relê no próximo tick
                }
                // Banco cheio (C1): o depósito pulou os códigos que não couberam — sucesso (sem strike),
                // os códigos ficam fora do Deposit pela janela e a conta loga UMA linha a cada 10 min.
                if !outcome.bank_full.is_empty() {
                    for code in &outcome.bank_full {
                        if !bank_full_window.iter().any(|(c, _)| c == code) { bank_full_window.push((code.clone(), tick)); }
                    }
                    tracing::warn!(event = "decision", tick = tick + 1, "[{}] banco cheio: {:?} não couberam — ficam na mochila por {} ticks", tick + 1, outcome.bank_full, BANK_FULL_WINDOW_TICKS);
                    if let Some(used) = account.with(|a| a.note_bank_full(tokio::time::Instant::now())).await {
                        tracing::warn!(event = "economy", "conta: banco cheio ({}/{}) — códigos novos não cabem; vender/limpar o banco", used, crate::brain::account::BANK_BASE_SLOTS);
                    }
                }
                // Quadro de pedidos: progresso/orçamento do produtor, depósito do produto (→ Ready) e
                // saque do solicitante (→ reserva consumida, pedido completo).
                let qty = |inv: &[crate::models::InventorySlot], code: &str| inv.iter().filter(|x| x.code == code).map(|x| x.quantity).sum::<i32>();
                if let Some(r) = &claim_now {
                    let key = crate::brain::requests::fulfill_key(r.id);
                    let mine = matches!(candidate, crate::brain::utility::Candidate::FulfillRequest { .. });
                    if mine { account.with(|a| a.requests.touch(r.id, name, acct_now)).await; }
                    let delta = qty(&inv_before, &r.item) - c.quantity_of(&r.item);
                    if matches!(step, crate::brain::step::Step::Deposit | crate::brain::step::Step::DepositExcept { .. }) && delta > 0 {
                        if account.with(|a| a.requests.deliver(r.id, name, delta, acct_now)).await {
                            tracing::info!(event = "board", tick = tick + 1, request_id = r.id, item = %r.item, "[{}] quadro: pedido {} pronto — {}× {} no banco, reservado para {}", tick + 1, r.id, r.qty, r.item, r.requester);
                            budget.forget_owned(|k| k == key);
                            last_claim = None; // entregue: não é perda
                        }
                        deposit_full_fails = 0;
                    } else if let crate::brain::budget::BudgetVerdict::Exhausted { spent, budget: limit, .. } = budget.record(&key, mine) {
                        tracing::warn!(event = "board", tick = tick + 1, request_id = r.id, item = %r.item, "[{}] quadro: orçamento do pedido {} ({}) esgotado ({} de {} ações) — claim largado, item fora pela sessão", tick + 1, r.id, r.item, spent, limit);
                        account.with(|a| if a.requests.claim_of(name).is_some_and(|x| x.id == r.id) { a.requests.release(r.id) }).await;
                        if !skip_fulfill_session.contains(&r.item) { skip_fulfill_session.push(r.item.clone()); }
                        { let it = r.item.clone(); account.with(|a| a.requests.note_skip(&it, name, None)).await; }
                        last_claim = None;
                    }
                }
                if let crate::brain::step::Step::Withdraw { items } = &step {
                    for (code, _) in items {
                        let delta = c.quantity_of(code) - qty(&inv_before, code);
                        if delta <= 0 { continue; }
                        for id in account.with(|a| a.requests.on_withdrawn(name, code, delta)).await {
                            tracing::info!(event = "board", tick = tick + 1, request_id = id, item = %code, "[{}] quadro: pedido {} ({}) sacado — completo", tick + 1, id, code);
                        }
                    }
                }
                // Orçamento da meta: só passos de candidatos de gear (Move incluso: viagem é custo
                // real da meta) contam. Estourou → meta fora pela sessão; a task volta no tick seguinte.
                if let Some(g) = &goal
                    && let crate::brain::budget::BudgetVerdict::Exhausted { item, spent, budget: limit, start_tick, effort_at_start } =
                        budget.record(&g.item, crate::brain::utility::is_gear_candidate(&candidate))
                {
                    tracing::warn!(event = "goal", tick = tick + 1, item = %item, 
                        "[{}] orçamento da meta {} esgotado: {} ações desde o tick {} (esforço inicial {:.1}, orçamento {}); meta fora pela sessão",
                        tick + 1, item, spent, start_tick + 1, effort_at_start, limit
                    );
                    if !skip_gear_session.contains(&item) { skip_gear_session.push(item); }
                }
                // Treino de papel: mesmo orçamento, só os passos do RoleTrain contam (Move incluso).
                if let Some(rg) = &role_goal
                    && let crate::brain::budget::BudgetVerdict::Exhausted { item, spent, budget: limit, start_tick, effort_at_start } =
                        budget.record(&rg.key(), matches!(candidate, crate::brain::utility::Candidate::RoleTrain { .. }))
                {
                    tracing::warn!(event = "goal", tick = tick + 1, item = %item, 
                        "[{}] orçamento da meta {} esgotado: {} ações desde o tick {} (esforço inicial {:.1}, orçamento {}); meta fora pela sessão",
                        tick + 1, item, spent, start_tick + 1, effort_at_start, limit
                    );
                    role_train_start.retain(|(k, _, _)| *k != item);
                    if !skip_gear_session.contains(&item) { skip_gear_session.push(item); }
                }
                // Task de monstro cancelada (a impossível): janela sem outro cancelamento desses.
                if matches!(step, crate::brain::step::Step::CancelTask) && character.task_type == "monsters" {
                    cancel_block_until = Some(tick + cancel_window);
                    tracing::warn!(event = "goal", tick = tick + 1, "[{}] task de monstro {} cancelada (impossível com o gear possuído); sem outro cancelamento por {} ticks",
                        tick + 1, character.task, cancel_window);
                    cancel_window = next_cancel_window(cancel_window);
                }
                // Meta de conquista: unidades cumpridas pelo passo (usar/reciclar/comprar/vender; vitória
                // contra o monstro de uma meta de kill — Task 6; o resto o progresso da conta mede) e o
                // orçamento (só passos da meta contam, Move incluso).
                if let (crate::brain::utility::Candidate::Achieve { step: astep }, Some(key), Some(g)) = (&candidate, &ach_key, &assigned) {
                    let n = match (astep, &step) {
                        (_, crate::brain::step::Step::Use { .. } | crate::brain::step::Step::Recycle { .. }
                            | crate::brain::step::Step::NpcBuy { .. } | crate::brain::step::Step::NpcSell { .. }) => astep.units(),
                        (crate::brain::achieve::AchieveStep::Fight { monster, .. }, crate::brain::step::Step::Fight) =>
                            crate::brain::achieve::fight_units(&g.goal, monster, outcome.fight_won),
                        _ => 0,
                    };
                    if n > 0 { account.with(|a| a.add_goal_units(key, g.generation, n)).await; }
                }
                let achieve_step = matches!(candidate, crate::brain::utility::Candidate::Achieve { .. });
                if let (Some(key), Some(g)) = (&ach_key, &assigned) {
                    if let crate::brain::budget::BudgetVerdict::Exhausted { spent, budget: limit, .. } =
                        budget.record(key, achieve_step)
                    {
                        if g.pinned {
                            let reason = format!("orçamento esgotado ({spent}/{limit} ações sem progresso medido)");
                            budget_stuck = Some(reason.clone());
                            report_stuck(telemetry, name, &mut stuck_reason, tick, key, reason);
                        } else {
                            tracing::warn!(event = "goal", tick = tick + 1, goal = %key, 
                                "[{}] orçamento da meta de conquista {} esgotado ({} de {} ações sem progresso medido) — pulada por {} ticks da conta",
                                tick + 1, key, spent, limit, ACH_SKIP_LONG);
                            account.with(|a| a.skip_goal(name, g.goal.clone(), acct_now + ACH_SKIP_LONG)).await;
                            ach_starts.retain(|(k, _)| k != key);
                        }
                    } else if achieve_step {
                        // Passo OK limpa erro/recusa; o de orçamento permanece.
                        // PERF: clona a String do motivo por passo enquanto travada; caminho frio.
                        match &budget_stuck {
                            Some(r) => report_stuck(telemetry, name, &mut stuck_reason, tick, key, r.clone()),
                            None => clear_stuck(telemetry, name, &mut stuck_reason),
                        }
                    }
                }
                // Derrota: o passo foi SUCESSO (não conta para o circuit-breaker), mas o par
                // (monstro, equipamento atual) entra na lista de perdidas (luta comum ou da meta).
                let fought = match &candidate {
                    crate::brain::utility::Candidate::Fight { code, .. } => Some(code),
                    crate::brain::utility::Candidate::GearHunt { monster, .. } => Some(monster),
                    crate::brain::utility::Candidate::Achieve { step: crate::brain::achieve::AchieveStep::Fight { monster, .. } } => Some(monster),
                    _ => None,
                };
                if outcome.fight_won == Some(false)
                    && let Some(code) = fought
                {
                    let sig = crate::gear::gear_signature(&c.loadout());
                    tracing::warn!(event = "decision", tick = tick + 1, monster = %code, 
                        "[{}] luta PERDIDA contra {} (HP {}/{}); fora da escolha até o equipamento mudar (assinatura {:016x})",
                        tick + 1, code, c.hp, c.max_hp, sig
                    );
                    if !lost.iter().any(|(m, g)| m == code && *g == sig) { lost.push((code.clone(), sig)); }
                }
                character = c;
                consecutive_failures = 0;
                pinned_refusals = 0;
                tick += 1;
            }
            Err(e) => {
                // Passo de MERCADO falhou: a chave (ordem / item) entra no skip-list da economia e
                // sai do snapshot já. Recusa de regra (is_market_refusal: tile, ouro, ordem sumida,
                // item ausente...) → sessão, sem strike nem backoff (o mesmo pedido não volta).
                // Outro erro → janela de ticks + o caminho normal de falha/breaker abaixo.
                // Passo de mercado falhou (qualquer erro): relê o personagem JÁ e contabiliza uma
                // queda de ouro (a ação pode ter acontecido com a resposta perdida) + relê o book.
                // Releitura falhou: não dá para saber se cobrou — a reserva da compra (se houver)
                // fica no gasto do dia pelo planejado.
                if crate::brain::economy::market_key(&step).is_some() {
                    match crate::game::status(client, name).await {
                        Ok(c) => {
                            economy.book_failed_market_step(&step, market_code.as_deref(), gold_before, c.gold, tick, clock()).await;
                            character = c;
                        }
                        Err(_) => economy.keep_unverified_spend(clock()).await,
                    }
                }
                // Saque de ouro (para uma compra) falhou: relê o personagem, saldo do banco incerto
                // (relido no próximo refresh) e a compra sai por uma janela. 460 (banco sem ouro)
                // e outras recusas: sem strike nem backoff.
                if matches!(step, crate::brain::step::Step::WithdrawGold { .. }) {
                    if let Ok(c) = crate::game::status(client, name).await {
                        character = c;
                    }
                    let buy_key = crate::brain::utility::buy_of(&candidate).map(|(item, _, offer)| match &offer.source {
                        crate::world::market::OfferSource::Ge { order_id, .. } => crate::brain::economy::MarketKey::Order(order_id.clone()),
                        crate::world::market::OfferSource::Npc { .. } => crate::brain::economy::MarketKey::NpcBuy(item.to_string()),
                    });
                    if economy.on_withdraw_failure(buy_key, &e, tick).await {
                        tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, 
                            "[{}] {:?} → {:?} ✗ saque recusado; compra fora por {} ticks — {}",
                            tick + 1, candidate, step, crate::brain::economy::MARKET_SKIP_WINDOW, e
                        );
                        continue;
                    }
                }
                if economy.on_failure(&step, &e, tick).await == Some(true) {
                    tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, 
                        "[{}] {:?} → {:?} ✗ recusado, no skip-list do mercado — {}", tick + 1, candidate, step, e
                    );
                    continue;
                }
                // Equip/unequip recusado pela API: vai para o skip-list e NÃO conta para o
                // circuit-breaker (o skip-list já garante progresso: o mesmo passo não volta).
                // Erros transitórios já foram retentados em execute_step_resilient.
                let refused = match &step {
                    crate::brain::step::Step::Equip { code, slot, .. } => Some((code.clone(), slot)),
                    crate::brain::step::Step::Unequip { slot, .. } => Some((String::new(), slot)),
                    _ => None,
                };
                if let Some((code, slot)) = refused
                    && e.is_gear_refusal()
                    && let Some(slot) = crate::gear::Slot::from_api(slot)
                {
                    tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, 
                        "[{}] {:?} → {:?} ✗ recusado, no skip-list — {}", tick + 1, candidate, step, e
                    );
                    skip_equip.push((code, slot));
                    continue;
                }
                // Mochila cheia (497) numa coleta/luta: estado, não falha — sem strike; 1 linha e uma
                // janela ociosa (re-review). A L1 já não emite coleta/luta sem vaga; isto é a defesa.
                if matches!(e, crate::client::GameError::InventoryFull)
                    && matches!(step, crate::brain::step::Step::Gather | crate::brain::step::Step::Fight)
                {
                    tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, 
                        "[{}] {:?} → {:?} ✗ mochila cheia (497) — ocioso por {}s, sem strike", tick + 1, candidate, step, INVENTORY_FULL_IDLE.as_secs()
                    );
                    // A meta/skill/pedido do passo sai por uma janela (como outro erro de estado).
                    use crate::brain::utility::Candidate as C;
                    match &candidate {
                        C::GearGather { .. } | C::GearHunt { .. } | C::Train { .. } => if let Some(g) = &goal { skip_gear_window.push((g.item.clone(), tick)); },
                        C::RoleTrain { skill, .. } => skip_gear_window.push((crate::brain::utility::role_train_key(skill), tick)),
                        C::Achieve { .. } => if let Some(g) = &assigned {
                            if g.pinned {
                                let key = crate::planner::goal_key(&g.goal);
                                report_stuck(telemetry, name, &mut stuck_reason, tick, &key, "mochila cheia (497)".to_string());
                            } else {
                                let g = g.goal.clone();
                                account.with(|a| a.skip_goal(name, g, acct_now + ACH_SKIP_WINDOW)).await;
                            }
                        },
                        C::FulfillRequest { request_id, item, .. } => {
                            let id = *request_id;
                            account.with(|a| if a.requests.claim_of(name).is_some_and(|x| x.id == id) { a.requests.release(id) }).await;
                            last_claim = None;
                            skip_fulfill_window.push((item.clone(), tick));
                        }
                        _ => {}
                    }
                    if let Ok(c) = crate::game::status(client, name).await { character = c; }
                    sleep_loop_wait(INVENTORY_FULL_IDLE, name, account, stop).await;
                    continue;
                }
                // Corrida de saque (review final, I2): 478 ou 404 (API real, Task 6) num SAQUE = outro personagem levou o estoque
                // depois da nossa vista do banco. Não é recusa de regra: relê o banco (para todos), tira
                // a meta/skill/pedido só por uma JANELA (BANK_GEAR_REFRESH_TICKS) e não conta strike.
                if let crate::brain::step::Step::Withdraw { items } = &step
                    && e.is_withdraw_race()
                {
                    account.with(|a| a.invalidate_bank_items()).await;
                    // Saque em vários itens pode ter trazido os primeiros antes do 478: relê o
                    // personagem (o caminho de strike antigo fazia isso).
                    if let Ok(c) = crate::game::status(client, name).await { character = c; }
                    use crate::brain::utility::Candidate as C;
                    match &candidate {
                        C::GearWithdraw { .. } | C::GearStage { .. } => if let Some(g) = &goal { skip_gear_window.push((g.item.clone(), tick)); },
                        C::RoleTrain { skill, .. } => skip_gear_window.push((crate::brain::utility::role_train_key(skill), tick)),
                        C::Achieve { .. } => if let Some(g) = &assigned {
                            if g.pinned {
                                let key = crate::planner::goal_key(&g.goal);
                                report_stuck(telemetry, name, &mut stuck_reason, tick, &key, format!("saque do banco falhou: {e}"));
                            } else {
                                let g = g.goal.clone();
                                account.with(|a| a.skip_goal(name, g, acct_now + ACH_SKIP_WINDOW)).await;
                            }
                        },
                        C::FulfillRequest { request_id, item, .. } => {
                            let id = *request_id;
                            account.with(|a| if a.requests.claim_of(name).is_some_and(|x| x.id == id) { a.requests.release(id) }).await;
                            last_claim = None;
                            skip_fulfill_window.push((item.clone(), tick));
                            { let it = item.clone(); account.with(|a| a.requests.note_skip(&it, name, Some(acct_now + BANK_GEAR_REFRESH_TICKS as u64))).await; }
                        }
                        _ => skip_withdraw.extend(items.iter().map(|(c, _)| (c.clone(), tick))),
                    }
                    tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, 
                        "[{}] {:?} → {:?} ✗ estoque do banco já levado (vista velha) — relê o banco, fora por {} ticks — {}",
                        tick + 1, candidate, step, BANK_GEAR_REFRESH_TICKS, e
                    );
                    // Recusa sem cooldown: pausa de no-op antes do próximo tick (re-check).
                    sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
                    continue;
                }
                // Passo de uma meta de gear falhou (GearCraft/GearGather/GearWithdraw/Train): recusa
                // de regra → META fora pela sessão; erro transitório → nada (repete no próximo
                // tick); outro erro → META fora por uma janela (ver política em skip_gear_*). Recusa de regra não conta no
                // circuit-breaker (como o equip). Saque falho também relê o banco (cache velho).
                if matches!(candidate, crate::brain::utility::Candidate::GearWithdraw { .. } | crate::brain::utility::Candidate::GearStage { .. }) {
                    account.with(|a| a.invalidate_bank_items()).await;
                }
                if matches!(candidate,
                        crate::brain::utility::Candidate::GearCraft { .. } | crate::brain::utility::Candidate::GearGather { .. }
                        | crate::brain::utility::Candidate::GearHunt { .. }
                        | crate::brain::utility::Candidate::GearWithdraw { .. } | crate::brain::utility::Candidate::Train { .. }
                        | crate::brain::utility::Candidate::GearStage { .. })
                    && let Some(item) = goal.as_ref().map(|g| g.item.clone())
                {
                    // Intencional: a recusa de um passo INTERMEDIÁRIO (craft de uma barra, um Train,
                    // um sub-craft do treino) tira a META inteira (o item de gear) pela sessão. Custo
                    // limitado: só aquela meta sai, e a próxima melhor assume no tick seguinte.
                    if e.is_gear_refusal() {
                        tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, item = %item, 
                            "[{}] {:?} → {:?} ✗ recusado, meta {} fora pela sessão — {}", tick + 1, candidate, step, item, e
                        );
                        skip_gear_session.push(item);
                        continue;
                    }
                    // Transitório (5xx/rede/throttle): a meta continua — o passo é repetido no
                    // próximo tick (o strike + backoff abaixo ainda limitam uma pane prolongada).
                    // Só o resto (estado/regra não mapeada) tira a meta por uma janela.
                    if !e.is_transient_server() {
                        skip_gear_window.push((item, tick));
                    }
                }
                // Passo da meta de conquista falhou: recusa de regra → meta pulada por ACH_SKIP_LONG (sem
                // strike, como o gear); transitório → nada (repete; o breaker limita); outro erro → pulada
                // por ACH_SKIP_WINDOW. Meta FIXADA nunca chama skip_goal — marca `stuck` na telemetria.
                // Saque/staging que falha também relê o banco.
                if let (crate::brain::utility::Candidate::Achieve { step: astep }, Some(g)) = (&candidate, &assigned) {
                    if matches!(astep, crate::brain::achieve::AchieveStep::Withdraw(_) | crate::brain::achieve::AchieveStep::Stage(_)) {
                        account.with(|a| a.invalidate_bank_items()).await;
                    }
                    let key = crate::planner::goal_key(&g.goal);
                    if e.is_gear_refusal() {
                        if g.pinned {
                            report_stuck(telemetry, name, &mut stuck_reason, tick, &key, format!("recusado: {e}"));
                            // Pin e motivo ficam; só a cadência de novas tentativas desacelera.
                            // `sleep_loop_wait` acorda já em pausa/parada, mesmo na espera longa.
                            let wait = pinned_refusal_backoff(pinned_refusals);
                            pinned_refusals = pinned_refusals.saturating_add(1);
                            if pinned_refusals > 1 {
                                tracing::warn!(event = "goal", tick = tick + 1, goal = %key, 
                                    "[{}] meta fixada {} recusada {}× seguidas — nova tentativa em {}s", tick + 1, key, pinned_refusals, wait.as_secs()
                                );
                            }
                            if wait_pinned_refusal(wait, name, account, stop, seen_control_gen).await {
                                pinned_refusals = 0;
                            }
                            continue;
                        } else {
                            tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, goal = %key, 
                                "[{}] {:?} → {:?} ✗ recusado, meta de conquista {} pulada por {} ticks da conta — {}", tick + 1, candidate, step, key, ACH_SKIP_LONG, e
                            );
                            let g = g.goal.clone();
                            account.with(|a| a.skip_goal(name, g, acct_now + ACH_SKIP_LONG)).await;
                        }
                        // Recusa sem cooldown: pausa de no-op antes do próximo tick (review final, M1).
                        sleep_loop_wait(std::time::Duration::from_secs(NOOP_TICK_SECS), name, account, stop).await;
                        continue;
                    }
                    if !e.is_transient_server() {
                        if g.pinned {
                            report_stuck(telemetry, name, &mut stuck_reason, tick, &key, format!("erro: {e}"));
                        } else {
                            let g = g.goal.clone();
                            account.with(|a| a.skip_goal(name, g, acct_now + ACH_SKIP_WINDOW)).await;
                        }
                    }
                }
                // Passo do treino de papel falhou: a MESMA política, com a chave role-train:<skill>
                // no lugar do item (o skip tira só aquela skill; a próxima de menor nível assume).
                if let crate::brain::utility::Candidate::RoleTrain { skill, step: rstep } = &candidate {
                    if matches!(rstep, crate::brain::utility::RoleTrainStep::Withdraw(_) | crate::brain::utility::RoleTrainStep::Stage(_)) {
                        account.with(|a| a.invalidate_bank_items()).await;
                    }
                    let key = crate::brain::utility::role_train_key(skill);
                    if e.is_gear_refusal() {
                        tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, goal = %key, 
                            "[{}] {:?} → {:?} ✗ recusado, meta {} fora pela sessão — {}", tick + 1, candidate, step, key, e
                        );
                        skip_gear_session.push(key);
                        continue;
                    }
                    if !e.is_transient_server() {
                        skip_gear_window.push((key, tick));
                    }
                }
                // Passo de um pedido falhou: recusa → claim largado e item fora pela sessão (sem strike);
                // outro erro de estado → largado e fora por uma janela; transitório → repete.
                if let crate::brain::utility::Candidate::FulfillRequest { request_id, item, step: fstep, .. } = &candidate {
                    if matches!(fstep, crate::brain::utility::FulfillStep::Withdraw(_) | crate::brain::utility::FulfillStep::Stage(_)) {
                        account.with(|a| a.invalidate_bank_items()).await;
                    }
                    let id = *request_id;
                    let refusal = e.is_gear_refusal();
                    if refusal || !e.is_transient_server() {
                        account.with(|a| if a.requests.claim_of(name).is_some_and(|x| x.id == id) { a.requests.release(id) }).await;
                        last_claim = None;
                        if refusal {
                            if !skip_fulfill_session.contains(item) { skip_fulfill_session.push(item.clone()); }
                            { let it = item.clone(); account.with(|a| a.requests.note_skip(&it, name, None)).await; }
                            tracing::warn!(event = "board", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, request_id = id, item = %item, "[{}] {:?} → {:?} ✗ recusado, pedido {} largado e {} fora pela sessão — {}", tick + 1, candidate, step, id, item, e);
                            continue;
                        }
                        skip_fulfill_window.push((item.clone(), tick));
                        { let it = item.clone(); account.with(|a| a.requests.note_skip(&it, name, Some(acct_now + BANK_GEAR_REFRESH_TICKS as u64))).await; }
                    }
                }
                // Saque de gear falhou (cache do banco velho, inventário...): relê o banco no
                // próximo tick e tira esses códigos do pool por um tempo — o mesmo plano não
                // volta, então isto conta no máximo UMA falha para o circuit-breaker.
                if let (crate::brain::utility::Candidate::EquipLoadout { .. }, crate::brain::step::Step::Withdraw { items }) = (&candidate, &step) {
                    skip_withdraw.extend(items.iter().map(|(c, _)| (c.clone(), tick)));
                    account.with(|a| a.invalidate_bank_items()).await;
                }
                consecutive_failures += 1;
                tracing::warn!(event = "decision", tick = tick + 1, action = crate::brain::step::action_name(&step), error_code = crate::telemetry::convert::error_code(&e), error = %e, 
                    "[{}] {:?} → {:?} ✗ ({}/{}) — {}",
                    tick + 1, candidate, step, consecutive_failures, MAX_CONSECUTIVE_FAILURES, e
                );
                if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                    crate::telemetry::current(|t, n| t.circuit_breaker_trip(n, &e.to_string()));
                    history.record(crate::history::Record::Event {
                        at_ms: chrono::Utc::now().timestamp_millis(),
                        character: name.to_string(),
                        kind: crate::history::EventKind::BreakerTrip,
                        detail: e.to_string(),
                    });
                    log_summary(
                        &StopReason::CircuitBreaker { last_error: e.to_string() },
                        tick, &counts, &character, &economy.summary(clock()).await,
                    );
                    end = crate::supervisor::RunEnd::Stopped;
                    break;
                }
                let backoff = FAIL_BACKOFF_SECS * consecutive_failures as u64;
                // Backoff de falha também não é passo: interrompível pela parada ou pausa.
                if sleep_loop_wait(std::time::Duration::from_secs(backoff), name, account, stop).await {
                    continue;
                }
                // Relê o estado antes de tentar de novo — pode ter mudado por
                // fora (ex.: cooldown real). Falha na releitura não é fatal
                // aqui: mantém o `character` anterior e tenta de novo no
                // próximo tick com o mesmo snapshot.
                // PERF: 1 GET extra por tentativa falhada (teto: MAX_CONSECUTIVE_FAILURES
                // por sequência de falhas, não por tick). Custo real é desprezível: o
                // bot já é I/O-bound pelo cooldown mandatório (ADR-0004) — o backoff
                // acima (>=10s) já domina o tempo desse ramo, então uma chamada HTTP a
                // mais não muda a cadência observável. Não vale complicar a lógica para
                // evitar essa releitura.
                if let Ok(c) = crate::game::status(client, name).await {
                    character = c;
                }
            }
        }
    }
    LoopOutcome { end, spent: economy.spent_today(clock()).await }
}

// Passo de mercado deu certo: atualiza a economia (gasto do dia, ordens próprias, compras
// recentes) e loga em português o preço e o ouro depois. Passos de outro tipo: nada.
#[allow(clippy::too_many_arguments)]
async fn log_market_success(
    economy: &mut crate::brain::economy::Economy, step: &crate::brain::step::Step,
    trade: Option<&crate::brain::executor::Trade>, planned_cost: i32, gold_before: i32,
    c: &crate::models::Character, tick: usize, now: chrono::DateTime<chrono::Utc>,
) {
    use crate::brain::step::Step;
    if crate::brain::economy::market_key(step).is_none() {
        return;
    }
    let booked = economy.on_success(step, trade, planned_cost, gold_before, c.gold, tick, now).await;
    let spent = economy.spent_today(now).await;
    let (code, qty, total) = trade.map_or((String::new(), 0, 0), |t| (t.code.clone(), t.quantity, t.total_price));
    let line = match (step, booked) {
        (Step::GeBuy { id, .. }, Some(cost)) | (Step::NpcBuy { code: id, .. }, Some(cost)) => format!(
            "compra: {}× {} por {} ouro ({}) — ouro agora {}, gasto hoje {}/{}",
            qty, code, cost, id, c.gold, spent, crate::world::market::DAILY_SPEND_CAP
        ),
        (Step::NpcSell { .. }, _) => format!("venda ao NPC: {}× {} por {} ouro — ouro agora {}", qty, code, total, c.gold),
        (Step::GeCreateSell { price, .. }, _) => format!(
            "ordem de venda criada: {}× {} a {}/un ({}) — ouro agora {}",
            qty, code, price, trade.and_then(|t| t.order_id.as_deref()).unwrap_or("?"), c.gold
        ),
        (Step::GeCancel { id }, _) => format!("ordem {} cancelada: {}× {} voltaram ao inventário — ouro agora {}", id, qty, code, c.gold),
        _ => return,
    };
    tracing::info!(event = "economy", tick = tick + 1, "[{}] {}", tick + 1, line);
}

// Planeja (A*, encadeamento de 1 nível) E executa `n` unidades de `code`.
// Extraído do braço Ok(Command::CraftChain { .. }) do `run` abaixo para ser
// testável com MockGameClient (o `run` real lê stdin, não dá pra dirigir num teste).
pub async fn run_craft_chain<C: ActionClient>(client: &C, name: &str, knowledge: &Knowledge, code: &str, n: u32) {
    // Mesmo padrão de Command::GatherResource: planeja (offline, A*) e já
    // executa passo a passo, abortando no primeiro erro de execução.
    match crate::game::status(client, name).await {
        Ok(character) => {
            let start_pos = (character.x, character.y);
            match crate::brain::planner::plan_craft(knowledge, code, n, start_pos) {
                Err(e) => eprintln!("Não foi possível planejar: {:?}", e),
                Ok(steps) if steps.is_empty() => {
                    println!("Nada a craftar (n={} ou objetivo já satisfeito).", n);
                }
                Ok(steps) => {
                    println!(
                        "Plano: {} steps a partir de ({},{}). Executando...",
                        steps.len(), character.x, character.y
                    );
                    for (i, step) in steps.iter().enumerate() {
                        match crate::brain::executor::execute_step_resilient(
                            client, name, step,
                        ).await {
                            Ok(_) => println!("[{}/{}] {:?} ✓", i + 1, steps.len(), step),
                            Err(e) => {
                                eprintln!("[{}/{}] {:?} ✗ — {}", i + 1, steps.len(), step, e);
                                break;
                            }
                        }
                    }
                }
            }
        }
        Err(e) => eprintln!("Error fetching status: {}", e),
    }
}

// `DataClient` também: `ge-orders` lê o livro público do GE (GETs de mercado ficam em DataClient,
// ADR-0011). Em produção é o mesmo HttpGameClient, que implementa as duas traits.
// `ge-orders <code>`: livro do GE filtrado no cliente + as últimas vendas (somente leitura).
// Vendas ordenadas do mais barato; compras do mais caro (o melhor negócio primeiro).
// PERF: get_ge_orders lê o livro INTEIRO para mostrar um item — desperdício num comando manual
// (a API aceita ?code=), mas reusa o mesmo método que o refresh do Market (Task 2/5) usa;
// cold path de comando humano, então fica simples. O sort é O(n log n) sobre poucas ordens.
async fn show_ge_orders<C: DataClient>(client: &C, code: &str) {
    match client.get_ge_orders().await {
        Ok(orders) => {
            let mut sells: Vec<_> = orders.iter().filter(|o| o.code == code && o.is_sell()).collect();
            let mut buys: Vec<_> = orders.iter().filter(|o| o.code == code && o.is_buy()).collect();
            sells.sort_by_key(|o| o.price);
            buys.sort_by_key(|o| std::cmp::Reverse(o.price));
            println!("GE {}: {} ordens de venda, {} de compra", code, sells.len(), buys.len());
            for o in &sells {
                println!("  VENDE  {:>4} x {:>6} ouro  id={}  conta={}", o.quantity, o.price, o.id, o.account.as_deref().unwrap_or("?"));
            }
            for o in &buys {
                println!("  COMPRA {:>4} x {:>6} ouro  id={}  conta={}", o.quantity, o.price, o.id, o.account.as_deref().unwrap_or("?"));
            }
        }
        Err(e) => eprintln!("Error fetching GE orders: {}", e),
    }
    match client.get_ge_history(code).await {
        Ok(h) if h.is_empty() => println!("  sem vendas nos últimos 7 dias"),
        Ok(h) => {
            // Últimas 5 vendas (a API não garante ordem; ordenamos por sold_at ISO, que ordena lexicograficamente).
            let mut h = h;
            h.sort_by(|a, b| b.sold_at.cmp(&a.sold_at));
            for e in h.iter().take(5) {
                println!("  vendido {:>4} x {:>6} ouro em {}", e.quantity, e.price, e.sold_at);
            }
        }
        Err(e) => eprintln!("Error fetching GE history: {}", e),
    }
}

pub async fn run<C: ActionClient + DataClient>(client: &C, character_name: &str, knowledge: &Knowledge, profile: &crate::brain::profile::CharacterProfile) {
    use std::io::{self, Write};

    // Banner de boas-vindas: contexto (quem você é) + o empurrão pro `help`.
    println!("ArtifactsMMO REPL — personagem: {}", character_name);
    println!("Digite `help` para ver os comandos, `quit` para sair.");

    loop {
        print!("> ");
        io::stdout().flush().unwrap(); // força o prompt a aparecer antes do input

        let mut input = String::new();
        let bytes_read = io::stdin().read_line(&mut input).unwrap();
        if bytes_read == 0 {
            // EOF (Ctrl+D): a entrada acabou, encerra o loop
            break;
        }

        match parse_command(&input) {
            Ok(Command::Status) => {
                match crate::game::status(client, character_name).await {
                    Ok(character) => {
                        println!("Character status: {:?}", character);
                        if let Some(t) = character.active_task() {
                            println!("Task: {} ({}) {}/{}", t.code, character.task_type, t.progress, t.total);
                        }
                    }
                    Err(e) => eprintln!("Error fetching status: {}", e),
                }
            }
            Ok(Command::Move { x, y }) => {
                match crate::game::move_to(client, character_name, x, y).await {
                    Ok(character) => println!("Moved to ({}, {}): {:?}", x, y, character),
                    Err(e) => eprintln!("Error moving: {}", e),
                }
            }
            Ok(Command::Gather) => {
                match crate::game::gather(client, character_name).await.map(|d| d.character) {
                    Ok(character) => println!("Gathered resources: {:?}", character),
                    Err(e) => eprintln!("Error gathering: {}", e),
                }
            }
            Ok(Command::Auto { cycles }) => {
                // move-once-gather-N: move ao tile de recurso UMA vez e coleta
                // `cycles` vezes (Some) ou pra sempre (None), sem re-mover nem reler
                // crenças entre gathers. É a otimização que corta os ~2-4s de espera
                // a mais por gather — ver run_gather_loop. `cycles` (Option<usize>)
                // mapeia direto pro `count` da função.
                let result = crate::brain::executor::run_gather_loop(
                    client,
                    character_name,
                    crate::brain::executor::DEMO_GATHER_TILE,
                    cycles,
                )
                .await;
                match result {
                    Ok(character) => println!("Auto finished: {:?}", character),
                    Err(e) => eprintln!("Auto stopped: {}", e),
                }
            }
            Ok(Command::Rest) => match crate::game::rest(client, character_name).await {
                Ok(c) => println!("Descansou: hp={}/{}", c.hp, c.max_hp),
                Err(e) => eprintln!("Error resting: {}", e),
            },
            Ok(Command::Equip { code, slot }) => {
                match crate::game::equip(client, character_name, &code, &slot, 1).await {
                    Ok(_) => println!("Equipado: {} ({})", code, slot),
                    Err(e) => eprintln!("Error equipping: {}", e),
                }
            }
            Ok(Command::Unequip { slot, quantity }) => {
                match crate::game::unequip(client, character_name, &slot, quantity).await {
                    Ok(_) => println!("Desequipado: {}", slot),
                    Err(e) => eprintln!("Error unequipping: {}", e),
                }
            }
            Ok(Command::TaskTrade { code, quantity }) => {
                match crate::game::task_trade(client, character_name, &code, quantity).await {
                    Ok(c) => match c.active_task() {
                        Some(t) => println!("Entregue {}x{}: {}/{}", code, quantity, t.progress, t.total),
                        None => println!("Entregue {}x{} (sem task ativa reportada)", code, quantity),
                    },
                    Err(e) => eprintln!("Error trading: {}", e),
                }
            }
            Ok(Command::TaskCancel) => {
                match crate::game::task_cancel(client, character_name).await {
                    Ok(c) => println!("Task cancelada. tasks_coin restantes: {}", c.quantity_of(crate::models::TASKS_COIN)),
                    Err(e) => eprintln!("Error cancelling task: {}", e),
                }
            }
            Ok(Command::TaskNew) => {
                match crate::game::task_new(client, character_name).await {
                    Ok(c) => match c.active_task() {
                        Some(t) => println!("Task aceita: {} ({}) 0/{}", t.code, c.task_type, t.total),
                        None => println!("Task aceita, mas o personagem não reporta task ativa: {:?}", c),
                    },
                    Err(e) => eprintln!("Error accepting task: {}", e),
                }
            }
            Ok(Command::TaskComplete) => {
                match crate::game::task_complete(client, character_name).await {
                    Ok(c) => println!("Task entregue. gold={} (nivel {})", c.gold, c.level),
                    Err(e) => eprintln!("Error completing task: {}", e),
                }
            }
            Ok(Command::Live { max_ticks }) => {
                live_loop(client, character_name, knowledge, profile, max_ticks).await;
            }
            Ok(Command::Where { code }) => {
                let tiles = knowledge.resource_tiles(&code);
                if tiles.is_empty() {
                    println!("{}: nenhum tile conhecido", code);
                } else {
                    // PERF: monta uma String só pra imprimir; cold path (comando manual).
                    let coords: Vec<String> = tiles.iter().map(|(x, y)| format!("({},{})", x, y)).collect();
                    println!("{}: {}", code, coords.join(", "));
                }
            }
            Ok(Command::GatherResource { code, n }) => {
                // PERF: lemos `status` UMA vez e reusamos (character.x, character.y)
                // como ponto de partida do A*. A alternativa (jogar os steps no
                // run_plan) faria um get_character extra no início — 1 round-trip
                // (~0,7s) jogado fora. Reusar o retorno é o mesmo hábito de guardar o
                // resultado numa variável em C#/Python/JS em vez de refazer a chamada.
                match crate::game::status(client, character_name).await {
                    Ok(character) => {
                        let start_pos = (character.x, character.y);
                        // Domínio de erro 1: PLANEJAMENTO (offline, antes de qualquer
                        // rede). PlanError é distinto do GameError da execução abaixo.
                        match crate::brain::planner::plan_gather(knowledge, &code, n, start_pos) {
                            Err(e) => eprintln!("Não foi possível planejar: {:?}", e),
                            Ok(steps) if steps.is_empty() => {
                                println!("Nada a coletar (n={} ou objetivo já satisfeito).", n);
                            }
                            Ok(steps) => {
                                println!(
                                    "Plano: {} steps a partir de ({},{}). Executando...",
                                    steps.len(), character.x, character.y
                                );
                                // Domínio de erro 2: EXECUÇÃO (na rede, por-passo).
                                for (i, step) in steps.iter().enumerate() {
                                    match crate::brain::executor::execute_step_resilient(
                                        client, character_name, step,
                                    ).await {
                                        Ok(_) => println!("[{}/{}] {:?} ✓", i + 1, steps.len(), step),
                                        Err(e) => {
                                            eprintln!("[{}/{}] {:?} ✗ — {}", i + 1, steps.len(), step, e);
                                            break; // aborta o resto do plano (L0 não re-planeja)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => eprintln!("Error fetching status: {}", e),
                }
            }
            Ok(Command::Plan { code, n }) => {
                // Lê a posição atual (o A* parte de onde você está). Dry-run: só
                // planeja e imprime — NÃO executa (nenhum cooldown gasto nesta fatia).
                match crate::game::status(client, character_name).await {
                    Ok(character) => {
                        let start_pos = (character.x, character.y);
                        match crate::brain::planner::plan_gather(knowledge, &code, n, start_pos) {
                            Ok(steps) => {
                                // PERF: monta Strings só para exibir; cold path (comando manual).
                                println!("Plano ({} steps) a partir de ({},{}):", steps.len(), character.x, character.y);
                                for (i, step) in steps.iter().enumerate() {
                                    println!("  {}. {:?}", i + 1, step);
                                }
                            }
                            Err(e) => eprintln!("Não foi possível planejar: {:?}", e),
                        }
                    }
                    Err(e) => eprintln!("Error fetching status: {}", e),
                }
            }
            Ok(Command::PlanFight { code, n }) => {
                match crate::game::status(client, character_name).await {
                    Ok(character) => {
                        let start_pos = (character.x, character.y);
                        match crate::brain::planner::plan_fight(knowledge, &code, n, start_pos) {
                            Ok(steps) => {
                                // PERF: monta Strings só para exibir; cold path (comando manual).
                                println!("Plano de combate ({} steps) a partir de ({},{}):", steps.len(), character.x, character.y);
                                for (i, step) in steps.iter().enumerate() {
                                    println!("  {}. {:?}", i + 1, step);
                                }
                            }
                            Err(e) => eprintln!("Não foi possível planejar: {:?}", e),
                        }
                    }
                    Err(e) => eprintln!("Error fetching status: {}", e),
                }
            }
            Ok(Command::CraftChain { code, n }) => {
                run_craft_chain(client, character_name, knowledge, &code, n).await;
            }
            Ok(Command::Fight) => {
                match crate::game::fight(client, character_name).await {
                    Ok(data) => {
                        // PERF: monta uma String só pra formatar os drops; cold path (comando manual).
                        match data.fight.characters.first() {
                            Some(result) => {
                                let drops: Vec<String> = result.drops.iter()
                                    .map(|d| format!("{}x{}", d.code, d.quantity))
                                    .collect();
                                println!(
                                    "Fight: {} em {} turnos contra {} — xp={} gold={} hp_final={} drops=[{}]",
                                    data.fight.result, data.fight.turns, data.fight.opponent,
                                    result.xp, result.gold, result.final_hp, drops.join(", ")
                                );
                            }
                            None => {
                                // Sem entrada por-personagem no resultado (não deveria ocorrer solo).
                                println!("Fight: {} em {} turnos contra {} (sem detalhes por personagem)",
                                    data.fight.result, data.fight.turns, data.fight.opponent);
                            }
                        }
                    }
                    Err(e) => eprintln!("Error fighting: {}", e),
                }
            }
            Ok(Command::Craft { code, quantity }) => {
                match crate::game::craft(client, character_name, &code, quantity).await {
                    Ok(data) => {
                        // PERF: monta uma String só pra formatar os itens; cold path (comando manual).
                        let items: Vec<String> = data.extra.details.items.iter()
                            .map(|i| format!("{}x{}", i.code, i.quantity))
                            .collect();
                        println!("Craft: xp={} itens=[{}]", data.extra.details.xp, items.join(", "));
                    }
                    Err(e) => eprintln!("Error crafting: {}", e),
                }
            }
            Ok(Command::Withdraw { code, quantity }) => {
                match crate::game::withdraw(client, character_name, &code, quantity).await {
                    Ok(data) => {
                        // PERF: monta Strings só pra formatar itens/banco; cold path (comando manual).
                        let items: Vec<String> = data.extra.items.iter()
                            .map(|i| format!("{}x{}", i.code, i.quantity))
                            .collect();
                        let bank: Vec<String> = data.extra.bank.iter()
                            .map(|i| format!("{}x{}", i.code, i.quantity))
                            .collect();
                        println!("Withdraw: sacado=[{}] banco=[{}]", items.join(", "), bank.join(", "));
                    }
                    Err(e) => eprintln!("Error withdrawing: {}", e),
                }
            }
            Ok(Command::Recycle { code, quantity }) => {
                match crate::game::recycle(client, character_name, &code, quantity).await {
                    Ok(data) => {
                        // PERF: monta uma String só pra formatar os itens; cold path (comando manual).
                        let items: Vec<String> = data.extra.details.items.iter()
                            .map(|i| format!("{}x{}", i.code, i.quantity))
                            .collect();
                        println!("Recycle: itens=[{}] gold={}", items.join(", "), data.extra.details.gold);
                    }
                    Err(e) => eprintln!("Error recycling: {}", e),
                }
            }
            Ok(Command::Use { code, quantity }) => {
                match crate::game::use_item(client, character_name, &code, quantity).await {
                    Ok(data) => println!("Use: {}x{} hp={}/{}", code, quantity, data.character.hp, data.character.max_hp),
                    Err(e) => eprintln!("Error using item: {}", e),
                }
            }
            Ok(Command::GeOrders { code }) => show_ge_orders(client, &code).await,
            Ok(Command::GeBuy { id, quantity }) => {
                match crate::game::ge_buy(client, character_name, &id, quantity).await {
                    Ok(d) => println!("GE compra: {}x{} a {} = {} ouro (ouro agora {})",
                        d.extra.order.code, d.extra.order.quantity, d.extra.order.price, d.extra.order.total_price, d.character.gold),
                    Err(e) => eprintln!("Error buying on GE: {}", e),
                }
            }
            Ok(Command::GeSell { code, quantity, price }) => {
                match crate::game::ge_create_sell_order(client, character_name, &code, quantity, price).await {
                    Ok(d) => println!("GE ordem de venda {} criada: {}x{} a {} (total {})",
                        d.extra.order.id, d.extra.order.code, d.extra.order.quantity, d.extra.order.price, d.extra.order.total_price),
                    Err(e) => eprintln!("Error creating sell order: {}", e),
                }
            }
            Ok(Command::GeCancel { id }) => {
                match crate::game::ge_cancel(client, character_name, &id).await {
                    Ok(d) => println!("GE ordem {} cancelada: {}x{} devolvido (ouro agora {})",
                        d.extra.order.id, d.extra.order.code, d.extra.order.quantity, d.character.gold),
                    Err(e) => eprintln!("Error cancelling order: {}", e),
                }
            }
            Ok(Command::NpcBuy { code, quantity }) => {
                match crate::game::npc_buy(client, character_name, &code, quantity).await {
                    Ok(d) => println!("NPC compra: {}x{} por {} {} (ouro agora {})",
                        d.extra.transaction.code, d.extra.transaction.quantity, d.extra.transaction.total_price,
                        d.extra.transaction.currency, d.character.gold),
                    Err(e) => eprintln!("Error buying from NPC: {}", e),
                }
            }
            Ok(Command::NpcSell { code, quantity }) => {
                match crate::game::npc_sell(client, character_name, &code, quantity).await {
                    Ok(d) => println!("NPC venda: {}x{} por {} {} (ouro agora {})",
                        d.extra.transaction.code, d.extra.transaction.quantity, d.extra.transaction.total_price,
                        d.extra.transaction.currency, d.character.gold),
                    Err(e) => eprintln!("Error selling to NPC: {}", e),
                }
            }
            Ok(Command::GoldDeposit { quantity }) => {
                match crate::game::deposit_gold(client, character_name, quantity).await {
                    Ok(d) => println!("Ouro depositado: {} (banco {}, personagem {})", quantity, d.extra.bank.quantity, d.character.gold),
                    Err(e) => eprintln!("Error depositing gold: {}", e),
                }
            }
            Ok(Command::GoldWithdraw { quantity }) => {
                match crate::game::withdraw_gold(client, character_name, quantity).await {
                    Ok(d) => println!("Ouro sacado: {} (banco {}, personagem {})", quantity, d.extra.bank.quantity, d.character.gold),
                    Err(e) => eprintln!("Error withdrawing gold: {}", e),
                }
            }
            Ok(Command::Help) => {
                // help_text() já termina em '\n' por linha; print! evita linha extra.
                print!("{}", help_text());
            }
            Ok(Command::Quit) => {
                println!("Exiting...");
                break;
            }
            Err(err_msg) => {
                eprintln!("{}", err_msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{character_at, gather_ok, move_ok, GameError, MockGameClient};
    use crate::models::{Character, Cooldown, RestData, RestPayload};
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{MapContent, MapInteractions, MapTile, Resource};

    // Mesmo mundo dos testes de brain::utility::tests::world() — um tile de
    // copper_rocks em (2,0) e um banco em (5,5). Reconstruído aqui porque
    // aquele `world()` é privado ao módulo de testes de utility.rs.
    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] }],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) }, ..Default::default() },
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) }, ..Default::default() },
            ],
            vec![],
            vec![],
        )
    }

    // Cooldown já expirado — mesmo truque de mock::past_cooldown (privado ao
    // módulo mock), reconstruído aqui pra montar respostas de ação com
    // Character customizado (past_cooldown/rest_ok/etc. fixam a posição).
    fn expired(reason: &str) -> Cooldown {
        Cooldown { total_seconds: 0, remaining_seconds: 0, expiration: "2000-01-01T00:00:00Z".to_string(), reason: reason.to_string() }
    }

    fn character_full_hp(x: i32, y: i32) -> Character {
        Character {
            name: "hero".to_string(), level: 1, hp: 100, max_hp: 100, x, y,
            inventory: Vec::new(), inventory_max_items: 100,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            ..Default::default() // task*: sem task ativa
        }
    }

    // ---------------- Histórico: o que o laço grava ----------------

    fn history_account(dir: &std::path::Path) -> (crate::brain::account::AccountHandle, crate::history::History) {
        let history = crate::history::History::open(dir, Some(9));
        let account = crate::brain::account::AccountHandle::new();
        account.install_history(history.clone());
        (account, history)
    }

    // Como `world()`, com `skin`: o alvo do histórico vem da cena, que ignora tile sem desenho.
    fn drawn(x: i32, y: i32, kind: &str, code: &str) -> MapTile {
        MapTile { x, y, skin: "s".into(), interactions: MapInteractions { content: Some(MapContent { type_: kind.into(), code: code.into() }) }, ..Default::default() }
    }

    fn drawn_world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] }],
            vec![drawn(2, 0, "resource", "copper_rocks"), drawn(5, 5, "bank", "bank")],
            vec![], vec![],
        )
    }

    // Cada linha da consulta como texto (uma coluna só).
    fn db(dir: &std::path::Path, sql: &str) -> Vec<String> {
        let conn = rusqlite::Connection::open(dir.join("history-s9.db")).unwrap();
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect()
    }

    const ACTIONS: &str = "SELECT character || '|' || kind || '|' || IFNULL(target, '-') || '|' || ok || '|' || IFNULL(xp, '-') || '|' || IFNULL(gold, '-') || '|' || IFNULL(error_code, '-') FROM action ORDER BY id";
    const ITEMS: &str = "SELECT code || 'x' || quantity FROM item ORDER BY rowid";
    const EVENTS: &str = "SELECT character || '|' || kind FROM event ORDER BY rowid";
    const CLOSE: std::time::Duration = std::time::Duration::from_secs(5);

    #[tokio::test]
    async fn historico_grava_move_e_coleta() {
        let dir = tempfile::tempdir().unwrap();
        let (account, history) = history_account(dir.path());
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(2, 0)));
        let mut data = gather_ok();
        data.extra.details = crate::models::SkillInfo { xp: 8, items: vec![crate::models::ItemStack { code: "copper_ore".into(), quantity: 1 }] };
        // O personagem devolvido segue no tile, para o alvo ser o do estado ANTERIOR ao passo.
        mock.push_gather(Ok(data));
        live_loop_shared(&mock, "hero", &drawn_world(), &crate::brain::profile::CharacterProfile::default(), Some(2), &account).await;
        assert!(history.close(CLOSE));
        assert_eq!(db(dir.path(), ACTIONS), ["hero|move|-|1|-|-|-", "hero|gather|copper_rocks|1|8|-|-"]);
        assert_eq!(db(dir.path(), ITEMS), ["copper_orex1"]);
        assert_eq!(db(dir.path(), "SELECT CAST(COUNT(*) AS TEXT) FROM level"), ["9"]);
    }

    #[tokio::test(start_paused = true)]
    async fn historico_grava_luta_com_drops() {
        let dir = tempfile::tempdir().unwrap();
        let (account, history) = history_account(dir.path());
        let k = Knowledge::build(vec![], vec![drawn(3, 0, "monster", "chicken")], vec![gear_chicken()], vec![]);
        let mut hero = stick_character(&[]);
        hero.x = 3;
        let mock = MockGameClient::new(hero.clone());
        mock.push_fight(Ok(crate::models::FightData {
            cooldown: expired("fight"),
            fight: crate::models::FightResult { result: "win".into(), turns: 2, opponent: "chicken".into(), logs: vec![],
                characters: vec![crate::models::FightCharResult { character_name: "hero".into(), xp: 12, gold: 3,
                    drops: vec![crate::models::ItemStack { code: "feather".into(), quantity: 2 }], final_hp: 100 }] },
            characters: vec![hero],
        }));
        live_loop_shared(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1), &account).await;
        assert!(history.close(CLOSE));
        assert_eq!(db(dir.path(), ACTIONS), ["hero|fight|chicken|1|12|3|-"], "{:?}", mock.calls());
        assert_eq!(db(dir.path(), ITEMS), ["featherx2"]);
    }

    #[tokio::test(start_paused = true)]
    async fn historico_grava_erro_uma_vez_e_o_disparo_do_breaker() {
        let dir = tempfile::tempdir().unwrap();
        let (account, history) = history_account(dir.path());
        let mock = MockGameClient::new(character_full_hp(2, 0));
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            mock.push_gather(Err(GameError::CharacterNotFound));
        }
        live_loop_shared(&mock, "hero", &drawn_world(), &crate::brain::profile::CharacterProfile::default(), None, &account).await;
        assert!(history.close(CLOSE));
        assert_eq!(db(dir.path(), ACTIONS), vec!["hero|gather|copper_rocks|0|-|-|498"; MAX_CONSECUTIVE_FAILURES as usize]);
        assert_eq!(db(dir.path(), EVENTS), ["hero|breaker_trip"]);
    }

    #[tokio::test(start_paused = true)]
    async fn historico_ignora_passo_sem_acao() {
        let dir = tempfile::tempdir().unwrap();
        let (account, history) = history_account(dir.path());
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Err(GameError::AlreadyAtDestination));
        live_loop_shared(&mock, "hero", &drawn_world(), &crate::brain::profile::CharacterProfile::default(), Some(1), &account).await;
        assert!(history.close(CLOSE));
        assert!(mock.calls().iter().any(|c| c.starts_with("move")), "{:?}", mock.calls());
        assert!(db(dir.path(), ACTIONS).is_empty());
    }

    #[tokio::test]
    async fn historico_quebrado_nao_muda_o_laco() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("history-s9.db"), b"isto nao e um banco de dados SQLite, so texto qualquer. ".repeat(4)).unwrap();
        let (account, history) = history_account(dir.path());
        assert_eq!(history.status(), Some(crate::history::Status::Unavailable));
        let without = two_tick_run(&crate::brain::account::AccountHandle::new()).await;
        assert_eq!(two_tick_run(&account).await, without);
    }

    #[tokio::test]
    async fn live_loop_stops_after_max_ticks() {
        // Personagem saudável, inventário vazio, nível suficiente pra coletar:
        // decide() só pontua Gather > 0 (Rest e Deposit ficam em 0, filtrados).
        // Tick 1: fora do tile (2,0) → Move. Tick 2 (após o move): já no tile
        // → Gather. max_ticks=2 deve parar exatamente aí, sem um 3º tick.
        let k = world();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(2, 0)));
        mock.push_gather(Ok(gather_ok()));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(2)).await;

        assert_eq!(
            mock.calls(),
            vec![
                "get_character(hero)".to_string(),
                "move_character(2,0)".to_string(),
                "gather()".to_string(),
            ]
        );
    }

    // Mesma fixture de `live_loop_stops_after_max_ticks` (Move, depois Gather), rodando com a conta dada.
    async fn two_tick_run(account: &crate::brain::account::AccountHandle) -> Vec<String> {
        let k = world();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(2, 0)));
        mock.push_gather(Ok(gather_ok()));
        live_loop_shared(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(2), account).await;
        mock.calls()
    }

    #[tokio::test]
    async fn live_loop_publishes_character_step_and_cooldown() {
        use protocol::EventPayload;
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        two_tick_run(&crate::brain::account::AccountHandle::with_telemetry(t.clone())).await;

        let snap = t.snapshot().unwrap();
        let hero = &snap.characters[0];
        assert!(hero.loaded);
        assert!(hero.step.is_some());
        assert!(hero.cooldown.is_some(), "o cooldown da ação é publicado antes da espera");
        assert!(snap.health.latency_ms.is_some());
        // Cada tick: StepStarted e, depois, StepFinished{ok} do MESMO passo.
        let steps: Vec<(u32, bool, Option<bool>)> = snap.recent_events.iter().filter_map(|e| match &e.payload {
            EventPayload::StepStarted { character, step } if character == "hero" => Some((step.tick, true, None)),
            EventPayload::StepFinished { character, step, ok, .. } if character == "hero" => Some((step.tick, false, Some(*ok))),
            _ => None,
        }).collect();
        assert_eq!(steps, vec![(1, true, None), (1, false, Some(true)), (2, true, None), (2, false, Some(true))]);
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_publishes_the_character_under_the_spec_name() {
        // A telemetria conhece o personagem pelo nome da spec; a API pode devolver outra grafia.
        // Só o 1º tick: o Move falha (sem resposta para publicar), então o que chega à UI é a
        // leitura do início do tick, na grafia da API.
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        let mock = MockGameClient::new(Character { name: "HERO".into(), ..character_at(0, 0) });
        // Uma por tentativa do retry do executor (folga; o que sobrar fica na fila).
        for _ in 0..10 { mock.push_move(Err(GameError::Api { code: 999, message: "falha de teste".into() })); }
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        live_loop_shared(&mock, "hero", &world(), &crate::brain::profile::CharacterProfile::default(), Some(1), &account).await;

        let hero = &t.snapshot().unwrap().characters[0];
        assert_eq!((hero.name.as_str(), hero.loaded), ("hero", true));
    }

    // ---- histórico de decisões (tela Decisões) ----

    #[tokio::test]
    async fn each_executed_step_records_one_decision_with_its_outcome() {
        use protocol::{DecisionSource, EventPayload};
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        two_tick_run(&crate::brain::account::AccountHandle::with_telemetry(t.clone())).await;
        let list = t.decisions("hero").unwrap();
        assert_eq!(list.iter().map(|d| (d.tick, d.source, d.x, d.hp, d.max_hp, d.bag_max)).collect::<Vec<_>>(),
            vec![(1, DecisionSource::Contest, 0, 100, 100, 100), (2, DecisionSource::Contest, 2, 100, 100, 100)]);
        for d in &list {
            assert_eq!(d.outcome.as_ref().map(|o| o.ok), Some(true));
            let chosen: Vec<_> = d.options.iter().filter(|o| o.chosen).map(|o| (o.kind.as_str(), o.target.as_str())).collect();
            assert_eq!(chosen, vec![("Gather", "copper_rocks")], "{:?}", d.options);
        }
        // O rótulo é o mesmo do passo mostrado na tela.
        let started: Vec<String> = t.snapshot().unwrap().recent_events.iter().filter_map(|e| match &e.payload {
            EventPayload::StepStarted { step, .. } => Some(step.label.clone()),
            _ => None,
        }).collect();
        assert_eq!(list.iter().map(|d| d.label.clone()).collect::<Vec<_>>(), started);
    }

    #[test]
    fn the_recorded_bag_is_as_full_as_the_bot_considers_it() {
        let inventory: Vec<crate::models::InventorySlot> = (0..20)
            .map(|i| crate::models::InventorySlot { slot: i, code: format!("c{i}"), quantity: 2 })
            .collect();
        let c = Character { inventory, ..character_full_hp(0, 0) };
        // 20 códigos distintos = slots cheios: o Deposit vê 100%, a tela também.
        assert_eq!(super::decision_of(&c, 1, protocol::DecisionSource::Contest, String::new()).bag_used, 100);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_step_records_the_error() {
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        let mock = MockGameClient::new(character_at(0, 0));
        for _ in 0..10 { mock.push_move(Err(GameError::Api { code: 999, message: "falha de teste".into() })); }
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        live_loop_shared(&mock, "hero", &world(), &crate::brain::profile::CharacterProfile::default(), Some(1), &account).await;
        let first = t.decisions("hero").unwrap()[0].clone();
        let outcome = first.outcome.expect("terminada");
        assert!(!outcome.ok && outcome.message.unwrap().contains("falha de teste"));
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_tick_is_recorded_as_a_wait() {
        use protocol::DecisionSource;
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        let mock = MockGameClient::new(Character { level: 0, ..character_full_hp(2, 0) });
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        live_loop_shared(&mock, "hero", &world(), &crate::brain::profile::CharacterProfile::default(), None, &account).await;
        let list = t.decisions("hero").unwrap();
        let first = &list[0];
        assert_eq!((first.source, first.label.as_str(), first.chain.len()), (DecisionSource::Wait, "idle", 0));
        // A espera vem da disputa: o que foi pontuado (tudo zero) é a resposta a "por que parado?".
        assert!(!first.options.is_empty() && first.options.iter().all(|o| !o.chosen && o.score <= 0.0), "{:?}", first.options);
        assert_eq!(first.outcome.as_ref().map(|o| o.ok), Some(false));
    }

    #[tokio::test(start_paused = true)]
    async fn a_proof_step_is_recorded_without_options() {
        use protocol::DecisionSource;
        let k = crate::brain::proof::tests::venom_world();
        let hero = venom_hero();
        let mock = venom_mock(&hero);
        mock.push_fight(Ok(venom_fight(&hero, "loss")));
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        run_venom(&mock, &k, &account, 3).await;
        let list = t.decisions("hero").unwrap();
        let proofs: Vec<_> = list.iter().filter(|d| d.source == DecisionSource::Proof).collect();
        assert_eq!(proofs.len(), 3, "mover, descansar, lutar: {list:?}");
        assert!(proofs.iter().all(|d| d.options.is_empty() && d.outcome.as_ref().is_some_and(|o| o.ok)));
    }

    #[tokio::test]
    async fn live_loop_with_disabled_telemetry_sends_the_same_actions() {
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        let on = two_tick_run(&crate::brain::account::AccountHandle::with_telemetry(t)).await;
        let off = two_tick_run(&crate::brain::account::AccountHandle::new()).await;
        assert!(!crate::brain::account::AccountHandle::new().telemetry().is_enabled());
        assert_eq!(crate::brain::account::AccountHandle::new().telemetry().decisions("hero"), None);
        assert_eq!(on, off);
        assert_eq!(off.len(), 3, "{off:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_breaks_idle_when_decide_returns_none() {
        // level: 0 → candidates() omite Gather; hp cheio → Rest pontua 0;
        // inventário vazio → Deposit pontua 0. decide() == None → idle imediato,
        // zero ações, só a leitura inicial de status.
        let k = world();
        let idle_character = Character {
            name: "hero".to_string(), level: 0, hp: 100, max_hp: 100, x: 0, y: 0,
            inventory: Vec::new(), inventory_max_items: 100,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            ..Default::default() // task*: sem task ativa
        };
        let mock = MockGameClient::new(idle_character);

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), None).await;

        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string()]);
    }

    #[tokio::test]
    async fn live_loop_feeds_returned_character_into_next_tick_decision() {
        // Prova que `character = c` é respeitado entre ticks: o personagem
        // inicial tem HP baixo (20/100) EM CIMA do tile de gather (2,0) — decide()
        // escolhe Rest (score de Rest > 0.5 nesse HP, Gather é 0.5 constante).
        // O rest() devolvido tem HP restaurado a 100 na MESMA posição (2,0). Se o
        // loop reusasse o Character CONGELADO (bug: sem `character = c`), o tick 2
        // ainda veria hp=20 → decidiria Rest de novo → chamaria rest() outra vez.
        // Com a reatribuição correta, o tick 2 vê hp=100 → decide Gather → como já
        // está no tile, chama gather() (não rest()). As sequências de .calls()
        // divergem exatamente nesse ponto, expondo o bug de snapshot congelado.
        let k = world();
        let low_hp_on_tile = Character {
            name: "hero".to_string(), level: 1, hp: 20, max_hp: 100, x: 2, y: 0,
            inventory: Vec::new(), inventory_max_items: 100,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            ..Default::default() // task*: sem task ativa
        };
        let mock = MockGameClient::new(low_hp_on_tile);
        mock.push_rest(Ok(RestData { cooldown: expired("rest"), character: character_full_hp(2, 0), extra: RestPayload { hp_restored: 0 } }));
        mock.push_gather(Ok(gather_ok()));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(2)).await;

        assert_eq!(
            mock.calls(),
            vec![
                "get_character(hero)".to_string(),
                "rest()".to_string(),
                "gather()".to_string(),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_trips_circuit_breaker_after_consecutive_failures() {
        // Personagem já no tile de gather: decide() escolhe Gather → Step::Gather
        // direto. Todo gather() enfileirado falha com um erro FATAL
        // (CharacterNotFound não é transitório — execute_step_resilient não
        // retenta). O circuit-breaker deve parar exatamente após
        // MAX_CONSECUTIVE_FAILURES tentativas, relendo o estado entre cada uma.
        let k = world();
        let mock = MockGameClient::new(character_full_hp(2, 0));
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            mock.push_gather(Err(GameError::CharacterNotFound));
        }

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), None).await;

        let mut expected = Vec::new();
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            expected.push("get_character(hero)".to_string());
            expected.push("gather()".to_string());
        }
        assert_eq!(mock.calls(), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_circuit_breaker_records_telemetry_trip() {
        let k = world();
        let mock = MockGameClient::new(character_full_hp(2, 0));
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            mock.push_gather(Err(GameError::CharacterNotFound));
        }
        let t = crate::telemetry::Telemetry::enabled(&[("hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        crate::logging::capture::start();

        let end = live_loop_shared(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), None, &account).await;

        assert_eq!(end, crate::supervisor::RunEnd::Stopped);
        let records = crate::logging::capture::take();
        let summary = records.iter().find(|r| r.message.starts_with("live: parando")).expect("resumo de parada");
        assert_eq!(summary.level, tracing::Level::WARN, "{}", summary.line());
        let snap = t.snapshot().unwrap();
        assert_eq!(snap.health.circuit_breaker_total, 1);
        assert_eq!(snap.health.circuit_breaker_trips.len(), 1);
        assert_eq!(snap.health.circuit_breaker_trips[0].character, "hero");
        assert!(!snap.health.circuit_breaker_trips[0].reason.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_reports_how_it_ended() {
        use crate::supervisor::RunEnd;
        let k = world();
        let p = crate::brain::profile::CharacterProfile::default();
        // Limite de ticks → fim normal.
        let mock = MockGameClient::new(character_full_hp(2, 0));
        mock.push_gather(Ok(gather_ok()));
        assert_eq!(live_loop(&mock, "hero", &k, &p, Some(1)).await, RunEnd::Finished);
        // Idle esgotado → Idle (o supervisor dorme e reinicia; review final I1).
        let idle = MockGameClient::new(Character { level: 0, ..character_full_hp(0, 0) });
        assert_eq!(live_loop(&idle, "hero", &k, &p, None).await, RunEnd::Idle);
        // Personagem que não existe (498 na leitura inicial) → NotFound (para de vez).
        let sim = crate::client::SimClient::new(board_world(), vec![], vec![]);
        assert_eq!(live_loop(&sim, "Typo", board_world(), &p, None).await, RunEnd::NotFound);
        // Circuit-breaker → parada reiniciável.
        let failing = MockGameClient::new(character_full_hp(2, 0));
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            failing.push_gather(Err(GameError::CharacterNotFound));
        }
        assert_eq!(live_loop(&failing, "hero", &k, &p, None).await, RunEnd::Stopped);
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_runs_under_supervisor_with_shared_client() {
        // Prova de compilação + comportamento: o future do live_loop é Send + 'static quando
        // o cliente e o Knowledge vêm por Arc — dá para entregá-lo ao supervisor (tokio::spawn).
        let k = std::sync::Arc::new(world());
        let mock = std::sync::Arc::new(MockGameClient::new(character_full_hp(2, 0)));
        mock.push_gather(Ok(gather_ok()));
        mock.push_gather(Ok(gather_ok()));
        let (c, kk) = (mock.clone(), k.clone());
        let run_one = move |spec: crate::brain::profile::CharacterSpec| {
            let (c, kk) = (c.clone(), kk.clone());
            async move {
                let p = crate::brain::profile::CharacterProfile::for_role(spec.role);
                live_loop(&*c, &spec.name, &kk, &p, Some(1)).await
            }
        };
        let specs = crate::brain::profile::parse_characters("hero,hero2").unwrap();
        crate::supervisor::supervise(specs, run_one, crate::supervisor::RestartPolicy::default()).await;
        let calls = mock.calls();
        assert!(calls.contains(&"get_character(hero)".to_string()));
        assert!(calls.contains(&"get_character(hero2)".to_string()));
        assert_eq!(calls.iter().filter(|c| *c == "gather()").count(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_resets_failure_streak_on_success() {
        // 2 falhas, 1 sucesso, e o teto (max_ticks=1) interrompe antes do
        // circuit-breaker disparar — prova que o sucesso no meio zerou a
        // contagem de falhas CONSECUTIVAS (2 falhas isoladas não são
        // MAX_CONSECUTIVE_FAILURES seguidas).
        let k = world();
        let mock = MockGameClient::new(character_full_hp(2, 0));
        mock.push_gather(Err(GameError::CharacterNotFound));
        mock.push_gather(Err(GameError::CharacterNotFound));
        mock.push_gather(Ok(gather_ok()));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        let gathers = mock.calls().iter().filter(|c| *c == "gather()").count();
        assert_eq!(gathers, 3); // 2 falhas + 1 sucesso, sem disparar o breaker
    }

    fn action_records() -> Vec<crate::logging::Record> {
        crate::logging::capture::take().into_iter()
            .filter(|r| r.field("event") == Some(&serde_json::json!("action"))).collect()
    }

    #[tokio::test]
    async fn each_action_logs_exactly_one_action_record() {
        let k = world();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(2, 0)));
        mock.push_gather(Ok(gather_ok()));
        crate::logging::capture::start();
        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(2)).await;
        let r = action_records();
        assert_eq!(r.len(), 2, "{r:?}");
        for (i, (a, kind)) in r.iter().zip(["move", "gather"]).enumerate() {
            assert_eq!(a.level, tracing::Level::INFO);
            assert_eq!(a.target, crate::logging::ACTION_TARGET);
            assert_eq!(a.character.as_deref(), Some("hero"));
            assert_eq!(a.field("tick"), Some(&serde_json::json!(i + 1)));
            assert_eq!(a.field("action"), Some(&serde_json::json!(kind)));
            assert_eq!(a.field("ok"), Some(&serde_json::json!(true)));
            assert!(a.field("duration_ms").is_some_and(|v| v.is_u64()), "{a:?}");
            assert!(a.field("error_code").is_none(), "{a:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn failed_action_record_has_code_and_error() {
        let k = world();
        let mock = MockGameClient::new(character_full_hp(2, 0));
        mock.push_gather(Err(GameError::CharacterNotFound));
        mock.push_gather(Ok(gather_ok()));
        crate::logging::capture::start();
        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;
        let r = action_records();
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!(r[0].level, tracing::Level::WARN);
        assert_eq!(r[0].field("ok"), Some(&serde_json::json!(false)));
        assert_eq!(r[0].field("error_code"), Some(&serde_json::json!(498)));
        assert!(r[0].field("error").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())), "{r:?}");
    }

    fn craft_world_for_repl() -> Knowledge {
        let item = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "weaponcrafting".to_string(), level: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_bar".to_string(), quantity: 6 }],
                quantity: 1,
            }),
        };
        Knowledge::build(
            vec![],
            vec![
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) }, ..Default::default() },
                MapTile { x: 7, y: 7, interactions: MapInteractions { content: Some(MapContent { type_: "workshop".to_string(), code: "weaponcrafting".to_string() }) }, ..Default::default() },
            ],
            vec![],
            vec![item],
        )
    }

    fn character_with_inventory_and_pos(slots: &[(&str, i32)], x: i32, y: i32) -> Character {
        Character {
            name: "hero".to_string(), level: 1, hp: 100, max_hp: 100, x, y,
            inventory: slots.iter().enumerate().map(|(i, (code, qty))| crate::models::InventorySlot {
                slot: i as i32, code: code.to_string(), quantity: *qty,
            }).collect(),
            inventory_max_items: 100,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            ..Default::default() // task*: sem task ativa
        }
    }

    // Mundo de gear para o live_loop: chicken em (3,0) (30 HP, 5 earth), banco opcional em (5,5),
    // graveto (4) e adaga (6) sem receita (fora do CRAFT_TARGET, nada de leitura de déficit).
    fn gear_chicken() -> crate::world::models::Monster {
        crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
        }
    }

    fn gear_world_for_repl(with_bank: bool) -> Knowledge {
        let weapon = |code: &str, attack: i32| crate::world::models::Item { conditions: vec![],
            effects: vec![crate::world::models::Effect { code: "attack_earth".into(), value: attack }],
            code: code.into(), name: code.into(), level: 1, type_: "weapon".into(), subtype: String::new(), craft: None,
        };
        let chicken = gear_chicken();
        let mut tiles = vec![MapTile { x: 3, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "monster".into(), code: "chicken".into() }) }, ..Default::default() }];
        if with_bank {
            tiles.push(MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".into(), code: "bank".into() }) }, ..Default::default() });
        }
        Knowledge::build(vec![], tiles, vec![chicken], vec![weapon("wooden_stick", 4), weapon("iron_dagger", 6)])
    }

    // Personagem com o graveto vestido: o payload da API já inclui o ataque do gear.
    fn stick_character(inv: &[(&str, i32)]) -> Character {
        let mut c = character_with_inventory_and_pos(inv, 0, 0);
        c.weapon_slot = "wooden_stick".into();
        c.attack_earth = 4;
        c
    }

    #[tokio::test]
    async fn live_loop_equips_better_weapon_from_inventory() {
        let k = gear_world_for_repl(false);
        let mock = MockGameClient::new(stick_character(&[("iron_dagger", 1)]));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        // 1 tick basta: EquipLoadout (0.65) vence Fight/Gather (0.5).
        assert!(mock.calls().contains(&"equip(hero,iron_dagger,weapon,1)".to_string()));
    }

    #[tokio::test(start_paused = true)]
    async fn skip_list_blocks_refused_equip_and_loop_survives() {
        // A API recusa o 1º equip: entra no skip-list, não conta para o circuit-breaker,
        // não é re-oferecido, e o loop segue com a luta usando o gear atual.
        let k = gear_world_for_repl(false);
        let mock = MockGameClient::new(stick_character(&[("iron_dagger", 1)]));
        mock.push_equip(Err(GameError::Api { code: 491, message: "slot".into() }));
        mock.push_move(Ok(move_ok(3, 0)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "equip(hero,iron_dagger,weapon,1)".to_string(),
            "move_character(3,0)".to_string(),
        ]);
    }

    #[tokio::test(start_paused = true)]
    async fn transient_equip_error_is_not_blacklisted() {
        // Erro não-recusa (5xx do servidor): caminho normal de falha (relê o estado, backoff)
        // e o MESMO equip é tentado de novo — não vai para o skip-list.
        let k = gear_world_for_repl(false);
        let mock = MockGameClient::new(stick_character(&[("iron_dagger", 1)]));
        mock.push_equip(Err(GameError::Api { code: 500, message: "boom".into() }));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "equip(hero,iron_dagger,weapon,1)".to_string(),
            "get_character(hero)".to_string(),
            "equip(hero,iron_dagger,weapon,1)".to_string(),
        ]);
    }

    #[tokio::test(start_paused = true)]
    async fn failed_withdraw_invalidates_bank_cache_and_does_not_repeat_same_plan() {
        // Cache do banco velho: o saque falha. O tick seguinte relê o banco e NÃO repete o
        // mesmo saque (código no skip de saque) — segue para a luta com o gear atual.
        let k = gear_world_for_repl(true);
        let mut at_bank = stick_character(&[]);
        (at_bank.x, at_bank.y) = (5, 5);
        let mock = MockGameClient::new(at_bank);
        mock.set_bank_items(vec![crate::models::ItemStack { code: "iron_dagger".into(), quantity: 1 }]);
        mock.push_withdraw(Err(GameError::MissingItems { message: "not in bank".into() }));
        mock.push_move(Ok(move_ok(3, 0)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "get_bank_items()".to_string(),
            "withdraw(hero)".to_string(),
            // 478 no saque = vista velha do banco (review final I2): sem strike; relê o personagem
            // (um saque de vários itens pode ter trazido os primeiros — re-review), relê o banco e
            // não repete o plano.
            "get_character(hero)".to_string(),
            "get_bank_items()".to_string(),
            "move_character(3,0)".to_string(),
        ]);
    }

    #[tokio::test]
    async fn live_loop_reads_bank_gear_once_and_withdraws_for_loadout() {
        // Adaga só no banco: 1 leitura do banco inteiro (cacheada), vai ao banco e saca.
        let k = gear_world_for_repl(true);
        let mock = MockGameClient::new(stick_character(&[]));
        mock.set_bank_items(vec![crate::models::ItemStack { code: "iron_dagger".into(), quantity: 1 }]);
        let mut at_bank = stick_character(&[]);
        (at_bank.x, at_bank.y) = (5, 5);
        mock.push_move(Ok(crate::models::MoveData { cooldown: expired("movement"), character: at_bank, extra: crate::models::Empty {} }));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(2)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "get_bank_items()".to_string(),
            "move_character(5,5)".to_string(),
            "withdraw(hero)".to_string(),
        ]);
    }

    // Mundo do AcquireGear: chicken (3,0) vencível com o graveto, wolf (7,7) só com a espada
    // de cobre (10 copper_ore, weaponcrafting 1, workshop em (1,1)). Sem banco.
    fn acquire_world_for_repl() -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Effect, Item, Monster, RecipeItem, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32| Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.into(), name: code.into(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
        };
        let weapon = |code: &str, attack: i32, craft: Option<CraftInfo>| Item { conditions: vec![],
            effects: vec![Effect { code: "attack_earth".into(), value: attack }],
            code: code.into(), name: code.into(), level: 1, type_: "weapon".into(), subtype: String::new(), craft,
        };
        let recipe = CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "copper_ore".into(), quantity: 10 }] };
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"),
                 tile(2, 0, "resource", "copper_rocks"), tile(1, 1, "workshop", "weaponcrafting")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            vec![weapon("wooden_stick", 4, None), weapon("copper_sword", 20, Some(recipe))],
        )
    }

    #[tokio::test(start_paused = true)]
    async fn failed_gear_craft_goal_is_skipped_and_loop_survives() {
        // No workshop com o minério: GearCraft da espada. A API recusa o craft (478): a meta
        // vai para o skip de gear, não volta, e o loop segue lutando com o gear atual.
        let k = acquire_world_for_repl();
        let mut c = stick_character(&[("copper_ore", 10)]);
        (c.x, c.y) = (1, 1);
        (c.mining_level, c.weaponcrafting_level) = (1, 1);
        let mock = MockGameClient::new(c);
        mock.push_craft(Err(GameError::MissingItems { message: "missing".into() }));
        mock.push_move(Ok(move_ok(3, 0)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "craft(hero)".to_string(),
            "move_character(3,0)".to_string(),
        ]);
    }

    // Mundo da slice 3 para o live_loop: a espada pede 2 barras (mining) e weaponcrafting 3;
    // wc_kit (weaponcrafting 1, 1 ore, sem slot) treina weaponcrafting. Sem banco.
    fn deep_world_for_repl() -> Knowledge { deep_world_for_repl_with(vec![]) }
    // deep_world_for_repl + tiles extras (GE / NPC da economia).
    fn deep_world_for_repl_with(extra: Vec<MapTile>) -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Effect, Item, Monster, RecipeItem, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32| Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.into(), name: code.into(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
        };
        let item = |code: &str, type_: &str, attack: i32, craft: Option<(&str, i32, &str, i32)>| Item { conditions: vec![],
            effects: if attack > 0 { vec![Effect { code: "attack_earth".into(), value: attack }] } else { vec![] },
            code: code.into(), name: code.into(), level: 1, type_: type_.into(), subtype: String::new(),
            craft: craft.map(|(skill, level, ing, q)| CraftInfo { skill: skill.into(), level, quantity: 1,
                items: vec![RecipeItem { code: ing.into(), quantity: q }] }),
        };
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            [vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(2, 0, "resource", "copper_rocks"),
                 tile(1, 0, "workshop", "mining"), tile(1, 1, "workshop", "weaponcrafting")], extra].concat(),
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            vec![item("wooden_stick", "weapon", 4, None), item("copper_ore", "resource", 0, None),
                 item("copper_bar", "resource", 0, Some(("mining", 1, "copper_ore", 3))),
                 item("copper_sword", "weapon", 20, Some(("weaponcrafting", 3, "copper_bar", 2))),
                 item("wc_kit", "resource", 0, Some(("weaponcrafting", 1, "copper_ore", 1)))],
        )
    }

    #[tokio::test(start_paused = true)]
    async fn failed_train_step_goes_to_skip_list_and_loop_survives() {
        // No recurso, a meta (espada) está bloqueada por weaponcrafting → Train coleta o insumo do
        // kit. A API recusa a coleta: a META vai para o skip da sessão (sem strike no breaker,
        // sem backoff/releitura) e o loop segue lutando com o gear atual.
        let k = deep_world_for_repl();
        let mut c = stick_character(&[]);
        (c.x, c.y) = (2, 0);
        (c.mining_level, c.weaponcrafting_level) = (1, 1);
        let mock = MockGameClient::new(c);
        mock.push_gather(Err(GameError::SkillLevelTooLow { message: "skill".into() }));
        mock.push_move(Ok(move_ok(3, 0)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "gather()".to_string(),
            "move_character(3,0)".to_string(),
        ]);
    }

    // Mundo do treino de papel (slice 5): wc_kit (weaponcrafting 1, 1 minério) sem meta de gear
    // (nenhum gear craftável); chicken (3,0) vencível com o graveto; copper_rocks (2,0).
    fn role_world_for_repl() -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Effect, Item, Monster, RecipeItem, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let item = |code: &str, type_: &str, attack: i32, craft: Option<CraftInfo>| Item { conditions: vec![],
            effects: if attack > 0 { vec![Effect { code: "attack_earth".into(), value: attack }] } else { vec![] },
            code: code.into(), name: code.into(), level: 1, type_: type_.into(), subtype: String::new(), craft };
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(2, 0, "resource", "copper_rocks"), tile(1, 1, "workshop", "weaponcrafting")],
            vec![Monster { critical_strike: 0, initiative: 0, effects: vec![], code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
                attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
                res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![] }],
            vec![item("wooden_stick", "weapon", 4, None), item("copper_ore", "resource", 0, None),
                 item("wc_kit", "resource", 0, Some(CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1,
                     items: vec![RecipeItem { code: "copper_ore".into(), quantity: 1 }] }))],
        )
    }
    // Artesão no workshop com 1 minério: weaponcrafting 1 é a skill principal mais baixa (as
    // outras em 5, sem receitas) → treino de papel = craft do wc_kit.
    fn role_crafter() -> Character {
        let mut c = stick_character(&[("copper_ore", 1)]);
        (c.x, c.y) = (1, 1);
        (c.mining_level, c.weaponcrafting_level, c.gearcrafting_level, c.jewelrycrafting_level) = (1, 1, 5, 5);
        c
    }

    #[test]
    fn role_training_stops_at_target_level_and_resets_goal_budget() {
        use crate::brain::budget::{BudgetVerdict, GoalBudget};
        use crate::brain::training::{TrainAction, TrainPlan, XpModel};
        use crate::brain::utility::RoleTrainGoal;
        let goal = |target: i32, effort: f64, product: Option<&str>| RoleTrainGoal {
            skill: "gearcrafting".into(), target_level: target,
            plan: TrainPlan { skill: "gearcrafting".into(),
                action: match product {
                    Some(p) => TrainAction::Craft { item: p.into(), tile: (1, 2) },
                    None => TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) },
                },
                xp_per_action: 10.0, actions_to_target: effort, xp_model: XpModel::Gather { resource_level: 1 } },
        };
        let key = "role-train:gearcrafting";
        let lvl = |l: i32| crate::models::Skills { gearcrafting: l, ..Default::default() };
        let (mut b, mut starts, mut products) = (GoalBudget::new(), Vec::new(), Vec::new());
        track_role_train(&mut b, &mut starts, &mut products, &lvl(1), Some(&goal(2, 10.0, Some("gc_kit"))), 0);
        for _ in 0..10 { b.record(key, true); }
        assert_eq!(b.spent(key), 10);
        assert_eq!(products, vec!["gc_kit".to_string()], "produto do treino registrado na sessão");
        // Ainda no nível 1: a mesma entrada (o alvo do início é 2).
        track_role_train(&mut b, &mut starts, &mut products, &lvl(1), Some(&goal(2, 10.0, Some("gc_kit"))), 1);
        assert_eq!(b.spent(key), 10);
        // Alvo do início alcançado (nível 2): entrada esquecida; a meta nova (alvo 3) começa do zero.
        track_role_train(&mut b, &mut starts, &mut products, &lvl(2), Some(&goal(3, 400.0, Some("gc_ring"))), 2);
        assert_eq!(b.spent(key), 0);
        assert_eq!(products, vec!["gc_kit".to_string(), "gc_ring".to_string()]);
        // Orçamento do papel capado em 300 (esforço 400 daria 800 com a regra de gear).
        for _ in 0..300 { assert_eq!(b.record(key, true), BudgetVerdict::Ok); }
        assert!(matches!(b.record(key, true), BudgetVerdict::Exhausted { budget: 300, .. }));
        // Sem meta (ex.: Fighter): nada a registrar, nada muda.
        track_role_train(&mut b, &mut starts, &mut products, &lvl(3), None, 3);
        assert_eq!(products.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn role_training_counts_toward_goal_budget_and_skips_on_failure() {
        use crate::brain::profile::{CharacterProfile, Role};
        let k = role_world_for_repl();
        let crafter = CharacterProfile::for_role(Role::Crafter);
        // (1) Recusa de regra no craft do treino: a meta role-train:weaponcrafting sai pela sessão
        // (sem strike) e o loop segue com a luta comum.
        let mock = MockGameClient::new(role_crafter());
        mock.push_craft(Err(GameError::SkillLevelTooLow { message: "skill".into() }));
        mock.push_move(Ok(move_ok(3, 0)));
        live_loop(&mock, "hero", &k, &crafter, Some(1)).await;
        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string(), "craft(hero)".to_string(), "move_character(3,0)".to_string()]);

        // (2) Orçamento: o craft SEMPRE dá certo mas nada muda (o insumo nunca é consumido): sem
        // falha não há skip-list; o orçamento (2× o esforço inicial) corta a meta e a luta volta.
        let c = role_crafter();
        let plan = crate::brain::training::best_training(&k, &c.skills(), &c.skill_xp(), "weaponcrafting",
            1 + crate::brain::utility::ROLE_TRAIN_STEP, &c.inventory, &[], (1, 1)).expect("plano de treino");
        let budget = crate::brain::budget::role_budget_for(plan.actions_to_target) as usize;
        let mock = MockGameClient::new(c.clone());
        for _ in 0..=budget {
            mock.push_craft(Ok(crate::models::CraftData { cooldown: expired("crafting"), character: c.clone(),
                extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 0, items: vec![] } } }));
        }
        mock.push_move(Ok(move_ok(3, 0)));
        live_loop(&mock, "hero", &k, &crafter, Some(budget + 2)).await;
        let mut expected = vec!["get_character(hero)".to_string()];
        expected.extend(std::iter::repeat_n("craft(hero)".to_string(), budget + 1));
        expected.push("move_character(3,0)".to_string());
        assert_eq!(mock.calls(), expected);

        // (3) Controle: o generalista (sem papel) com o mesmo estado só luta — nada de treino.
        let mock = MockGameClient::new(role_crafter());
        mock.push_move(Ok(move_ok(3, 0)));
        live_loop(&mock, "hero", &k, &CharacterProfile::default(), Some(1)).await;
        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string(), "move_character(3,0)".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn non_transient_train_failure_skips_goal_for_a_window() {
        // Erro de estado (497 mochila cheia): sem strike (re-review: é estado), janela ociosa e
        // releitura; a meta sai por uma janela — o mesmo passo não é repetido no tick seguinte.
        let k = deep_world_for_repl();
        let mut c = stick_character(&[]);
        (c.x, c.y) = (2, 0);
        (c.mining_level, c.weaponcrafting_level) = (1, 1);
        let mock = MockGameClient::new(c);
        mock.push_gather(Err(GameError::InventoryFull));
        mock.push_move(Ok(move_ok(3, 0)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "gather()".to_string(),
            "get_character(hero)".to_string(),
            "move_character(3,0)".to_string(),
        ]);
    }

    #[tokio::test(start_paused = true)]
    async fn transient_server_error_on_gear_step_retries_without_skipping_goal() {
        // Review final (F4): 5xx/rede num passo de Train/Gear* NÃO tira a meta (nem por janela):
        // 1 strike + backoff + releitura, e no tick seguinte o MESMO passo é tentado de novo.
        let k = deep_world_for_repl();
        let mut c = stick_character(&[]);
        (c.x, c.y) = (2, 0);
        (c.mining_level, c.weaponcrafting_level) = (1, 1);
        let mock = MockGameClient::new(c);
        mock.push_gather(Err(GameError::Api { code: 500, message: "boom".into() }));
        mock.push_gather(Ok(gather_ok()));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "gather()".to_string(),
            "get_character(hero)".to_string(),
            "gather()".to_string(),
        ]);
    }

    // Personagem no recurso com a meta espada (acquire_world): o passo de gear é GearGather.
    fn gear_gatherer() -> Character {
        let mut c = stick_character(&[]);
        (c.x, c.y) = (2, 0);
        (c.mining_level, c.weaponcrafting_level) = (1, 1);
        c
    }

    #[tokio::test(start_paused = true)]
    async fn transient_gear_failure_still_counts_breaker_strike() {
        // G3: o 5xx num passo de gear não tira a meta, mas CONTA no circuit-breaker: strike +
        // backoff crescente (10s, 20s) + releitura. Prova pelo tempo virtual: 2 falhas seguidas
        // = 30s de backoff; se o strike não contasse, o backoff seria 0.
        let k = acquire_world_for_repl();
        let mock = MockGameClient::new(gear_gatherer());
        mock.push_gather(Err(GameError::Api { code: 500, message: "boom".into() }));
        mock.push_gather(Err(GameError::Api { code: 503, message: "busy".into() }));
        mock.push_gather(Ok(crate::models::GatherData {
            cooldown: expired("gathering"), character: gear_gatherer(),
            extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 0, items: vec![] } },
        }));
        let t0 = tokio::time::Instant::now();

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(), "gather()".to_string(),
            "get_character(hero)".to_string(), "gather()".to_string(),
            "get_character(hero)".to_string(), "gather()".to_string(),
        ]);
        let waited = t0.elapsed().as_secs();
        assert_eq!(waited, FAIL_BACKOFF_SECS * (1 + 2), "backoff de 2 strikes consecutivos");
    }

    #[tokio::test(start_paused = true)]
    async fn five_consecutive_5xx_on_gear_step_trip_circuit_breaker() {
        // G3: o mesmo passo de gear repetido (a meta fica, F4) não pode girar para sempre numa
        // pane: MAX_CONSECUTIVE_FAILURES 5xx seguidos disparam o circuit-breaker e o loop para.
        let k = acquire_world_for_repl();
        let mock = MockGameClient::new(gear_gatherer());
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            mock.push_gather(Err(GameError::Api { code: 500, message: "boom".into() }));
        }

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), None).await;

        let mut expected = Vec::new();
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            expected.push("get_character(hero)".to_string());
            expected.push("gather()".to_string());
        }
        assert_eq!(mock.calls(), expected, "5 tentativas do MESMO passo de gear e parada");
    }

    #[tokio::test(start_paused = true)]
    async fn budget_exhaustion_skips_goal_and_task_fights_resume() {
        // G1: a coleta da meta (espada, 10 ore, esforço ~11 → orçamento = piso 40) SEMPRE dá certo
        // mas o minério nunca chega (drop mal modelado). Sem falha não há skip-list; o orçamento
        // corta a meta na 41ª ação e a luta da task (chicken) volta no tick seguinte.
        let k = acquire_world_for_repl();
        let mut c = stick_character(&[]);
        (c.x, c.y) = (2, 0);
        (c.mining_level, c.weaponcrafting_level) = (1, 1);
        (c.task, c.task_type, c.task_progress, c.task_total) = ("chicken".into(), "monsters".into(), 0, 100);
        let budget = crate::brain::budget::GEAR_BUDGET_MIN_ACTIONS as usize;
        let mock = MockGameClient::new(c.clone());
        for _ in 0..=budget {
            mock.push_gather(Ok(crate::models::GatherData {
                cooldown: expired("gathering"),
                character: c.clone(), // mesmo inventário: nenhum progresso
                extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 0, items: vec![] } },
            }));
        }
        mock.push_move(Ok(move_ok(3, 0)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(budget + 2)).await;

        let mut expected = vec!["get_character(hero)".to_string()];
        expected.extend(std::iter::repeat_n("gather()".to_string(), budget + 1));
        expected.push("move_character(3,0)".to_string());
        assert_eq!(mock.calls(), expected);
    }

    #[test]
    fn step_counts_records_deposit_except_and_train() {
        let mut counts = StepCounts::default();
        counts.record(&crate::brain::step::Step::DepositExcept { keep: vec![] });
        counts.record_train();
        assert_eq!(counts.deposit, 1);
        assert!(counts.summary().contains("train=1"), "{}", counts.summary());
    }

    #[test]
    fn step_counts_records_market_steps() {
        use crate::brain::step::Step;
        let mut counts = StepCounts::default();
        counts.record(&Step::GeBuy { id: "o".into(), quantity: 1 });
        counts.record(&Step::NpcBuy { code: "a".into(), quantity: 1 });
        counts.record(&Step::GeCreateSell { code: "a".into(), quantity: 1, price: 2 });
        counts.record(&Step::NpcSell { code: "a".into(), quantity: 1 });
        counts.record(&Step::NpcSell { code: "a".into(), quantity: 1 });
        counts.record(&Step::GeCancel { id: "o".into() });
        assert!(counts.summary().ends_with("ge_buy=1 npc_buy=1 ge_sell=1 npc_sell=2 ge_cancel=1 gold_withdraw=0"), "{}", counts.summary());
    }

    #[tokio::test]
    async fn live_loop_crafts_when_materials_in_hand_and_workshop_known() {
        let k = craft_world_for_repl();
        let character = character_with_inventory_and_pos(&[("copper_bar", 6)], 7, 7);
        let mock = MockGameClient::new(character);

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(1)).await;

        assert_eq!(
            mock.calls(),
            vec!["get_character(hero)".to_string(), "craft(hero)".to_string()]
        );
    }

    #[tokio::test]
    async fn live_loop_withdraws_when_bank_covers_deficit() {
        let k = craft_world_for_repl();
        let mock = MockGameClient::new(character_at(0, 0)); // inventário vazio
        mock.set_bank_items(vec![crate::models::ItemStack { code: "copper_bar".to_string(), quantity: 10 }]);
        mock.push_move(Ok(move_ok(5, 5)));

        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(2)).await;

        assert_eq!(
            mock.calls(),
            vec![
                "get_character(hero)".to_string(),
                // Snapshot do banco da CONTA (inteiro, 1x por período; o move não o invalida).
                "get_bank_items()".to_string(),
                "move_character(5,5)".to_string(),
                "withdraw(hero)".to_string(),
            ]
        );
    }

    #[test]
    fn step_counts_records_craft_and_withdraw() {
        let mut counts = StepCounts::default();
        counts.record(&crate::brain::step::Step::Craft { code: "copper_dagger".to_string() });
        counts.record(&crate::brain::step::Step::Withdraw { items: vec![("copper".to_string(), 6)] });
        assert_eq!(counts.craft, 1);
        assert_eq!(counts.withdraw, 1);
        assert!(counts.summary().contains("craft=1"));
        assert!(counts.summary().contains("withdraw=1"));
    }

    fn full_chain_world_for_repl() -> Knowledge {
        let bar = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_bar".to_string(), name: "Copper Bar".to_string(), level: 1,
            type_: "resource".to_string(), subtype: "bar".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "mining".to_string(), level: 1, quantity: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_ore".to_string(), quantity: 1 }],
            }),
        };
        let dagger = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "weaponcrafting".to_string(), level: 1, quantity: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_bar".to_string(), quantity: 1 }],
            }),
        };
        Knowledge::build(
            vec![crate::world::models::Resource {
                code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1,
                drops: vec![crate::world::models::DropRate {
                    code: "copper_ore".to_string(), rate: 1, min_quantity: 1, max_quantity: 1,
                }],
            }],
            vec![
                MapTile { x: 0, y: 0, interactions: MapInteractions {
                    content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }),
                }, ..Default::default() },
                MapTile { x: 1, y: 0, interactions: MapInteractions {
                    content: Some(MapContent { type_: "workshop".to_string(), code: "mining".to_string() }),
                }, ..Default::default() },
                MapTile { x: 2, y: 0, interactions: MapInteractions {
                    content: Some(MapContent { type_: "workshop".to_string(), code: "weaponcrafting".to_string() }),
                }, ..Default::default() },
            ],
            vec![],
            vec![bar, dagger],
        )
    }

    #[tokio::test]
    async fn craft_chain_plans_and_executes_full_chain_against_mock() {
        // Receitas 1:1 (quantity=1 em cada nível) pra manter o plano pequeno e a
        // asserção legível: 1 dagger precisa de 1 bar, que precisa de 1 ore.
        let k = full_chain_world_for_repl();
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_gather(Ok(gather_ok()));
        mock.push_move(Ok(move_ok(1, 0)));
        mock.push_move(Ok(move_ok(2, 0)));

        run_craft_chain(&mock, "hero", &k, "copper_dagger", 1).await;

        let calls = mock.calls();
        assert_eq!(
            calls,
            vec![
                "get_character(hero)".to_string(),
                "gather()".to_string(),
                "move_character(1,0)".to_string(),
                "craft(hero)".to_string(),
                "move_character(2,0)".to_string(),
                "craft(hero)".to_string(),
            ]
        );
    }

    #[test]
    fn parses_status_command() {
        assert_eq!(parse_command("status"), Ok(Command::Status));
    }

    #[test]
    fn parses_move_command_with_valid_coordinates() {
        assert_eq!(parse_command("move 3 -2"), Ok(Command::Move { x: 3, y: -2 }));
    }

    #[test]
    fn rejects_move_with_non_numeric_coordinate() {
        assert!(parse_command("move abc 2").is_err());
    }

    #[test]
    fn rejects_move_with_missing_coordinate() {
        assert!(parse_command("move 3").is_err());
    }

    #[test]
    fn parses_gather_command() {
        assert_eq!(parse_command("gather"), Ok(Command::Gather));
    }

    #[test]
    fn parses_quit_and_exit_as_the_same_command() {
        assert_eq!(parse_command("quit"), Ok(Command::Quit));
        assert_eq!(parse_command("exit"), Ok(Command::Quit));
    }

    #[test]
    fn rejects_unknown_command() {
        assert!(parse_command("fly").is_err());
    }

    #[test]
    fn rejects_empty_command() {
        assert!(parse_command("").is_err());
    }

    #[test]
    fn parses_auto_without_count() {
        assert_eq!(parse_command("auto"), Ok(Command::Auto { cycles: None }));
    }

    #[test]
    fn parses_auto_with_count() {
        assert_eq!(parse_command("auto 5"), Ok(Command::Auto { cycles: Some(5) }));
    }

    #[test]
    fn rejects_auto_with_non_numeric_count() {
        assert!(parse_command("auto x").is_err());
    }

    #[test]
    fn parses_where_with_code() {
        assert_eq!(parse_command("where copper_rocks"), Ok(Command::Where { code: "copper_rocks".to_string() }));
    }

    #[test]
    fn rejects_where_without_code() {
        assert!(parse_command("where").is_err());
    }

    #[test]
    fn parses_gather_resource_command() {
        assert_eq!(
            parse_command("gather copper_rocks 5"),
            Ok(Command::GatherResource { code: "copper_rocks".to_string(), n: 5 })
        );
    }

    #[test]
    fn parses_plan_command() {
        assert_eq!(
            parse_command("plan copper_rocks 5"),
            Ok(Command::Plan { code: "copper_rocks".to_string(), n: 5 })
        );
    }

    #[test]
    fn rejects_gather_resource_with_non_numeric_count() {
        assert!(parse_command("gather copper_rocks x").is_err());
    }

    #[test]
    fn rejects_plan_with_non_numeric_count() {
        assert!(parse_command("plan copper_rocks x").is_err());
    }

    #[test]
    fn gather_alone_is_single_gather_not_plan() {
        // "gather" sozinho continua sendo o Command::Gather de UMA coleta (L0),
        // não o planejamento — o shape ["gather"] casa antes de ["gather", ..].
        assert_eq!(parse_command("gather"), Ok(Command::Gather));
    }

    #[test]
    fn parses_help_command() {
        assert_eq!(parse_command("help"), Ok(Command::Help));
    }

    #[test]
    fn help_text_lista_todos_os_comandos() {
        // Garante que a ajuda reflete a tabela COMMANDS por completo — se alguém
        // adicionar um comando na tabela, o texto passa a mostrá-lo automaticamente.
        let texto = help_text();
        for (sintaxe, descricao) in COMMANDS {
            assert!(texto.contains(sintaxe), "help_text deve conter a sintaxe '{}'", sintaxe);
            assert!(texto.contains(descricao), "help_text deve conter a descrição de '{}'", sintaxe);
        }
    }

    #[test]
    fn unknown_command_error_aponta_para_help() {
        let err = parse_command("fly").unwrap_err();
        assert!(err.contains("help"), "erro de comando desconhecido deve sugerir `help`");
    }

    #[test]
    fn parses_live_without_count() {
        assert_eq!(parse_command("live"), Ok(Command::Live { max_ticks: None }));
    }

    #[test]
    fn parses_live_with_count() {
        assert_eq!(parse_command("live 20"), Ok(Command::Live { max_ticks: Some(20) }));
    }

    #[test]
    fn rejects_live_with_non_numeric_count() {
        assert!(parse_command("live x").is_err());
    }

    #[test]
    fn parses_task_commands() {
        assert_eq!(parse_command("task-trade copper_bar 10"), Ok(Command::TaskTrade { code: "copper_bar".to_string(), quantity: 10 }));
        assert_eq!(parse_command("task-cancel"), Ok(Command::TaskCancel));
        assert_eq!(parse_command("equip copper_dagger"), Ok(Command::Equip { code: "copper_dagger".to_string(), slot: "weapon".to_string() }));
        assert_eq!(parse_command("unequip helmet"), Ok(Command::Unequip { slot: "helmet".to_string(), quantity: 1 }));
        assert_eq!(parse_command("unequip utility1 5"), Ok(Command::Unequip { slot: "utility1".to_string(), quantity: 5 }));
        assert!(parse_command("unequip utility1 x").is_err());
        assert!(parse_command("unequip").is_err());
        assert_eq!(parse_command("task-new"), Ok(Command::TaskNew));
        assert_eq!(parse_command("task-complete"), Ok(Command::TaskComplete));
    }

    #[test]
    fn parses_equip_with_explicit_slot() {
        // Verificação ao vivo (Task 9): equipar fora do slot de arma pelo REPL.
        assert_eq!(parse_command("equip wooden_shield shield"), Ok(Command::Equip { code: "wooden_shield".to_string(), slot: "shield".to_string() }));
        assert_eq!(parse_command("equip copper_ring ring2"), Ok(Command::Equip { code: "copper_ring".to_string(), slot: "ring2".to_string() }));
        // slot desconhecido é erro de parse (não vira 422 na API)
        assert!(parse_command("equip copper_ring finger").is_err());
    }

    #[test]
    fn parses_rest_command() {
        assert_eq!(parse_command("rest"), Ok(Command::Rest));
    }

    #[test]
    fn parses_ge_and_npc_market_commands() {
        assert_eq!(parse_command("ge-orders copper_bar"), Ok(Command::GeOrders { code: "copper_bar".to_string() }));
        assert_eq!(parse_command("ge-buy 6740a1b2 5"), Ok(Command::GeBuy { id: "6740a1b2".to_string(), quantity: 5 }));
        assert_eq!(
            parse_command("ge-sell copper_bar 5 80"),
            Ok(Command::GeSell { code: "copper_bar".to_string(), quantity: 5, price: 80 })
        );
        assert_eq!(parse_command("ge-cancel 6740a1b2"), Ok(Command::GeCancel { id: "6740a1b2".to_string() }));
        assert_eq!(parse_command("npc-buy apple 3"), Ok(Command::NpcBuy { code: "apple".to_string(), quantity: 3 }));
        assert_eq!(parse_command("npc-sell feather 7"), Ok(Command::NpcSell { code: "feather".to_string(), quantity: 7 }));
        assert_eq!(parse_command("gold-deposit 250"), Ok(Command::GoldDeposit { quantity: 250 }));
        assert_eq!(parse_command("gold-withdraw 100"), Ok(Command::GoldWithdraw { quantity: 100 }));
    }

    #[test]
    fn rejects_ge_market_commands_with_bad_numbers() {
        // Não-numérico, zero/negativo e fora do 1–100 do GE são erro de parse (melhor que um 422 da API).
        for bad in ["ge-sell copper_bar x 80", "ge-sell copper_bar 5 0", "ge-sell copper_bar 101 80",
                    "ge-buy o1 0", "ge-buy o1 abc", "npc-buy apple -1", "npc-sell feather 0",
                    "gold-deposit 0", "gold-withdraw x", "ge-orders", "ge-cancel"] {
            assert!(parse_command(bad).is_err(), "deveria rejeitar '{bad}'");
        }
    }

    #[test]
    fn parses_fight_command() {
        assert_eq!(parse_command("fight"), Ok(Command::Fight));
    }

    #[test]
    fn parses_craft_command() {
        assert_eq!(
            parse_command("craft copper_dagger 2"),
            Ok(Command::Craft { code: "copper_dagger".to_string(), quantity: 2 })
        );
    }

    #[test]
    fn rejects_craft_with_non_numeric_count() {
        assert!(parse_command("craft x y").is_err());
    }

    #[test]
    fn parses_withdraw_command() {
        assert_eq!(
            parse_command("withdraw copper_ore 10"),
            Ok(Command::Withdraw { code: "copper_ore".to_string(), quantity: 10 })
        );
    }

    #[test]
    fn rejects_withdraw_with_non_numeric_count() {
        assert!(parse_command("withdraw x y").is_err());
    }

    #[test]
    fn parses_use_command() {
        assert_eq!(parse_command("use apple 3"), Ok(Command::Use { code: "apple".to_string(), quantity: 3 }));
        assert!(parse_command("use apple 0").is_err());
        assert!(parse_command("use apple x").is_err());
        assert!(help_text().contains("use <code> <qty>"));
    }

    // O live_loop alimenta o progresso compartilhado da conta (catálogo + progresso).
    #[tokio::test]
    async fn live_loop_fills_the_shared_achievement_progress() {
        let mut c = crate::client::character_at(0, 0);
        c.account = "someone".to_string();
        let mock = crate::client::MockGameClient::new(c);
        let account = crate::brain::account::AccountHandle::new();
        let k = Knowledge::build(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let profile = crate::brain::profile::CharacterProfile::default();
        live_loop_with_clock_shared(&mock, "hero", &k, &profile, Some(3), &chrono::Utc::now, &account).await;
        assert_eq!(mock.achievement_calls(), vec!["get_achievements", "get_account_achievements(someone)"]);
    }

    // ---------------- Slice 6 (Task 4): metas de conquista no live_loop ----------------

    fn chicken_achievements(total: i32) -> (Vec<crate::world::models::Achievement>, Vec<crate::world::models::AccountAchievement>) {
        use crate::world::models::{AccountAchievement, AccountObjective, Achievement, Objective};
        (vec![Achievement { code: "chickens".into(), name: "chickens".into(), points: 1,
            objectives: vec![Objective { type_: "combat_kill".into(), target: Some("chicken".into()), total }] }],
         vec![AccountAchievement { code: "chickens".into(), name: "chickens".into(), points: 1, completed_at: None,
            objectives: vec![AccountObjective { type_: "combat_kill".into(), target: Some("chicken".into()), progress: 0, total }] }])
    }

    #[tokio::test(start_paused = true)]
    async fn unbeatable_monster_task_is_cancelled_once_and_not_in_a_loop() {
        // Vangorime e a task de cow: ninguém do pool vence a cow → com moeda, cancela no mestre. O mestre
        // sorteia a cow DE NOVO: dentro da janela não cancela outra vez (as moedas não somem em laço).
        let mon = |code: &str, level: i32, hp: i32, atk: i32| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.into(), name: code.into(), level, hp, attack_fire: 0, attack_earth: atk, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![] };
        let k = Knowledge::build(vec![], vec![mtile(3, 0, "monster", "chicken"), mtile(6, 6, "monster", "cow"), mtile(1, 2, "tasks_master", "monsters")],
            vec![mon("chicken", 1, 30, 5), mon("cow", 1, 500, 50)],
            vec![crate::world::models::Item { conditions: vec![], effects: vec![crate::world::models::Effect { code: "attack_earth".into(), value: 4 }],
                code: "wooden_stick".into(), name: "s".into(), level: 1, type_: "weapon".into(), subtype: String::new(), craft: None }]);
        let mut hero = stick_character(&[(crate::models::TASKS_COIN, 3)]);
        hero.task = "cow".into(); hero.task_type = "monsters".into(); hero.task_total = 10;
        let mock = MockGameClient::new(hero.clone());
        mock.set_auto_moves(true);
        let mut again = hero.clone();
        again.x = 1; again.y = 2;
        again.inventory[0].quantity = 2;
        mock.push_task_new(Ok(crate::models::TaskData { cooldown: expired("task"), character: again,
            extra: crate::models::TaskPayload { task: crate::models::TaskInfo { code: "cow".into(), type_: "monsters".into(), total: 10 } } }));
        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(30)).await;
        let calls = mock.calls();
        assert_eq!(calls.iter().filter(|c| c.starts_with("task_cancel(")).count(), 1, "{calls:?}");
        assert_eq!(calls.iter().filter(|c| c.starts_with("task_new(")).count(), 1, "{calls:?}");
        assert!(calls.iter().any(|c| c.starts_with("fight(")), "segue lutando com o que vence: {calls:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn failing_goal_is_skipped_for_a_window_without_looping() {
        crate::logging::capture::start();
        // A meta é lutar contra o chicken; a luta é PERDIDA (o simulador errou). O chicken sai da escolha
        // com este gear, a meta fica travada e é pulada por uma janela — 1 luta só, sem circuit-breaker.
        let k = gear_world_for_repl(false);
        let mut hero = stick_character(&[]);
        hero.account = "acc".into();
        let mock = MockGameClient::new(hero.clone());
        mock.set_auto_moves(true);
        let (cat, prog) = chicken_achievements(100);
        mock.set_achievements(cat);
        mock.set_account_achievements(prog);
        for _ in 0..10 {
            mock.push_fight(Ok(crate::models::FightData {
                cooldown: expired("fight"),
                fight: crate::models::FightResult { result: "loss".into(), turns: 9, opponent: "chicken".into(), logs: vec![], characters: vec![] },
                characters: vec![Character { x: 3, ..hero.clone() }],
            }));
        }
        let account = crate::brain::account::AccountHandle::new();
        let out = live_loop_with_clock_shared(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(40), &fixed_clock, &account).await;
        let calls = mock.calls();
        assert_eq!(calls.iter().filter(|c| c.starts_with("fight(")).count(), 1, "{calls:?}");
        assert!(!matches!(out.end, crate::supervisor::RunEnd::Stopped), "sem circuit-breaker");
        let (g, now) = account.with(|a| (a.goals.get("hero").cloned(), a.account_tick())).await;
        let g = g.expect("o plano deu a meta");
        assert!(account.with(|a| a.goal_skipped("hero", &g, now)).await, "meta travada → pulada por uma janela");
        let log = crate::logging::capture::lines();
        assert!(log.iter().any(|l| l.contains("travada")), "{log:#?}");
    }

    #[tokio::test(start_paused = true)]
    async fn no_progress_data_behaves_exactly_as_without_achievements() {
        // Catálogo lido mas progresso vazio (falha parcial) = sem dados: nenhuma meta, mesmas chamadas.
        let run = |with_catalog: bool| async move {
            let k = gear_world_for_repl(false);
            let mut hero = stick_character(&[]);
            hero.account = "acc".into();
            let mock = MockGameClient::new(hero);
            mock.set_auto_moves(true);
            if with_catalog { mock.set_achievements(chicken_achievements(100).0); }
            let account = crate::brain::account::AccountHandle::new();
            live_loop_with_clock_shared(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), Some(8), &fixed_clock, &account).await;
            (mock.calls(), account.with(|a| (a.plans_run(), a.goals.len())).await)
        };
        let (plain, p0) = run(false).await;
        let (with_cat, p1) = run(true).await;
        assert_eq!(plain, with_cat);
        assert_eq!((p0, p1), ((0, 0), (0, 0)));
    }

    #[tokio::test(start_paused = true)]
    async fn three_characters_get_goals_and_account_progress_advances() {
        // Três personagens, catálogo com kills de chicken/wolf e coleta de cobre. O plano da conta dá
        // uma meta a cada um (até MAX_SHARERS no mesmo spawn), eles lutam/coletam por ela e o progresso
        // da CONTA (relido a cada período) sobe. Ninguém para por circuit-breaker; ouro intocado.
        use crate::brain::profile::{CharacterProfile, Role};
        use crate::world::models::{AccountAchievement, AccountObjective, Achievement, Objective};
        let k = board_world();
        let objs = [("chickens", "combat_kill", "chicken"), ("wolves", "combat_kill", "wolf"), ("ores", "gathering", "copper_ore")];
        let cat: Vec<Achievement> = objs.iter().map(|(c, t, target)| Achievement { code: (*c).into(), name: (*c).into(), points: 1,
            objectives: vec![Objective { type_: (*t).into(), target: Some((*target).into()), total: 500 }] }).collect();
        let prog: Vec<AccountAchievement> = objs.iter().map(|(c, t, target)| AccountAchievement { code: (*c).into(), name: (*c).into(), points: 1,
            completed_at: None, objectives: vec![AccountObjective { type_: (*t).into(), target: Some((*target).into()), progress: 0, total: 500 }] }).collect();
        let mut chars = vec![board_char("Vang", "iron_sword", 60, 1, 1), board_char("Smith", "iron_sword", 60, 1, 3), board_char("Miner", "iron_sword", 60, 1, 1)];
        for c in &mut chars { c.account = "acc".into(); }
        let sim = crate::client::SimClient::new(k, chars, vec![]);
        sim.set_achievements(cat, prog);
        let account = crate::brain::account::AccountHandle::new();
        let (pf, pc, pm) = (CharacterProfile::for_role(Role::Fighter), CharacterProfile::for_role(Role::Crafter), CharacterProfile::for_role(Role::Miner));
        let ticks = crate::brain::account::PLAN_REFRESH_TICKS + 10;
        let (a, b, c) = tokio::join!(
            live_loop_with_clock_shared(&sim, "Vang", k, &pf, Some(ticks), &fixed_clock, &account),
            live_loop_with_clock_shared(&sim, "Smith", k, &pc, Some(ticks), &fixed_clock, &account),
            live_loop_with_clock_shared(&sim, "Miner", k, &pm, Some(ticks), &fixed_clock, &account),
        );
        for o in [a, b, c] { assert!(matches!(o.end, crate::supervisor::RunEnd::Finished)); }
        let goals = account.with(|a| a.goals.clone()).await;
        assert_eq!(goals.len(), 3, "uma meta por personagem: {goals:#?}");
        let progress = account.with(|a| a.progress.clone()).await;
        let total: i32 = progress.iter().flat_map(|p| p.objectives.iter()).map(|o| o.progress).sum();
        assert!(total > 0, "o progresso relido da conta subiu: {progress:#?}");
        // Cada meta distribuída avançou (sem meta o lutador iria ao wolf, o de maior nível; quem foi ao
        // chicken foi pela meta). O 2º plano (progresso novo) manteve as metas: `since` do 1º.
        for (who, g) in &goals {
            assert!(sim.achievement_progress(&g.achievement) > 0, "{who}: {g:?}");
            assert!(g.since < crate::brain::account::PLAN_REFRESH_TICKS as u64, "histerese: {who} manteve a meta ({g:?})");
        }
        assert!(account.with(|a| a.plans_run()).await >= 2, "replanejado a cada período");
        for n in ["Vang", "Smith", "Miner"] { assert_eq!(sim.character(n).gold, 77, "ouro de {n} intocado"); }
    }

    #[test]
    fn unbeatable_cancel_window_doubles_up_to_the_cap() {
        // Review final, M5: cada cancelamento repetido custa 1 tasks_coin — a janela cresce.
        let mut w = UNBEATABLE_CANCEL_WINDOW;
        let mut seen = vec![w];
        for _ in 0..6 { w = next_cancel_window(w); seen.push(w); }
        assert_eq!(seen, vec![100, 200, 400, 800, 1600, 2000, 2000]);
    }

    #[test]
    fn parses_recycle_command() {
        assert_eq!(
            parse_command("recycle copper 2"),
            Ok(Command::Recycle { code: "copper".to_string(), quantity: 2 })
        );
    }

    #[test]
    fn rejects_recycle_with_non_numeric_count() {
        assert!(parse_command("recycle x y").is_err());
    }

    #[test]
    fn parses_plan_fight_command() {
        assert_eq!(
            parse_command("plan-fight chicken 3"),
            Ok(Command::PlanFight { code: "chicken".to_string(), n: 3 })
        );
    }

    #[test]
    fn rejects_plan_fight_with_non_numeric_count() {
        assert!(parse_command("plan-fight chicken x").is_err());
    }

    #[test]
    fn parses_craft_chain_command() {
        assert_eq!(
            parse_command("craft-chain copper_dagger 3"),
            Ok(Command::CraftChain { code: "copper_dagger".to_string(), n: 3 })
        );
    }

    #[test]
    fn rejects_craft_chain_with_non_numeric_count() {
        assert!(parse_command("craft-chain copper_dagger abc").is_err());
    }

    #[test]
    fn existing_craft_command_unaffected_by_craft_chain() {
        // "craft" sozinho (2 args) continua o Command::Craft manual de sempre —
        // craft-chain não colide com essa sintaxe (nomes distintos).
        assert_eq!(
            parse_command("craft copper_dagger 2"),
            Ok(Command::Craft { code: "copper_dagger".to_string(), quantity: 2 })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn lost_fight_does_not_trigger_circuit_breaker() {
        // Derrota é sucesso do PASSO: não conta falha, não relê o estado (sem backoff) e o
        // monstro sai da escolha para o mesmo equipamento (1 luta só, depois idle).
        let k = gear_world_for_repl(false);
        let mut hero = stick_character(&[]);
        hero.x = 3;
        let mock = MockGameClient::new(hero.clone());
        for _ in 0..(MAX_CONSECUTIVE_FAILURES + 2) {
            mock.push_fight(Ok(crate::models::FightData {
                cooldown: expired("fight"),
                fight: crate::models::FightResult { result: "loss".into(), turns: 9, opponent: "chicken".into(), logs: vec![], characters: vec![] },
                characters: vec![hero.clone()],
            }));
        }
        live_loop(&mock, "hero", &k, &crate::brain::profile::CharacterProfile::default(), None).await;
        let calls = mock.calls();
        assert_eq!(calls.iter().filter(|c| c.starts_with("fight(")).count(), 1, "{calls:?}");
        assert_eq!(calls.iter().filter(|c| c.starts_with("get_character")).count(), 1, "sem releitura de falha: {calls:?}");
    }

    // --- Slice 4 (Task 5): economia no live_loop ---
    // Mundo profundo (espada = 2 barras, weaponcrafting 3) + GE (5,1) + NPC "merchant" (2,3). O
    // herói (conta "mock-account", 1000 de ouro, mining 1 / weaponcrafting 3) persegue a espada.
    fn mtile(x: i32, y: i32, t: &str, c: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() }
    }
    fn econ_world_for_repl() -> Knowledge {
        deep_world_for_repl_with(vec![mtile(5, 1, "grand_exchange", "grand_exchange"), mtile(2, 3, "npc", "merchant")])
    }
    fn trader(gold: i32, x: i32, y: i32) -> Character {
        let mut c = stick_character(&[]);
        (c.x, c.y, c.gold) = (x, y, gold);
        (c.mining_level, c.weaponcrafting_level) = (1, 3);
        c.account = "mock-account".into();
        c
    }
    fn book_order(id: &str, account: &str, code: &str, qty: i32, price: i32) -> crate::world::models::GeOrder {
        crate::world::models::GeOrder { id: id.into(), type_: "sell".into(), account: Some(account.into()), code: code.into(),
            quantity: qty, price, created_at: "t".into() }
    }
    // Barras a 2 (o1) e 3 (o2) de outras contas: comprar 2 = 1 + 4 = 5 ações < fabricar 8.
    fn bar_book(mock: &MockGameClient) {
        mock.set_ge_book(vec![book_order("o1", "other", "copper_bar", 10, 2), book_order("o2", "other2", "copper_bar", 10, 3)]);
    }
    fn moved(c: &Character, x: i32, y: i32) -> crate::models::MoveData {
        let mut d = move_ok(x, y);
        d.character = Character { x, y, ..c.clone() };
        d
    }
    fn fixed_clock() -> chrono::DateTime<chrono::Utc> {
        use chrono::TimeZone;
        chrono::Utc.with_ymd_and_hms(2026, 11, 18, 12, 0, 0).unwrap()
    }
    fn n_calls(calls: &[String], prefix: &str) -> usize { calls.iter().filter(|c| c.starts_with(prefix)).count() }
    fn prof() -> crate::brain::profile::CharacterProfile { crate::brain::profile::CharacterProfile::default() }

    #[tokio::test(start_paused = true)]
    async fn live_loop_buys_then_crafts_books_spend_and_never_sells_back() {
        let k = econ_world_for_repl();
        let hero = trader(1_000, 0, 0);
        let mock = MockGameClient::new(hero.clone());
        bar_book(&mock);
        // Depois da compra: 996 de ouro e 2 barras (o dublê aplica o ge_buy); a craft gera a espada.
        let mut with_bars = Character { gold: 996, ..hero.clone() };
        with_bars.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
        let mut with_sword = Character { x: 1, y: 1, ..with_bars.clone() };
        with_sword.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_sword".into(), quantity: 1 }];
        mock.push_move(Ok(moved(&hero, 5, 1)));
        mock.push_move(Ok(moved(&with_bars, 1, 1)));
        mock.push_craft(Ok(crate::models::CraftData { cooldown: expired("crafting"), character: with_sword,
            extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 0, items: vec![] } } }));

        let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(4), &fixed_clock).await.spent;

        let calls = mock.calls();
        assert_eq!(n_calls(&calls, "ge_buy(hero,o1,2)"), 1, "{calls:?}");
        assert_eq!(n_calls(&calls, "craft(hero)"), 1, "{calls:?}");
        assert_eq!(n_calls(&calls, "npc_sell") + n_calls(&calls, "ge_create_sell_order"), 0, "não revende: {calls:?}");
        assert_eq!(spent, 4, "gasto do dia = 2 × 2");
        // Book: tick 0 + releitura depois da compra (o book mudou) — nunca por tick.
        assert_eq!(n_calls(&mock.data_calls(), "get_ge_orders"), 2, "{:?}", mock.data_calls());
    }

    // ---- luta de prova dos efeitos de combate ----

    fn venom_hero() -> Character {
        Character {
            name: "hero".into(), level: 10, hp: 40, max_hp: 200, attack_fire: 40, initiative: 1,
            inventory_max_items: 100, ..stick_character(&[])
        }
    }

    fn venom_fight(c: &Character, result: &str) -> crate::models::FightData {
        crate::models::FightData {
            cooldown: expired("fight"),
            fight: crate::models::FightResult {
                result: result.into(), turns: 1, opponent: "spider".into(),
                // Linha que o juiz não conhece → sem veredito.
                logs: vec!["Turn 1: algo novo".into()], characters: vec![],
            },
            characters: vec![Character { x: 3, y: 0, hp: 1, ..c.clone() }],
        }
    }

    fn venom_mock(hero: &Character) -> MockGameClient {
        let mock = MockGameClient::new(hero.clone());
        mock.set_auto_moves(true);
        let rested = Character { x: 3, y: 0, hp: hero.max_hp, ..hero.clone() };
        for _ in 0..40 {
            mock.push_rest(Ok(crate::models::RestData {
                cooldown: expired("rest"), character: rested.clone(),
                extra: crate::models::RestPayload { hp_restored: 160 },
            }));
        }
        mock
    }

    async fn run_venom(mock: &MockGameClient, k: &Knowledge, account: &crate::brain::account::AccountHandle, ticks: usize) {
        live_loop_with_clock_shared(mock, "hero", k, &prof(), Some(ticks), &fixed_clock, account).await;
    }

    fn fights(mock: &MockGameClient) -> usize {
        n_calls(&mock.calls(), "fight(")
    }

    #[tokio::test(start_paused = true)]
    async fn a_qualifying_character_makes_exactly_one_proof_fight() {
        use crate::world::effects::{CombatEffect, Status};
        let k = crate::brain::proof::tests::venom_world();
        let hero = venom_hero();
        let mock = venom_mock(&hero);
        mock.push_fight(Ok(venom_fight(&hero, "loss")));
        let account = crate::brain::account::AccountHandle::new();
        run_venom(&mock, &k, &account, 6).await;
        let calls = mock.calls();
        let order: Vec<&str> = calls.iter().map(String::as_str)
            .filter(|c| c.starts_with("move") || c.starts_with("rest") || c.starts_with("fight")).take(3).collect();
        assert!(order[0].starts_with("move") && order[1].starts_with("rest") && order[2].starts_with("fight"), "{calls:?}");
        assert_eq!(fights(&mock), 1, "{calls:?}");
        let at = calls.iter().position(|c| c.starts_with("fight(")).unwrap();
        assert!(calls[at + 1..].iter().any(|c| c.starts_with("rest")), "perdeu → descansa e segue a vida: {calls:?}");
        assert!(k.effects().attempted(CombatEffect::Poison));
        assert_eq!(k.effects().status(CombatEffect::Poison), Status::Unproven, "sem veredito");
        assert!(k.effects().claim(CombatEffect::Poison, "outro"), "a reserva foi solta");
        // Uma execução nova (Start depois de Stop) não repete.
        run_venom(&mock, &k, &account, 6).await;
        assert_eq!(fights(&mock), 1);
    }

    // Perdeu a prova e o efeito ficou confiável: a L1 não pode voltar ao mesmo monstro com o
    // mesmo equipamento.
    #[tokio::test(start_paused = true)]
    async fn a_lost_proof_is_remembered_as_a_lost_fight() {
        use crate::world::effects::{CombatEffect, Status};
        let k = crate::brain::proof::tests::venom_world();
        let hero = venom_hero();
        let mock = venom_mock(&hero);
        mock.set_action_delay(std::time::Duration::from_secs(1));
        for _ in 0..10 {
            mock.push_fight(Ok(venom_fight(&hero, "loss")));
        }
        // Vira confiável enquanto a luta está em voo (o que um veredito "bateu" faria).
        let trust = async {
            while fights(&mock) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            k.effects().set(CombatEffect::Poison, Status::Trusted);
        };
        let account = crate::brain::account::AccountHandle::new();
        tokio::join!(run_venom(&mock, &k, &account, 12), trust);
        assert_eq!(fights(&mock), 1, "{:?}", mock.calls());
    }

    #[tokio::test(start_paused = true)]
    async fn only_one_of_two_qualifying_characters_goes() {
        use crate::world::effects::CombatEffect;
        let k = crate::brain::proof::tests::venom_world();
        let mock = venom_mock(&venom_hero());
        assert!(k.effects().claim(CombatEffect::Poison, "outra"), "outro personagem já está a caminho");
        run_venom(&mock, &k, &crate::brain::account::AccountHandle::new(), 4).await;
        assert_eq!(fights(&mock), 0, "{:?}", mock.calls());
        assert!(!k.effects().attempted(CombatEffect::Poison));
    }

    #[tokio::test(start_paused = true)]
    async fn a_pinned_or_paused_character_is_not_diverted() {
        use crate::world::effects::CombatEffect;
        for pinned in [true, false] {
            let k = crate::brain::proof::tests::venom_world();
            let mock = venom_mock(&venom_hero());
            let account = crate::brain::account::AccountHandle::new();
            account.set_operator_hold("hero", pinned).await;
            run_venom(&mock, &k, &account, 4).await;
            assert_eq!(fights(&mock), 0, "pinned={pinned}: {:?}", mock.calls());
            assert!(!k.effects().attempted(CombatEffect::Poison));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_rejected_request_allows_another_attempt_but_not_forever() {
        use crate::world::effects::CombatEffect;
        let k = crate::brain::proof::tests::venom_world();
        let mock = venom_mock(&venom_hero());
        for _ in 0..10 {
            mock.push_fight(Err(crate::client::GameError::Api { code: 486, message: "ocupado".into() }));
        }
        run_venom(&mock, &k, &crate::brain::account::AccountHandle::new(), 30).await;
        assert_eq!(fights(&mock), PROOF_MAX_FAILURES as usize, "{:?}", mock.calls());
        assert!(!k.effects().attempted(CombatEffect::Poison), "não houve luta");
    }

    #[tokio::test(start_paused = true)]
    async fn an_unknown_outcome_keeps_the_attempt_counted() {
        use crate::world::effects::CombatEffect;
        let k = crate::brain::proof::tests::venom_world();
        let mock = venom_mock(&venom_hero());
        mock.push_fight(Err(crate::client::GameError::Api { code: 502, message: "gateway".into() }));
        run_venom(&mock, &k, &crate::brain::account::AccountHandle::new(), 8).await;
        assert_eq!(fights(&mock), 1, "{:?}", mock.calls());
        assert!(k.effects().attempted(CombatEffect::Poison));
    }

    #[tokio::test(start_paused = true)]
    async fn stop_flag_ends_live_loop_after_current_tick() {
        // Mesmo cenário do teste acima (move → ge_buy → move → craft), com a compra levando 10 s
        // (latência simulada). A parada chega aos 5 s, com o ge_buy EM VOO: o passo termina, o
        // gasto é lançado no livro da conta, o loop sai no limite do tick (sem o move/craft
        // seguintes), loga o resumo e devolve Finished (o supervisor não reinicia).
        use std::sync::atomic::{AtomicBool, Ordering};
        crate::logging::capture::start();
        let k = econ_world_for_repl();
        let hero = trader(1_000, 0, 0);
        let mock = MockGameClient::new(hero.clone());
        bar_book(&mock);
        let with_bars = Character { gold: 996, ..hero.clone() };
        mock.push_move(Ok(moved(&hero, 5, 1)));
        mock.push_move(Ok(moved(&with_bars, 1, 1)));
        mock.set_action_delay(std::time::Duration::from_secs(10));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let account = crate::brain::account::AccountHandle::new();
        let s = stop.clone();
        let setter = async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            s.store(true, Ordering::SeqCst);
        };
        let p = prof();
        let (out, ()) = tokio::join!(
            live_loop_with_clock_stop(&mock, "hero", &k, &p, Some(4), &fixed_clock, &account, &stop),
            setter,
        );
        let calls = mock.calls();
        assert_eq!(n_calls(&calls, "ge_buy(hero,o1,2)"), 1, "a compra em voo terminou: {calls:?}");
        assert_eq!(n_calls(&calls, "craft(hero)"), 0, "nada depois da parada: {calls:?}");
        assert_eq!(n_calls(&calls, "move_character"), 1, "{calls:?}");
        assert_eq!(out.spent, 4, "a compra foi lançada no livro");
        assert_eq!(out.end, crate::supervisor::RunEnd::Finished);
        let logs = crate::logging::capture::lines();
        let summary: Vec<&String> = logs.iter().filter(|l| l.contains("live: parando") && l.contains("parada pedida")).collect();
        assert_eq!(summary.len(), 1, "{logs:?}");
        assert!(summary[0].contains("[hero]") && summary[0].contains("ge_buy=1"), "{}", summary[0]);
    }

    #[tokio::test(start_paused = true)]
    async fn restart_keeps_daily_spend_ledger() {
        // 1ª execução: compra 2 barras (gasto 4) e termina como parada de circuit-breaker
        // (forçada aqui: o fim é o que o supervisor vê). O supervisor reinicia; a 2ª execução
        // (0 ticks) tem que ver o gasto do dia da 1ª — o teto não zera num reinício.
        let k = std::sync::Arc::new(econ_world_for_repl());
        let hero = trader(1_000, 0, 0);
        let mock = std::sync::Arc::new(MockGameClient::new(hero.clone()));
        bar_book(&mock);
        let mut with_bars = Character { gold: 996, ..hero.clone() };
        with_bars.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
        let mut with_sword = Character { x: 1, y: 1, ..with_bars.clone() };
        with_sword.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_sword".into(), quantity: 1 }];
        mock.push_move(Ok(moved(&hero, 5, 1)));
        mock.push_move(Ok(moved(&with_bars, 1, 1)));
        mock.push_craft(Ok(crate::models::CraftData { cooldown: expired("crafting"), character: with_sword,
            extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 0, items: vec![] } } }));

        // Criado 1x, fora da closure reiniciável — como em main.
        let carried = crate::brain::account::AccountHandle::new();
        let spent_per_run: std::sync::Arc<std::sync::Mutex<Vec<i32>>> = Default::default();
        let (m, kk, c, out) = (mock.clone(), k.clone(), carried.clone(), spent_per_run.clone());
        let run_one = move |spec: crate::brain::profile::CharacterSpec| {
            let (m, kk, c, out) = (m.clone(), kk.clone(), c.clone(), out.clone());
            async move {
                let first = out.lock().unwrap().is_empty();
                let ticks = if first { Some(4) } else { Some(0) };
                let o = live_loop_with_clock_shared(&*m, &spec.name, &kk, &prof(), ticks, &fixed_clock, &c).await;
                out.lock().unwrap().push(o.spent);
                if first { crate::supervisor::RunEnd::Stopped } else { crate::supervisor::RunEnd::Finished }
            }
        };
        let specs = crate::brain::profile::parse_characters("hero").unwrap();
        crate::supervisor::supervise(specs, run_one, crate::supervisor::RestartPolicy::default()).await;

        assert_eq!(n_calls(&mock.calls(), "ge_buy(hero,o1,2)"), 1);
        assert_eq!(*spent_per_run.lock().unwrap(), vec![4, 4], "o reinício continua o MESMO gasto do dia");
    }

    #[tokio::test(start_paused = true)]
    async fn refused_ge_buy_is_skipped_and_loop_survives() {
        let k = econ_world_for_repl();
        let mock = MockGameClient::new(trader(1_000, 5, 1));
        bar_book(&mock);
        mock.push_ge_buy(Err(GameError::NotOnTile { message: "Grand Exchange not found on this map.".into() }));
        mock.push_move(Ok(move_ok(2, 0)));

        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await;

        // Recusa: skip-list da sessão, sem strike/backoff/releitura; o1 sai, o2 sozinha não é
        // oferta segura → fabrica (vai coletar).
        assert_eq!(mock.calls(), vec![
            "get_character(hero)".to_string(),
            "get_my_ge_orders()".to_string(),
            "ge_buy(hero,o1,2)".to_string(),
            "get_character(hero)".to_string(), // releitura pós-falha de mercado (fix I1)
            "get_my_ge_orders()".to_string(),  // falha de mercado invalida o snapshot (fix I1)
            "move_character(2,0)".to_string(),
        ]);
    }

    #[tokio::test(start_paused = true)]
    async fn vanished_order_invalidates_snapshot() {
        let k = econ_world_for_repl();
        let mock = MockGameClient::new(trader(1_000, 5, 1));
        bar_book(&mock);
        mock.push_ge_buy(Err(GameError::Api { code: 404, message: "Order not found.".into() }));
        mock.push_move(Ok(move_ok(2, 0)));

        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await;

        // A ordem sumiu: o book é relido no tick seguinte, fora da cadência de 20.
        assert_eq!(n_calls(&mock.data_calls(), "get_ge_orders"), 2, "{:?}", mock.data_calls());
        assert_eq!(n_calls(&mock.calls(), "ge_buy("), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn loop_never_spends_below_gold_reserve() {
        let k = econ_world_for_repl();
        // 303 de ouro: 2 barras a 2 deixariam 299 < 300 → fabrica.
        let mock = MockGameClient::new(trader(crate::world::market::GOLD_RESERVE + 3, 0, 0));
        bar_book(&mock);
        mock.push_move(Ok(move_ok(2, 0)));
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await;
        assert_eq!(n_calls(&mock.calls(), "ge_buy("), 0);
        assert_eq!(n_calls(&mock.calls(), "move_character(2,0)"), 1);
    }

    // Mundo de luta perpétua (chicken em (3,0), herói já nele) + GE e NPC: a economia está ligada
    // mas não tem nada a fazer — mede só a cadência das leituras de mercado.
    fn fight_market_world() -> Knowledge {
        let chicken = crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
        };
        let stick = crate::world::models::Item { conditions: vec![],
            effects: vec![crate::world::models::Effect { code: "attack_earth".into(), value: 4 }],
            code: "wooden_stick".into(), name: "s".into(), level: 1, type_: "weapon".into(), subtype: String::new(), craft: None };
        Knowledge::build(vec![], vec![mtile(3, 0, "monster", "chicken"), mtile(5, 1, "grand_exchange", "grand_exchange"),
            mtile(2, 3, "npc", "merchant")], vec![chicken], vec![stick])
    }

    #[tokio::test(start_paused = true)]
    async fn market_refresh_every_n_ticks_not_every_tick() {
        let k = fight_market_world();
        let mock = MockGameClient::new(trader(1_000, 3, 0));
        bar_book(&mock);
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(45), &fixed_clock).await;
        let data = mock.data_calls();
        assert_eq!(n_calls(&mock.calls(), "fight("), 45);
        // Ticks 0, 20, 40 (MARKET_REFRESH_TICKS = 20); NPC é estático: uma vez.
        assert_eq!(n_calls(&data, "get_ge_orders"), 3, "{data:?}");
        assert_eq!(n_calls(&data, "get_npc_items"), 1, "{data:?}");
        assert_eq!(n_calls(&mock.calls(), "get_my_ge_orders"), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn live_loop_survives_empty_market_and_refresh_failure() {
        let k = fight_market_world();
        // Mercado fora do ar o tempo todo: o loop luta normalmente, sem strike nem parada.
        let mock = MockGameClient::new(trader(1_000, 3, 0));
        mock.fail_market_reads(true);
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(25), &fixed_clock).await;
        assert_eq!(n_calls(&mock.calls(), "fight("), 25);
        assert_eq!(n_calls(&mock.data_calls(), "get_ge_orders"), 2, "falha não martela a API");
        // Mercado vazio (sem ordens nem NPC): idem.
        let mock = MockGameClient::new(trader(1_000, 3, 0));
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(5), &fixed_clock).await;
        assert_eq!(n_calls(&mock.calls(), "fight("), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn economy_off_without_account_matches_economy_with_empty_market() {
        // Sem conta (economia desligada, slice 3) × conta + mercado vazio: mesmas ações.
        let k = econ_world_for_repl();
        let run = |account: &str| {
            let mut hero = trader(1_000, 0, 0);
            hero.account = account.into();
            let mock = MockGameClient::new(hero);
            mock.push_move(Ok(move_ok(2, 0)));
            mock
        };
        let off = run("");
        live_loop_with_clock(&off, "hero", &k, &prof(), Some(1), &fixed_clock).await;
        let on = run("mock-account");
        live_loop_with_clock(&on, "hero", &k, &prof(), Some(1), &fixed_clock).await;
        let actions = |m: &MockGameClient| m.calls().into_iter().filter(|c| c != "get_my_ge_orders()").collect::<Vec<_>>();
        assert_eq!(actions(&on), actions(&off));
        assert!(off.data_calls().is_empty(), "economia desligada não lê mercado");
    }

    // --- Fix da review (Task 5): compra não idempotente e entrega ---

    #[tokio::test(start_paused = true)]
    async fn failed_buy_charges_observed_gold_drop_to_ledger() {
        // O servidor compra (ouro −4, barras na mochila) mas a resposta se perde (rede). Sem
        // retentativa: 1 ge_buy só; o personagem é relido, a queda de ouro vai para o gasto do dia
        // e o book é relido.
        let k = econ_world_for_repl();
        let mock = MockGameClient::new(trader(1_000, 5, 1));
        bar_book(&mock);
        mock.push_ge_buy_lost(crate::client::network_error());
        let mut with_bars = Character { gold: 996, ..trader(1_000, 5, 1) };
        with_bars.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
        mock.push_move(Ok(moved(&with_bars, 1, 1)));

        let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await.spent;

        assert_eq!(n_calls(&mock.calls(), "ge_buy("), 1, "{:?}", mock.calls());
        assert_eq!(spent, 4);
        assert_eq!(n_calls(&mock.data_calls(), "get_ge_orders"), 2);
        assert_eq!(n_calls(&mock.calls(), "move_character(1,1)"), 1, "com as barras na mão, vai fabricar");
    }

    // O laço registra o motivo da compra que decidiu; uma compra que falha não registra nada.
    #[tokio::test(start_paused = true)]
    async fn bought_item_records_its_reason_and_a_failed_buy_records_nothing() {
        for lost in [false, true] {
            let k = econ_world_for_repl();
            let mock = MockGameClient::new(trader(1_000, 5, 1));
            bar_book(&mock);
            if lost {
                // Mesmo roteiro de `failed_buy_charges_observed_gold_drop_to_ledger`: depois da
                // falha o personagem (já com as barras) vai fabricar.
                mock.push_ge_buy_lost(crate::client::network_error());
                let mut with_bars = Character { gold: 996, ..trader(1_000, 5, 1) };
                with_bars.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
                mock.push_move(Ok(moved(&with_bars, 1, 1)));
            }
            let dir = tempfile::tempdir().unwrap();
            let account = crate::brain::account::AccountHandle::new();
            account.load_economy(dir.path(), Some(9), &["hero".to_string()]);
            live_loop_with_clock_shared(&mock, "hero", &k, &prof(), Some(1), &fixed_clock, &account).await;
            let mut store = account.economy_store();
            let reasons: Vec<crate::brain::ledger::ReasonRec> = store.as_mut().unwrap().ledger_mut().records().iter()
                .filter_map(|r| match r {
                    crate::brain::ledger::Record::Reason(x) => Some(x.clone()),
                    _ => None,
                })
                .collect();
            if lost {
                assert!(reasons.is_empty(), "{reasons:?}");
            } else {
                assert_eq!(reasons.len(), 1, "{reasons:?}");
                assert_eq!((reasons[0].code.as_str(), reasons[0].character.as_str()), ("copper_bar", "hero"));
                assert!(matches!(reasons[0].reason, crate::brain::ledger::Reason::GearBuy { .. }), "{reasons:?}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn buy_never_drops_gold_below_reserve_even_after_network_error() {
        // 304 de ouro: comprar 2 a 2 deixa exatamente 300. A resposta da compra se perde; antes,
        // o executor retentava a compra (rede = transitório) e comprava de novo abaixo da reserva.
        let k = econ_world_for_repl();
        let mock = MockGameClient::new(trader(crate::world::market::GOLD_RESERVE + 4, 5, 1));
        bar_book(&mock);
        for _ in 0..6 { mock.push_ge_buy_lost(crate::client::network_error()); }
        let mut post = trader(crate::world::market::GOLD_RESERVE, 5, 1);
        post.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
        for _ in 0..3 { mock.push_move(Ok(moved(&post, 1, 1))); }
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(2), &fixed_clock).await;
        let after = crate::client::ActionClient::get_character(&mock, "hero").await.unwrap();
        assert_eq!(n_calls(&mock.calls(), "ge_buy("), 1, "{:?}", mock.calls());
        assert!(after.gold >= crate::world::market::GOLD_RESERVE, "ouro {}", after.gold);
    }

    #[tokio::test(start_paused = true)]
    async fn no_second_buy_when_first_did_not_land_in_inventory() {
        // A compra "deu certo" mas as barras não apareceram no inventário (pending items): o
        // resolvedor pediria de novo a cada tick; o bloqueio impede a segunda compra.
        let k = econ_world_for_repl();
        let hero = trader(1_000, 5, 1);
        let mock = MockGameClient::new(hero.clone());
        bar_book(&mock);
        let poorer = Character { gold: 996, ..hero.clone() };
        mock.push_ge_buy(Ok(crate::models::GeTransactionData { cooldown: expired("buy_ge"), character: poorer,
            extra: crate::models::GeTransactionPayload { order: crate::models::GeTransaction {
                id: "o1".into(), code: "copper_bar".into(), quantity: 2, price: 2, total_price: 4 } } }));
        let poorer_now = Character { gold: 996, ..hero.clone() };
        mock.push_move(Ok(moved(&poorer_now, 3, 0)));
        mock.push_move(Ok(moved(&poorer_now, 3, 0)));
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(3), &fixed_clock).await;
        assert_eq!(n_calls(&mock.calls(), "ge_buy("), 1, "{:?}", mock.calls());
    }

    // --- Fix final (F1): ouro do banco no live_loop ---
    fn econ_bank_world_for_repl() -> Knowledge {
        deep_world_for_repl_with(vec![mtile(5, 1, "grand_exchange", "grand_exchange"), mtile(2, 3, "npc", "merchant"),
            mtile(4, 4, "bank", "bank")])
    }

    #[tokio::test(start_paused = true)]
    async fn buy_with_short_hand_gold_moves_to_bank_withdraws_exact_amount_then_goes_to_ge_and_buys() {
        let k = econ_bank_world_for_repl();
        let hero = trader(2, 0, 0); // 2 na mão
        let mock = MockGameClient::new(hero.clone());
        mock.set_bank_gold(1_000); // vendas creditadas no banco
        bar_book(&mock); // 2 barras a 2 = 4
        mock.push_move(Ok(moved(&hero, 4, 4)));
        let after_withdraw = Character { gold: 4, x: 4, y: 4, ..hero.clone() };
        mock.push_move(Ok(moved(&after_withdraw, 5, 1)));

        let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(4), &fixed_clock).await.spent;

        let acts: Vec<String> = mock.calls().into_iter()
            .filter(|c| c.starts_with("move_") || c.starts_with("withdraw_gold") || c.starts_with("ge_buy")).collect();
        assert_eq!(acts, vec!["move_character(4,4)", "withdraw_gold(hero,2)", "move_character(5,1)", "ge_buy(hero,o1,2)"]);
        assert_eq!(spent, 4, "saque não é gasto; a compra é");
        let c = crate::client::ActionClient::get_character(&mock, "hero").await.unwrap();
        assert_eq!((c.gold, c.quantity_of("copper_bar")), (0, 2));
    }

    #[tokio::test(start_paused = true)]
    async fn withdraw_gold_460_refusal_skips_buy_window_no_loop() {
        let k = econ_bank_world_for_repl();
        let mock = MockGameClient::new(trader(2, 4, 4)); // já no banco
        mock.set_bank_gold(1_000);
        bar_book(&mock);
        mock.push_withdraw_gold(Err(GameError::InsufficientBankGold { message: "Insufficient gold in your bank.".into() }));
        mock.push_move(Ok(move_ok(2, 0)));
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await;
        let calls = mock.calls();
        assert_eq!(n_calls(&calls, "withdraw_gold("), 1, "{calls:?}");
        assert_eq!(n_calls(&calls, "ge_buy("), 0);
        // Banco relido logo após a recusa (saldo incerto); sem strike (nenhuma releitura de backoff extra).
        assert_eq!(n_calls(&mock.data_calls(), "get_bank_details"), 2, "{:?}", mock.data_calls());
        assert_eq!(n_calls(&calls, "move_character(2,0)"), 1, "a compra sai da janela: fabrica");
    }

    #[tokio::test(start_paused = true)]
    async fn total_wealth_never_below_reserve_after_buy_sequence() {
        // Mão 2 + banco 302 = 304: a compra de 4 deixa exatamente 300 de riqueza, e para por aí.
        let k = econ_bank_world_for_repl();
        let hero = trader(2, 0, 0);
        let mock = MockGameClient::new(hero.clone());
        mock.set_bank_gold(302);
        bar_book(&mock);
        mock.push_move(Ok(moved(&hero, 4, 4)));
        let after_withdraw = Character { gold: 4, x: 4, y: 4, ..hero.clone() };
        mock.push_move(Ok(moved(&after_withdraw, 5, 1)));
        for _ in 0..4 { mock.push_move(Ok(moved(&Character { gold: 0, ..hero.clone() }, 1, 1))); }
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(6), &fixed_clock).await;
        let c = crate::client::ActionClient::get_character(&mock, "hero").await.unwrap();
        let bank = crate::client::ActionClient::get_bank_details(&mock).await.unwrap().gold;
        assert!(c.gold + bank >= crate::world::market::GOLD_RESERVE, "mão {} + banco {}", c.gold, bank);
        assert!(n_calls(&mock.calls(), "ge_buy(") <= 1);
        // Riqueza 303: nenhuma compra (nem saque).
        let mock = MockGameClient::new(trader(2, 0, 0));
        mock.set_bank_gold(301);
        bar_book(&mock);
        mock.push_move(Ok(move_ok(2, 0)));
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await;
        assert_eq!(n_calls(&mock.calls(), "withdraw_gold(") + n_calls(&mock.calls(), "ge_buy("), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn network_error_withdraw_then_failed_reread_never_dips_below_reserve() {
        // Mão 2, banco 1000. O saque de 2 chega ao servidor (mão 4, banco 998) mas a resposta se
        // perde, e daí em diante toda leitura do banco falha. Com o banco incerto, a riqueza é só
        // a mão (4 < reserva): nenhuma compra — antes contava o banco velho (1000) e comprava.
        let k = econ_bank_world_for_repl();
        let mock = MockGameClient::new(trader(2, 4, 4));
        mock.set_bank_gold(1_000);
        bar_book(&mock);
        mock.push_withdraw_gold_lost_then_reads_fail(crate::client::network_error());
        for _ in 0..4 { mock.push_move(Ok(moved(&Character { gold: 4, ..trader(4, 4, 4) }, 2, 0))); }
        for _ in 0..4 { mock.push_gather(Ok(crate::client::gather_ok())); }
        live_loop_with_clock(&mock, "hero", &k, &prof(), Some(2), &fixed_clock).await;
        let calls = mock.calls();
        assert_eq!(n_calls(&calls, "withdraw_gold("), 1, "{calls:?}");
        assert_eq!(n_calls(&calls, "ge_buy("), 0, "{calls:?}");
        assert!(n_calls(&mock.data_calls(), "get_bank_details") >= 3, "relê o banco a cada tick: {:?}", mock.data_calls());
    }

    // --- Slice 5 (Task 2): oráculo de 1 personagem ---
    // Roteiro fixo de cenários de economia (compra+craft, saque do banco, 460, resposta perdida,
    // cadência do mercado com luta). Grava ações, leituras de dados, gasto do dia e as linhas de
    // log (sem o timestamp). O arquivo dourado foi gravado com o código da slice 4 ANTES da conta
    // compartilhada: com 1 personagem, a conta compartilhada tem que dar exatamente o mesmo.
    // Regravar (só de propósito): ORACLE_RECORD=1 cargo test single_character_identical_to_slice4
    async fn slice4_trace() -> String {
        crate::logging::capture::start();
        // Tira a marca de nível: o oráculo prova o comportamento, não o formato.
        fn strip_ts(l: &str) -> String {
            l.trim_start_matches("WARN ").trim_start_matches("ERRO ").to_string()
        }
        let mut out = String::new();
        let mut record = |label: &str, mock: &MockGameClient, spent: i32| {
            out.push_str(&format!("== {label}\nspent {spent}\n"));
            for c in mock.calls() { out.push_str(&format!("call {c}\n")); }
            for c in mock.data_calls() { out.push_str(&format!("data {c}\n")); }
            for l in crate::logging::capture::lines() { out.push_str(&format!("log {}\n", strip_ts(&l))); }
        };
        crate::logging::capture::start();
        // 1) compra 2 barras no GE e fabrica a espada.
        {
            let k = econ_world_for_repl();
            let hero = trader(1_000, 0, 0);
            let mock = MockGameClient::new(hero.clone());
            bar_book(&mock);
            let mut with_bars = Character { gold: 996, ..hero.clone() };
            with_bars.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
            let mut with_sword = Character { x: 1, y: 1, ..with_bars.clone() };
            with_sword.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_sword".into(), quantity: 1 }];
            mock.push_move(Ok(moved(&hero, 5, 1)));
            mock.push_move(Ok(moved(&with_bars, 1, 1)));
            mock.push_craft(Ok(crate::models::CraftData { cooldown: expired("crafting"), character: with_sword,
                extra: crate::models::SkillPayload { details: crate::models::SkillInfo { xp: 0, items: vec![] } } }));
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(4), &fixed_clock).await.spent;
            record("buy_then_craft", &mock, spent);
        }
        // 2) mão curta: banco → saque exato → GE → compra.
        {
            let k = econ_bank_world_for_repl();
            let hero = trader(2, 0, 0);
            let mock = MockGameClient::new(hero.clone());
            mock.set_bank_gold(1_000);
            bar_book(&mock);
            mock.push_move(Ok(moved(&hero, 4, 4)));
            let after_withdraw = Character { gold: 4, x: 4, y: 4, ..hero.clone() };
            mock.push_move(Ok(moved(&after_withdraw, 5, 1)));
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(4), &fixed_clock).await.spent;
            record("bank_withdraw_buy", &mock, spent);
        }
        // 3) saque recusado (460).
        {
            let k = econ_bank_world_for_repl();
            let mock = MockGameClient::new(trader(2, 4, 4));
            mock.set_bank_gold(1_000);
            bar_book(&mock);
            mock.push_withdraw_gold(Err(GameError::InsufficientBankGold { message: "Insufficient gold in your bank.".into() }));
            mock.push_move(Ok(move_ok(2, 0)));
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await.spent;
            record("withdraw_460", &mock, spent);
        }
        // 4) compra com a resposta perdida (queda de ouro contabilizada).
        {
            let k = econ_world_for_repl();
            let mock = MockGameClient::new(trader(1_000, 5, 1));
            bar_book(&mock);
            mock.push_ge_buy_lost(crate::client::network_error());
            let mut with_bars = Character { gold: 996, ..trader(1_000, 5, 1) };
            with_bars.inventory = vec![crate::models::InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 2 }];
            mock.push_move(Ok(moved(&with_bars, 1, 1)));
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await.spent;
            record("lost_buy_response", &mock, spent);
        }
        // 5) compra recusada (tile errado): skip-list, sem strike.
        {
            let k = econ_world_for_repl();
            let mock = MockGameClient::new(trader(1_000, 5, 1));
            bar_book(&mock);
            mock.push_ge_buy(Err(GameError::NotOnTile { message: "Grand Exchange not found on this map.".into() }));
            mock.push_move(Ok(move_ok(2, 0)));
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(1), &fixed_clock).await.spent;
            record("refused_buy", &mock, spent);
        }
        // 6) cadência do mercado em 45 lutas (banco + book + NPC).
        {
            let k = fight_market_world();
            let mock = MockGameClient::new(trader(1_000, 3, 0));
            mock.set_bank_gold(500);
            bar_book(&mock);
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(45), &fixed_clock).await.spent;
            record("fight_cadence", &mock, spent);
        }
        // 7) mercado fora do ar.
        {
            let k = fight_market_world();
            let mock = MockGameClient::new(trader(1_000, 3, 0));
            mock.fail_market_reads(true);
            let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(65), &fixed_clock).await.spent;
            record("market_down", &mock, spent);
        }
        out
    }

    #[tokio::test(start_paused = true)]
    async fn single_character_identical_to_slice4() {
        let got = slice4_trace().await;
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/testdata/slice4_oracle.txt");
        if std::env::var("ORACLE_RECORD").as_deref() == Ok("1") {
            std::fs::write(path, &got).unwrap();
        }
        let want = include_str!("testdata/slice4_oracle.txt");
        if got != want {
            let first = got.lines().zip(want.lines()).position(|(a, b)| a != b);
            panic!("diverge da slice 4 na linha {first:?}:\n--- got\n{got}");
        }
    }

    // --- Slice 5 (Task 2): vários personagens na MESMA conta ---

    #[tokio::test(start_paused = true)]
    async fn five_characters_share_one_bank_read_per_period() {
        // 5 personagens lutando em passo com banco no mapa (gear importa): o banco inteiro é lido
        // nos ticks 0, 20, 40 DA CONTA — 3 leituras somando os 5, não 15.
        let mtile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let base = fight_market_world();
        let k = Knowledge::build(vec![], vec![mtile(3, 0, "monster", "chicken"), mtile(5, 1, "grand_exchange", "grand_exchange"),
            mtile(2, 3, "npc", "merchant"), mtile(6, 6, "bank", "bank")],
            base.monsters_by_priority((0, 0)).into_iter().map(|(m, _)| m.clone()).collect(),
            vec![base.item("wooden_stick").unwrap().clone()]);
        let names = ["a", "b", "c", "d", "e"];
        let mocks: Vec<MockGameClient> = names.iter().map(|n| {
            let mut c = trader(1_000, 3, 0);
            c.name = n.to_string();
            let m = MockGameClient::new(c);
            m.set_action_delay(std::time::Duration::from_secs(1));
            bar_book(&m);
            m
        }).collect();
        let account = crate::brain::account::AccountHandle::new();
        let p = prof();
        tokio::join!(
            live_loop_with_clock_shared(&mocks[0], "a", &k, &p, Some(45), &fixed_clock, &account),
            live_loop_with_clock_shared(&mocks[1], "b", &k, &p, Some(45), &fixed_clock, &account),
            live_loop_with_clock_shared(&mocks[2], "c", &k, &p, Some(45), &fixed_clock, &account),
            live_loop_with_clock_shared(&mocks[3], "d", &k, &p, Some(45), &fixed_clock, &account),
            live_loop_with_clock_shared(&mocks[4], "e", &k, &p, Some(45), &fixed_clock, &account),
        );
        let calls: Vec<String> = mocks.iter().flat_map(|m| m.calls()).collect();
        assert_eq!(n_calls(&calls, "fight("), 225, "{calls:?}");
        assert_eq!(n_calls(&calls, "get_bank_items"), 3, "{calls:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn market_refresh_runs_once_per_period_across_characters() {
        // 3 personagens lutando em passo (1 s por luta) sobre a mesma conta: o book é lido nos
        // ticks 0, 20, 40 DA CONTA — 3 leituras somando os 3, não 9 (uma por personagem).
        let k = fight_market_world();
        let mocks: Vec<MockGameClient> = ["a", "b", "c"].iter().map(|n| {
            let mut c = trader(1_000, 3, 0);
            c.name = n.to_string();
            let m = MockGameClient::new(c);
            m.set_action_delay(std::time::Duration::from_secs(1));
            bar_book(&m);
            m
        }).collect();
        let account = crate::brain::account::AccountHandle::new();
        let p = prof();
        tokio::join!(
            live_loop_with_clock_shared(&mocks[0], "a", &k, &p, Some(45), &fixed_clock, &account),
            live_loop_with_clock_shared(&mocks[1], "b", &k, &p, Some(45), &fixed_clock, &account),
            live_loop_with_clock_shared(&mocks[2], "c", &k, &p, Some(45), &fixed_clock, &account),
        );
        let data: Vec<String> = mocks.iter().flat_map(|m| m.data_calls()).collect();
        let fights: usize = mocks.iter().map(|m| n_calls(&m.calls(), "fight(")).sum();
        assert_eq!(fights, 135);
        assert_eq!(n_calls(&data, "get_ge_orders"), 3, "{data:?}");
        assert_eq!(n_calls(&data, "get_bank_details"), 3, "{data:?}");
        assert_eq!(n_calls(&data, "get_npc_items"), 1, "{data:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn two_characters_never_jointly_pass_the_daily_cap() {
        // Gasto do dia da conta já em 196: só UMA compra de 4 cabe. A compra de A fica "em voo"
        // (1 s); B decide no meio dela e já vê os 4 reservados → não compra (fabrica).
        let k = econ_world_for_repl();
        let account = crate::brain::account::AccountHandle::new();
        let p = prof();
        account.with(|a| a.book_spend(fixed_clock(), crate::world::market::DAILY_SPEND_CAP - 4)).await;
        let ma = MockGameClient::new(trader(1_000, 5, 1));
        let mb = MockGameClient::new(trader(1_000, 5, 1));
        for m in [&ma, &mb] {
            bar_book(m);
            m.set_action_delay(std::time::Duration::from_secs(1));
            m.push_move(Ok(move_ok(2, 0)));
        }
        let (ra, rb) = tokio::join!(
            live_loop_with_clock_shared(&ma, "a", &k, &p, Some(1), &fixed_clock, &account),
            live_loop_with_clock_shared(&mb, "b", &k, &p, Some(1), &fixed_clock, &account),
        );
        let buys = n_calls(&ma.calls(), "ge_buy(") + n_calls(&mb.calls(), "ge_buy(");
        assert_eq!(buys, 1, "a: {:?}\nb: {:?}", ma.calls(), mb.calls());
        assert_eq!((ra.spent, rb.spent), (crate::world::market::DAILY_SPEND_CAP, crate::world::market::DAILY_SPEND_CAP));
        assert_eq!(account.with(|a| a.in_flight_total()).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn two_characters_never_jointly_breach_the_reserve_on_shared_bank() {
        // Mão 0 nos dois, banco da CONTA 306 (lido 1x). Cada um quer 2 barras a 2 (4): sozinho,
        // 306 − 4 = 302 ≥ 300. A saca 4 (resposta: banco 302, a base de TODOS) e compra; B decide
        // com 302 e não compra (deixaria 298). Com o cache de banco por personagem (Task 1), B
        // via 306 e os dois juntos furavam a reserva.
        let start = crate::world::market::GOLD_RESERVE + 6;
        let k = econ_bank_world_for_repl();
        let account = crate::brain::account::AccountHandle::new();
        let p = prof();
        let ma = MockGameClient::new(trader(0, 4, 4));
        let mb = MockGameClient::new(trader(0, 4, 4));
        for m in [&ma, &mb] {
            bar_book(m);
            m.set_bank_gold(start);
            m.set_action_delay(std::time::Duration::from_secs(1));
        }
        // A: saque (tick 0) → GE com os 4 na mão (tick 1) → compra (tick 2). B: vai coletar.
        ma.push_move(Ok(moved(&trader(4, 4, 4), 5, 1)));
        for _ in 0..3 { mb.push_move(Ok(move_ok(2, 0))); }
        for _ in 0..3 { mb.push_gather(Ok(crate::client::gather_ok())); }
        tokio::join!(
            live_loop_with_clock_shared(&ma, "a", &k, &p, Some(3), &fixed_clock, &account),
            live_loop_with_clock_shared(&mb, "b", &k, &p, Some(3), &fixed_clock, &account),
        );
        // Cada dublê tem o próprio "banco"; o banco real da conta é um só: soma os saques.
        let hand_a = crate::client::ActionClient::get_character(&ma, "a").await.unwrap().gold;
        let hand_b = crate::client::ActionClient::get_character(&mb, "b").await.unwrap().gold;
        let bank_a = crate::client::ActionClient::get_bank_details(&ma).await.unwrap().gold;
        let bank_b = crate::client::ActionClient::get_bank_details(&mb).await.unwrap().gold;
        let real_bank = start - (start - bank_a) - (start - bank_b);
        assert!(hand_a + hand_b + real_bank >= crate::world::market::GOLD_RESERVE,
            "mãos {hand_a}+{hand_b}, banco real {real_bank}\na: {:?}\nb: {:?}", ma.calls(), mb.calls());
        assert_eq!(n_calls(&ma.calls(), "ge_buy(") + n_calls(&mb.calls(), "ge_buy("), 1);
    }

    // --- Slice 5 (Task 2, fix): oráculo dos caminhos de VENDA (1 personagem) ---
    // Venda ao NPC, ordem de venda no GE, cancelamento da ordem velha e renda de vendas creditada
    // no banco. O arquivo dourado foi gravado com o código de 6fba1b3 (slice 4 + Task 1, antes da
    // conta compartilhada) com o mesmo dublê; aqui tem que dar idêntico.
    // Regravar (só de propósito): ORACLE_RECORD=1 cargo test single_character_sell_paths_identical_to_slice4
    fn sell_world() -> Knowledge {
        let chicken = crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
        };
        let item = |code: &str, type_: &str, effects: Vec<crate::world::models::Effect>| crate::world::models::Item {
            conditions: vec![], effects, code: code.into(), name: code.into(), level: 1, type_: type_.into(),
            subtype: String::new(), craft: None };
        let stick = item("wooden_stick", "weapon", vec![crate::world::models::Effect { code: "attack_earth".into(), value: 4 }]);
        Knowledge::build(vec![], vec![mtile(3, 0, "monster", "chicken"), mtile(5, 1, "grand_exchange", "grand_exchange"),
            mtile(2, 3, "npc", "merchant")], vec![chicken],
            vec![stick, item("feather", "resource", vec![]), item("ash_wood", "resource", vec![])])
    }

    async fn sell_trace() -> String {
        // Tira a marca de nível: o oráculo prova o comportamento, não o formato.
        fn strip_ts(l: &str) -> String {
            l.trim_start_matches("WARN ").trim_start_matches("ERRO ").to_string()
        }
        crate::logging::capture::start();
        let k = sell_world();
        let mut hero = trader(1_000, 3, 0);
        // Mochila 42/60 (≥ 60%: venda ativa) e ash_wood 12 × 9 ≥ 100 (venda urgente): vende cedo.
        hero.inventory_max_items = 60;
        hero.inventory = vec![
            crate::models::InventorySlot { slot: 0, code: "feather".into(), quantity: 30 },
            crate::models::InventorySlot { slot: 1, code: "ash_wood".into(), quantity: 12 },
        ];
        let mock = MockGameClient::new(hero);
        mock.set_auto_moves(true);
        // Perde a 70ª luta: o chicken sai da escolha e sobra o mercado — a ordem do GE (velha,
        // 60+ ticks) é cancelada.
        mock.lose_fights_after(69);
        mock.set_npc_items(vec![crate::world::models::NpcItem { code: "feather".into(), npc: "merchant".into(),
            currency: "gold".into(), buy_price: None, sell_price: Some(2) }]);
        mock.set_ge_book(vec![book_order("x1", "other", "ash_wood", 5, 10), book_order("x2", "other2", "ash_wood", 5, 11),
            book_order("x3", "other3", "ash_wood", 5, 12)]);
        mock.set_ge_history("ash_wood", (0..3).map(|i| crate::world::models::GeHistoryEntry { order_id: format!("h{i}"),
            seller: "s".into(), buyer: "b".into(), code: "ash_wood".into(), quantity: 1, price: 10, sold_at: "t".into() }).collect());
        // Banco: base 1000, depois uma venda creditada (+240) na 3ª leitura.
        mock.push_bank_gold_reads(&[1_000, 1_000, 1_240]);
        let spent = live_loop_with_clock(&mock, "hero", &k, &prof(), Some(100), &fixed_clock).await.spent;
        let mut out = format!("spent {spent}\n");
        for c in mock.calls() { out.push_str(&format!("call {c}\n")); }
        for c in mock.data_calls() { out.push_str(&format!("data {c}\n")); }
        for l in crate::logging::capture::lines() { out.push_str(&format!("log {}\n", strip_ts(&l))); }
        out
    }

    #[tokio::test(start_paused = true)]
    async fn single_character_sell_paths_identical_to_slice4() {
        let got = sell_trace().await;
        for needle in ["call npc_sell(", "call ge_create_sell_order(", "call ge_cancel(", "vendas creditaram 240"] {
            assert!(got.contains(needle), "roteiro não exercita {needle}:\n{got}");
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/testdata/slice4_sell_oracle.txt");
        if std::env::var("ORACLE_RECORD").as_deref() == Ok("1") {
            std::fs::write(path, &got).unwrap();
        }
        let want = include_str!("testdata/slice4_sell_oracle.txt");
        if got != want {
            let first = got.lines().zip(want.lines()).position(|(a, b)| a != b);
            panic!("diverge da slice 4 na linha {first:?}:\n--- got\n{got}");
        }
    }

    // ---------------- Slice 5 (Task 4): quadro de pedidos entre personagens ----------------
    // Mundo: copper_rocks (2,0) → copper_ore → copper_bar (mining 1, 3 ore, workshop (1,0)) →
    // copper_sword (weaponcrafting 3, 2 barras, workshop (1,1)); wc_kit (weaponcrafting 1, 1 ore)
    // para treinar; chicken (3,0) nível 1, wolf (7,7) nível 5; banco (5,5). iron_sword (sem receita)
    // já vestida por quem não deve querer a copper_sword (o produtor e o minerador).
    fn board_world() -> &'static Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Effect, Item, Monster, RecipeItem, Resource};
        let mon = |code: &str, level: i32, hp: i32| Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.into(), name: code.into(), level, hp, attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![] };
        let it = |code: &str, ty: &str, atk: i32, craft: Option<CraftInfo>| Item { conditions: vec![], code: code.into(), name: code.into(),
            level: 1, type_: ty.into(), subtype: String::new(), craft,
            effects: if atk > 0 { vec![Effect { code: "attack_earth".into(), value: atk }] } else { vec![] } };
        let rec = |skill: &str, level: i32, ing: &str, q: i32| Some(CraftInfo { skill: skill.into(), level, quantity: 1,
            items: vec![RecipeItem { code: ing.into(), quantity: q }] });
        Box::leak(Box::new(Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![mtile(3, 0, "monster", "chicken"), mtile(7, 7, "monster", "wolf"), mtile(5, 5, "bank", "bank"),
                 mtile(2, 0, "resource", "copper_rocks"), mtile(1, 0, "workshop", "mining"), mtile(1, 1, "workshop", "weaponcrafting")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            vec![it("wooden_stick", "weapon", 4, None), it("iron_sword", "weapon", 60, None), it("copper_ore", "resource", 0, None),
                 it("copper_bar", "resource", 0, rec("mining", 1, "copper_ore", 3)),
                 it("copper_sword", "weapon", 20, rec("weaponcrafting", 3, "copper_bar", 2)),
                 it("wc_kit", "resource", 0, rec("weaponcrafting", 1, "copper_ore", 1))],
        )))
    }
    fn board_char(name: &str, weapon: &str, atk: i32, mining: i32, wc: i32) -> crate::models::Character {
        let mut c = crate::client::character_at(0, 0);
        c.name = name.into();
        c.weapon_slot = weapon.into();
        c.attack_earth = atk;
        c.mining_level = mining;
        c.weaponcrafting_level = wc;
        c.woodcutting_level = 1;
        c.gearcrafting_level = 1;
        c.jewelrycrafting_level = 1;
        c.gold = 77;
        c
    }
    // Lutador (weaponcrafting 1: não fabrica a copper_sword), artesão (weaponcrafting 3) e minerador.
    async fn run_board_sim(ticks: usize, refuse_fighter_withdraws: u32) -> (crate::client::SimClient, crate::brain::account::AccountHandle) {
        run_board_sim_with(ticks, refuse_fighter_withdraws, board_world(), |_| {}).await
    }
    async fn run_board_sim_with(ticks: usize, refuse_fighter_withdraws: u32, k: &'static Knowledge, setup: impl FnOnce(&crate::client::SimClient))
        -> (crate::client::SimClient, crate::brain::account::AccountHandle) {
        use crate::brain::profile::{CharacterProfile, Role};
        let sim = crate::client::SimClient::new(k, vec![
            board_char("Vang", "wooden_stick", 4, 1, 1),
            board_char("Smith", "iron_sword", 60, 1, 3),
            board_char("Miner", "iron_sword", 60, 1, 1),
        ], vec![]);
        sim.refuse_withdraws("Vang", refuse_fighter_withdraws);
        setup(&sim);
        let account = crate::brain::account::AccountHandle::new();
        let (pf, pc, pm) = (CharacterProfile::for_role(Role::Fighter), CharacterProfile::for_role(Role::Crafter), CharacterProfile::for_role(Role::Miner));
        tokio::join!(
            live_loop_with_clock_shared(&sim, "Vang", k, &pf, Some(ticks), &fixed_clock, &account),
            live_loop_with_clock_shared(&sim, "Smith", k, &pc, Some(ticks), &fixed_clock, &account),
            live_loop_with_clock_shared(&sim, "Miner", k, &pm, Some(ticks), &fixed_clock, &account),
        );
        (sim, account)
    }
    fn count(calls: &[String], prefix: &str) -> usize { calls.iter().filter(|c| c.starts_with(prefix)).count() }

    #[tokio::test(start_paused = true)]
    async fn multi_character_request_flow_end_to_end() {
        // O lutador quer a copper_sword (destrava o wolf) mas não tem weaponcrafting 3; o artesão
        // tem. Pedido → o artesão coleta/fabrica/deposita → o lutador saca e equipa. Ouro intocado.
        let (sim, account) = run_board_sim(80, 0).await;
        let (v, sm, mi) = (sim.calls_of("Vang"), sim.calls_of("Smith"), sim.calls_of("Miner"));
        assert_eq!(count(&sm, "craft(copper_sword"), 1, "o artesão fabrica a espada uma vez\nSmith: {sm:?}");
        assert_eq!(count(&sm, "deposit(copper_sword"), 1, "{sm:?}");
        assert_eq!(count(&v, "craft(wc_kit"), 0, "o lutador não treinou weaponcrafting à toa: {v:?}");
        assert_eq!(count(&v, "withdraw(copper_sword"), 1, "{v:?}");
        assert!(v.iter().any(|c| c.starts_with("equip(copper_sword")), "{v:?}");
        assert_eq!(sim.character("Vang").weapon_slot, "copper_sword");
        assert_eq!(count(&mi, "craft(copper_sword"), 0);
        for n in ["Vang", "Smith", "Miner"] { assert_eq!(sim.character(n).gold, 77, "ouro de {n} intocado"); }
        assert_eq!(sim.world.lock().unwrap().bank_gold, 0);
        assert_eq!(account.with(|a| a.requests.len()).await, 0, "pedido completado e fora do quadro");
    }

    #[tokio::test(start_paused = true)]
    async fn producer_ping_pong_bounded() {
        // Rodando bem mais que o necessário: o item é feito UMA vez, sacado UMA vez, o pedido some
        // e nunca é repostado (o quadro postou exatamente 1 pedido); nada fica reservado.
        let (sim, account) = run_board_sim(200, 0).await;
        let (v, sm) = (sim.calls_of("Vang"), sim.calls_of("Smith"));
        assert_eq!(count(&sm, "craft(copper_sword"), 1, "{sm:?}");
        assert_eq!(count(&v, "withdraw(copper_sword"), 1, "{v:?}");
        assert_eq!(account.with(|a| (a.requests.len(), a.requests.posted_total())).await, (0, 1));
        assert_eq!(account.with(|a| a.requests.reserved_codes()).await, Vec::<String>::new());
        assert_eq!(sim.bank_qty("copper_sword"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn refused_withdraw_skips_no_loop() {
        // Todo saque do lutador é recusado (404): nenhuma repetição em laço — os saques são poucos
        // (skip-lists por janela/sessão), ninguém para por circuit-breaker e o artesão não refaz a
        // espada (o pedido Ready expira; a reserva é largada).
        let (sim, account) = run_board_sim(200, 1_000).await;
        let (v, sm) = (sim.calls_of("Vang"), sim.calls_of("Smith"));
        let tries = v.iter().filter(|c| c.starts_with("withdraw(copper_sword")).count();
        assert!((1..=200 / 20 + 2).contains(&tries), "saques recusados: {tries}\n{v:?}");
        assert_eq!(count(&sm, "craft(copper_sword"), 1, "{sm:?}");
        assert!(account.with(|a| a.requests.posted_total()).await <= 2, "no máximo 1 repostagem depois do cooldown");
    }

    // ---------------- fix da review da Task 4 ----------------

    // Variante do board_world: a copper_sword não existe; big_sword (weaponcrafting 1, o lutador faz)
    // pede 10 blade (weaponcrafting 3, 1 copper_bar cada) — o pedido é de 10 blades.
    fn bulk_world() -> &'static Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Effect, Item, Monster, RecipeItem, Resource};
        let mon = |code: &str, level: i32, hp: i32| Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.into(), name: code.into(), level, hp, attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![] };
        let it = |code: &str, ty: &str, atk: i32, craft: Option<CraftInfo>| Item { conditions: vec![], code: code.into(), name: code.into(),
            level: 1, type_: ty.into(), subtype: String::new(), craft,
            effects: if atk > 0 { vec![Effect { code: "attack_earth".into(), value: atk }] } else { vec![] } };
        let rec = |skill: &str, level: i32, ing: &str, q: i32| Some(CraftInfo { skill: skill.into(), level, quantity: 1,
            items: vec![RecipeItem { code: ing.into(), quantity: q }] });
        Box::leak(Box::new(Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![mtile(3, 0, "monster", "chicken"), mtile(7, 7, "monster", "wolf"), mtile(5, 5, "bank", "bank"),
                 mtile(2, 0, "resource", "copper_rocks"), mtile(1, 0, "workshop", "mining"), mtile(1, 1, "workshop", "weaponcrafting")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            vec![it("wooden_stick", "weapon", 4, None), it("iron_sword", "weapon", 60, None), it("copper_ore", "resource", 0, None),
                 it("copper_bar", "resource", 0, rec("mining", 1, "copper_ore", 1)),
                 it("blade", "resource", 0, rec("weaponcrafting", 3, "copper_bar", 1)),
                 it("big_sword", "weapon", 20, rec("weaponcrafting", 1, "blade", 10)),
                 it("wc_kit", "resource", 0, rec("weaponcrafting", 1, "copper_ore", 1))],
        )))
    }

    #[tokio::test(start_paused = true)]
    async fn delivered_never_double_counted_under_inventory_pressure() {
        // Pedido de 10 blades; o artesão tem mochila de 8: deposita em partes (Deposit a 80% e o
        // depósito do pedido). Cada parte fica reservada na hora; ele nunca saca as próprias, nunca
        // fabrica blade a mais; o lutador junta as 10 (saques parciais inclusive), faz e equipa.
        let (sim, account) = run_board_sim_with(260, 0, bulk_world(), |sim| sim.set_inv_max("Smith", 8)).await;
        let (v, sm) = (sim.calls_of("Vang"), sim.calls_of("Smith"));
        assert_eq!(count(&sm, "craft(blade"), 10, "exatamente 10 blades\nSmith: {sm:?}");
        assert_eq!(count(&sm, "withdraw(blade"), 0, "o produtor nunca saca as próprias unidades: {sm:?}");
        assert!(count(&sm, "deposit(blade") >= 2, "depositou em partes: {sm:?}");
        assert_eq!(count(&v, "craft(big_sword"), 1, "{v:?}");
        assert_eq!(sim.character("Vang").weapon_slot, "big_sword", "{v:?}");
        assert_eq!(sim.bank_qty("blade"), 0);
        assert_eq!(account.with(|a| (a.requests.len(), a.requests.posted_total())).await, (0, 1));
        for n in ["Vang", "Smith", "Miner"] { assert_eq!(sim.character(n).gold, 77); }
    }

    #[tokio::test(start_paused = true)]
    async fn bank_full_on_product_deposit_waits_then_gives_up() {
        // 462 em todo depósito da espada: sem strike, 3 tentativas espaçadas pela janela, depois o
        // claim sai, o item vai ao skip da sessão (não refaz) e o artesão segue jogando.
        let (sim, account) = run_board_sim_with(150, 0, board_world(), |sim| sim.bank_full_for("copper_sword")).await;
        let sm = sim.calls_of("Smith");
        assert_eq!(count(&sm, "deposit(copper_sword"), DEPOSIT_FULL_MAX_FAILS as usize, "{sm:?}");
        assert_eq!(count(&sm, "craft(copper_sword"), 1, "não refaz: {sm:?}");
        assert!(sm.len() > 40 && sm.last().is_some_and(|c| c == "fight"), "seguiu jogando (sem circuit-breaker): {sm:?}");
        assert_eq!(sim.character("Smith").quantity_of("copper_sword"), 1, "o produto ficou com ele");
        assert!(account.with(|a| a.requests.claim_of("Smith").is_none()).await);
    }

    #[tokio::test(start_paused = true)]
    async fn stuck_claim_released_early() {
        // Smith (weaponcrafting 1) segura um claim de copper_sword que não consegue fazer: larga em
        // STUCK_CLAIM_TICKS ticks, não em CLAIM_TTL.
        use crate::brain::profile::{CharacterProfile, Role};
        let k = board_world();
        let sim = crate::client::SimClient::new(k, vec![board_char("Smith", "iron_sword", 60, 1, 1)], vec![]);
        let account = crate::brain::account::AccountHandle::new();
        let id = account.with(|a| { let id = a.requests.post("copper_sword", 1, "Vang", 0).unwrap(); a.requests.claim(id, "Smith", 0); id }).await;
        let p = CharacterProfile::for_role(Role::Crafter);
        live_loop_with_clock_shared(&sim, "Smith", k, &p, Some(6), &fixed_clock, &account).await;
        let r = account.with(|a| a.requests.get(id).cloned()).await.unwrap();
        assert!(r.is_open(), "claim largado: {r:?}");
    }

    #[test]
    fn lost_claim_detected_on_producer_side() {
        use crate::brain::account::{Request, RequestState};
        let r = |id, state| Request { id, item: "x".into(), qty: 1, requester: "f".into(), posted_tick: 0, state, touched_tick: 0, delivered: 0, for_fighter: false };
        let last = (1, "x".to_string());
        let mine = r(1, RequestState::Claimed { by: "me".into() });
        assert_eq!(claim_lost(Some(&last), Some(&mine), Some(&mine)), None, "ainda meu");
        assert_eq!(claim_lost(Some(&last), None, Some(&r(1, RequestState::Open))), Some("x".into()), "voltou a Open (velho)");
        assert_eq!(claim_lost(Some(&last), None, Some(&r(1, RequestState::Claimed { by: "other".into() }))), Some("x".into()));
        assert_eq!(claim_lost(Some(&last), None, Some(&r(1, RequestState::Ready))), None, "entregue");
        assert_eq!(claim_lost(Some(&last), None, None), None, "completado (sacado)");
        assert_eq!(claim_lost(None, None, None), None);
    }

    // ---------------- review final da slice 5: banco cheio (C1) ----------------

    // Generalista de mochila quase cheia (9/10, acima de 80%: deposita; 1 vaga: ainda luta) com
    // códigos que o banco não aceita (banco cheio). A 10/10 nem luta (497) — ver o teste do re-review.
    async fn run_bank_full(ticks: usize, blocked: &[&str]) -> (crate::client::SimClient, LoopOutcome) {
        let k = board_world();
        let mut c = board_char("Solo", "iron_sword", 60, 1, 1);
        c.inventory_max_items = 10;
        c.inventory = vec![
            crate::models::InventorySlot { slot: 1, code: "copper_ore".into(), quantity: 8 },
            crate::models::InventorySlot { slot: 2, code: "copper_bar".into(), quantity: 1 },
        ];
        let sim = crate::client::SimClient::new(k, vec![c], vec![]);
        for b in blocked { sim.bank_full_for(b); }
        let account = crate::brain::account::AccountHandle::new();
        let out = live_loop_with_clock_shared(&sim, "Solo", k, &prof(), Some(ticks), &fixed_clock, &account).await;
        (sim, out)
    }

    #[tokio::test(start_paused = true)]
    async fn bank_full_does_not_trip_circuit_breaker() {
        // Banco cheio para TUDO o que está na mochila: o depósito pula os códigos (sucesso, sem
        // strike) e o personagem segue jogando até o fim — antes, o 462 abortava o Deposit, que
        // repetia até o circuit-breaker (e o supervisor desistia do personagem).
        let (sim, out) = run_bank_full(30, &["copper_ore", "copper_bar"]).await;
        let calls = sim.calls_of("Solo");
        assert!(matches!(out.end, crate::supervisor::RunEnd::Finished), "{calls:?}");
        assert!(count(&calls, "fight") >= 20, "seguiu lutando: {calls:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn no_deposit_loop_when_only_blocked_codes_remain_in_the_loop() {
        // Só os códigos recusados sobraram: 1 varredura de depósito, depois nada de ir ao banco de
        // novo dentro da janela (sem laço andar-até-o-banco).
        let (sim, _) = run_bank_full(40, &["copper_ore", "copper_bar"]).await;
        let calls = sim.calls_of("Solo");
        assert_eq!(count(&calls, "deposit(copper_ore"), 1, "{calls:?}");
        assert_eq!(count(&calls, "move(5,5)"), 1, "{calls:?}");
        // Banco cheio só para um código: o outro entra normalmente.
        let (sim, _) = run_bank_full(10, &["copper_ore"]).await;
        assert_eq!(sim.bank_qty("copper_bar"), 1);
        assert_eq!(sim.character("Solo").quantity_of("copper_ore"), 8);
    }

    // ---------------- review final da slice 5: corrida de saque (I2) ----------------

    #[tokio::test(start_paused = true)]
    async fn withdraw_race_478_is_window_skip_not_session() {
        // Vang (weaponcrafting 3) vai sacar as 2 barras da espada; o 1º saque bate 478 (outro
        // personagem levou antes — vista do banco velha). A meta sai só por uma JANELA, sem strike;
        // depois volta, saca e fabrica a espada (antes: 478 = recusa de regra → meta fora pela sessão).
        let k = board_world();
        let bank = vec![crate::models::ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let sim = crate::client::SimClient::new(k, vec![board_char("Vang", "wooden_stick", 4, 1, 3)], bank);
        sim.race_withdraws("Vang", 1);
        let account = crate::brain::account::AccountHandle::new();
        let p = crate::brain::profile::CharacterProfile::for_role(crate::brain::profile::Role::Fighter);
        let out = live_loop_with_clock_shared(&sim, "Vang", k, &p, Some(60), &fixed_clock, &account).await;
        let v = sim.calls_of("Vang");
        assert!(matches!(out.end, crate::supervisor::RunEnd::Finished));
        assert_eq!(count(&v, "withdraw(copper_bar"), 2, "1 recusa + 1 sucesso depois da janela: {v:?}");
        assert_eq!(count(&v, "craft(copper_sword"), 1, "a meta voltou: {v:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn withdraw_race_404_is_window_skip_not_session() {
        // Ao vivo (Task 6): a API real responde 404 "Item not found." (não 478) quando outro
        // personagem levou a última unidade do código. Mesma corrida → mesma política do 478.
        let k = board_world();
        let bank = vec![crate::models::ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let sim = crate::client::SimClient::new(k, vec![board_char("Vang", "wooden_stick", 4, 1, 3)], bank);
        sim.race_withdraws_404("Vang", 1);
        let account = crate::brain::account::AccountHandle::new();
        let p = crate::brain::profile::CharacterProfile::for_role(crate::brain::profile::Role::Fighter);
        let out = live_loop_with_clock_shared(&sim, "Vang", k, &p, Some(60), &fixed_clock, &account).await;
        let v = sim.calls_of("Vang");
        assert!(matches!(out.end, crate::supervisor::RunEnd::Finished));
        assert_eq!(count(&v, "withdraw(copper_bar"), 2, "1 corrida 404 + 1 sucesso depois da janela: {v:?}");
        assert_eq!(count(&v, "craft(copper_sword"), 1, "a meta voltou: {v:?}");
    }

    // ---------------- re-review da onda final: laço quente, 497, no-op ----------------

    #[tokio::test(start_paused = true)]
    async fn full_inventory_with_kept_and_blocked_codes_does_not_hot_loop() {
        // Probe do revisor: mochila 9/10 no banco com 1 copper_bar (da cadeia da meta: poupada) e 8
        // feather (banco cheio para feather). O DepositExcept não depositaria nada: antes, 200 ticks
        // em ~4 s virtuais, cada um com GET do personagem e releitura do banco da conta.
        let k = board_world();
        let mut c = board_char("Vang", "wooden_stick", 4, 1, 3);
        c.inventory_max_items = 10;
        (c.x, c.y) = (5, 5);
        c.inventory = vec![
            crate::models::InventorySlot { slot: 1, code: "copper_bar".into(), quantity: 1 },
            crate::models::InventorySlot { slot: 2, code: "feather".into(), quantity: 8 },
        ];
        let sim = crate::client::SimClient::new(k, vec![c], vec![]);
        sim.bank_full_for("feather");
        let account = crate::brain::account::AccountHandle::new();
        let p = crate::brain::profile::CharacterProfile::for_role(crate::brain::profile::Role::Fighter);
        let t0 = tokio::time::Instant::now();
        live_loop_with_clock_shared(&sim, "Vang", k, &p, Some(60), &fixed_clock, &account).await;
        let v = sim.calls_of("Vang");
        assert!(count(&v, "deposit(") <= 2, "sem varredura de depósito em laço: {v:?}");
        assert!(sim.reads_of("Vang") <= 60, "leituras do personagem limitadas: {}", sim.reads_of("Vang"));
        assert!(count(&v, "fight") + count(&v, "gather") > 0, "faz outra coisa: {v:?}");
        assert!(t0.elapsed().as_secs() >= 30, "nunca gira sem cooldown: {:?}", t0.elapsed());
    }

    #[tokio::test(start_paused = true)]
    async fn empty_deposit_sweep_is_not_success() {
        // Mochila 2/2 só com a reserva de tasks_coin: o Deposit (slice 4) vai ao banco e não deposita
        // nada. Não é tick bem-sucedido: não avança, entra na janela (não repete) e não gira.
        let mut ch = character_full_hp(5, 5);
        ch.inventory_max_items = 2;
        ch.inventory = vec![crate::models::InventorySlot { slot: 1, code: crate::models::TASKS_COIN.into(), quantity: 2 }];
        let k = Knowledge::build(vec![], vec![mtile(5, 5, "bank", "bank")], vec![], vec![]);
        let mock = MockGameClient::new(ch);
        let t0 = tokio::time::Instant::now();
        let end = live_loop(&mock, "hero", &k, &prof(), Some(3)).await;
        let calls = mock.calls();
        assert_eq!(end, crate::supervisor::RunEnd::Idle, "{calls:?}");
        assert!(n_calls(&calls, "get_character") <= 3, "1 varredura vazia, depois idle: {calls:?}");
        assert!(t0.elapsed().as_secs() >= NOOP_TICK_SECS, "{:?}", t0.elapsed());
    }

    #[tokio::test(start_paused = true)]
    async fn noop_tick_is_rate_limited() {
        // Move que o servidor diz "já está lá" (490): nenhuma ação com cooldown — o laço dorme
        // NOOP_TICK_SECS antes do próximo tick em vez de girar.
        let k = world();
        let mock = MockGameClient::new(character_full_hp(0, 0));
        for _ in 0..3 { mock.push_move(Err(GameError::AlreadyAtDestination)); }
        let t0 = tokio::time::Instant::now();
        live_loop(&mock, "hero", &k, &prof(), Some(3)).await;
        assert!(t0.elapsed().as_secs() >= 3 * NOOP_TICK_SECS, "{:?} {:?}", t0.elapsed(), mock.calls());
    }

    #[tokio::test(start_paused = true)]
    async fn full_inventory_and_full_bank_does_not_trip_breaker() {
        // Mochila 10/10 e banco cheio para tudo: nada de coletar/lutar (497), nada de depositar; o
        // personagem fica ocioso (Idle → o supervisor reinicia depois) em vez de Stopped por strikes.
        let (sim, out) = run_bank_full_full(&["copper_ore", "copper_bar"]).await;
        let calls = sim.calls_of("Solo");
        assert_ne!(out.end, crate::supervisor::RunEnd::Stopped, "{calls:?}");
        assert_eq!(count(&calls, "gather") + count(&calls, "fight"), 0, "{calls:?}");
        // 497 que escapa (mochila cheia que a L1 não previu): sem strike, janela ociosa.
        let mock = MockGameClient::new(character_full_hp(2, 0));
        for _ in 0..(MAX_CONSECUTIVE_FAILURES + 1) { mock.push_gather(Err(GameError::InventoryFull)); }
        mock.push_gather(Ok(gather_ok()));
        let t0 = tokio::time::Instant::now();
        let end = live_loop(&mock, "hero", &world(), &prof(), Some(1)).await;
        assert_eq!(end, crate::supervisor::RunEnd::Finished, "{:?}", mock.calls());
        assert!(t0.elapsed() >= INVENTORY_FULL_IDLE * (MAX_CONSECUTIVE_FAILURES + 1));
    }

    async fn run_bank_full_full(blocked: &[&str]) -> (crate::client::SimClient, LoopOutcome) {
        let k = board_world();
        let mut c = board_char("Solo", "iron_sword", 60, 1, 1);
        c.inventory_max_items = 10;
        c.inventory = vec![
            crate::models::InventorySlot { slot: 1, code: "copper_ore".into(), quantity: 9 },
            crate::models::InventorySlot { slot: 2, code: "copper_bar".into(), quantity: 1 },
        ];
        let sim = crate::client::SimClient::new(k, vec![c], vec![]);
        for b in blocked { sim.bank_full_for(b); }
        let account = crate::brain::account::AccountHandle::new();
        let out = live_loop_with_clock_shared(&sim, "Solo", k, &prof(), Some(30), &fixed_clock, &account).await;
        (sim, out)
    }

    #[tokio::test(start_paused = true)]
    async fn empty_sweeps_advance_windows_and_never_spin() {
        // Probe do re-check: Vang (weaponcrafting 3) 8/10 só com junk (banco cheio para junk), 2
        // barras no banco. Antes: GearStage → Deposit vazio sem avançar o tick por 1 h (600 POSTs).
        let k = board_world();
        let mut c = board_char("Vang", "wooden_stick", 4, 1, 3);
        c.inventory_max_items = 10;
        (c.x, c.y) = (5, 5);
        c.inventory = vec![crate::models::InventorySlot { slot: 1, code: "junk".into(), quantity: 8 }];
        let bank = vec![crate::models::ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let sim = crate::client::SimClient::new(k, vec![c], bank);
        sim.bank_full_for("junk");
        let account = crate::brain::account::AccountHandle::new();
        let p = crate::brain::profile::CharacterProfile::for_role(crate::brain::profile::Role::Fighter);
        let t0 = tokio::time::Instant::now();
        let r = tokio::time::timeout(std::time::Duration::from_secs(3600),
            live_loop_with_clock_shared(&sim, "Vang", k, &p, Some(500), &fixed_clock, &account)).await;
        let v = sim.calls_of("Vang");
        assert!(r.is_ok(), "o tick anda: chega ao limite de 500 ticks dentro de 1 h virtual");
        // No máximo 1 nova tentativa por janela (o banco pode ter liberado espaço), nunca em laço.
        let windows = 500 / BANK_FULL_WINDOW_TICKS + 1;
        assert!(count(&v, "deposit(") <= windows, "varreduras: {} > {windows}", count(&v, "deposit("));
        assert!(t0.elapsed().as_secs() >= 400, "{:?}", t0.elapsed());
        assert!(sim.reads_of("Vang") <= 1_200, "leituras: {}", sim.reads_of("Vang"));
        assert!(count(&v, "fight") > 0, "faz outra coisa: {:?}", &v[..v.len().min(20)]);
    }

    // ---------------- Stage 3 (Task 4): pausa cooperativa e meta fixada travada ----------------

    #[tokio::test(start_paused = true)]
    async fn live_loop_pauses_at_tick_boundary_and_releases_board() {
        use crate::brain::profile::{CharacterProfile, Role};
        use crate::telemetry::Telemetry;
        use protocol::CharacterRequest;

        crate::logging::capture::start();
        let k = board_world();
        let sim = crate::client::SimClient::new(k, vec![board_char("Smith", "iron_sword", 60, 1, 3)], vec![]);
        let t = Telemetry::enabled(&[("Smith".into(), "crafter".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        let p = CharacterProfile::for_role(Role::Crafter);

        // Pedido de Vang reivindicado por Smith + um pedido postado por Smith.
        let (claimed_id, own_id) = account.with(|a| {
            let cid = a.requests.post("copper_sword", 1, "Vang", 0).unwrap();
            assert!(a.requests.claim(cid, "Smith", 0));
            let oid = a.requests.post("iron_bar", 2, "Smith", 0).unwrap();
            (cid, oid)
        }).await;
        account.with(|a| a.control_mut().set_pin("Smith".into(), "ach".into(), 0)).await;

        let acc_pause = account.clone();
        tokio::spawn(async move {
            // Cada ação do SimClient leva 1 s: pausa no meio do 1º passo (500 ms).
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let res = acc_pause.cmd_pause(k, CharacterRequest { character: "Smith".into() }).await;
            assert!(res.ok, "{res:?}");
        });

        let out = live_loop_with_clock_shared(&sim, "Smith", k, &p, Some(20), &fixed_clock, &account).await;
        assert_eq!(out.end, crate::supervisor::RunEnd::Paused);
        // Completou exatamente o 1º passo em curso e parou no limite do tick seguinte.
        assert_eq!(sim.calls_of("Smith").len(), 1, "{:?}", sim.calls_of("Smith"));
        // Quadro liberado: o claim voltou a Open e o pedido próprio saiu.
        let (claimed, own) = account.with(|a| (a.requests.get(claimed_id).cloned(), a.requests.get(own_id).cloned())).await;
        assert!(claimed.as_ref().is_some_and(|r| r.is_open()), "claim voltou a Open: {claimed:?}");
        assert!(own.is_none(), "pedido próprio removido: {own:?}");
        let pin = account.with(|a| a.control_mut().pin_of("Smith").map(|(c, i)| (c.to_string(), i))).await;
        assert_eq!(pin, Some(("ach".to_string(), 0)), "pausar não derruba o pin");
        let logs = crate::logging::capture::lines();
        assert!(logs.iter().any(|l| l.contains("pausado")), "{logs:?}");
    }

    fn set_pinned_goal(
        a: &mut crate::brain::account::AccountState,
        who: &str,
        goal: crate::planner::rank::Goal,
        remaining: i32,
        seconds: f64,
    ) {
        use crate::planner::cost::Estimate;
        use crate::planner::rank::{Choice, Decision, Ranked, RankedObjective};
        let ranked = Ranked {
            code: goal.achievement.clone(),
            points: 5,
            value: 5.0,
            seconds,
            points_per_hour: 10.0,
            priced_points_per_hour: 10.0,
            objectives: vec![RankedObjective {
                index: goal.objective,
                estimate: Estimate::Work {
                    seconds,
                    executors: vec![who.to_string()],
                    kind: goal.kind.clone(),
                },
                remaining,
                total: remaining,
            }],
            blocked: None,
        };
        a.ranked = std::sync::Arc::new(vec![ranked]);
        a.goals.insert(who.to_string(), goal);
        a.choices.insert(who.to_string(), Choice {
            value: 10.0,
            runner_up: None,
            decision: Decision::Pinned,
            sharers: 1,
        });
    }

    #[tokio::test(start_paused = true)]
    async fn pinned_stuck_goal_never_skips_sets_telemetry_and_clears_on_progress() {
        use crate::planner::cost::WorkKind;
        use crate::planner::rank::Goal;
        use crate::telemetry::Telemetry;

        crate::logging::capture::start();
        // Meta fixada: Kill "dragon" (monstro inexistente/invencível → goal_stuck == true).
        let k = board_world();
        let mut ch = board_char("Hero", "iron_sword", 60, 1, 1);
        ch.account = String::new(); // sem refresh de conquistas: controlamos a meta no teste
        let sim = crate::client::SimClient::new(k, vec![ch], vec![]);
        let t = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        let p = prof();

        let stuck_goal = Goal {
            achievement: "slay_dragon".into(),
            objective: 0,
            kind: WorkKind::Kill { monster: "dragon".into() },
            prerequisite: None,
            value: 10.0,
            since: 0,
        };
        account.with(|a| set_pinned_goal(a, "Hero", stuck_goal.clone(), 100, 600.0)).await;

        // Roda 5 ticks (> ACH_STUCK_TICKS = 3): não pode pular, marca stuck e loga só 1 vez.
        let out = live_loop_with_clock_shared(&sim, "Hero", k, &p, Some(5), &fixed_clock, &account).await;
        assert_eq!(out.end, crate::supervisor::RunEnd::Finished);
        let now_tick = account.with(|a| a.account_tick()).await;
        assert!(
            !account.with(|a| a.goal_skipped("Hero", &stuck_goal, now_tick)).await,
            "meta fixada travada nunca pode chamar skip_goal"
        );
        let stuck_val = t.snapshot().unwrap().characters[0].stuck.clone();
        assert!(stuck_val.is_some(), "CharacterView.stuck deve ser Some(...)");
        let logs = crate::logging::capture::lines();
        assert_eq!(
            logs.iter().filter(|l| l.contains("meta fixada") && l.contains("travada")).count(),
            1,
            "deve logar 1 vez quando o motivo muda: {logs:?}"
        );

        // Dentro de UMA execução: travada por 4 ticks, depois trocada por meta executável → limpa stuck.
        let runnable_goal = Goal {
            achievement: "slay_chicken".into(),
            objective: 0,
            kind: WorkKind::Kill { monster: "chicken".into() },
            prerequisite: None,
            value: 10.0,
            since: 0,
        };
        let sim2 = crate::client::SimClient::new(k, vec![{
            let mut c = board_char("Hero", "iron_sword", 60, 1, 1);
            c.account = String::new();
            c
        }], vec![]);
        let t2 = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        let account2 = crate::brain::account::AccountHandle::with_telemetry(t2.clone());
        account2.with(|a| set_pinned_goal(a, "Hero", stuck_goal.clone(), 100, 600.0)).await;

        let acc_flip = account2.clone();
        let t_check = t2.clone();
        let saw_stuck = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_stuck_c = saw_stuck.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
            if t_check.snapshot().unwrap().characters[0].stuck.is_some() {
                saw_stuck_c.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            acc_flip.with(|a| set_pinned_goal(a, "Hero", runnable_goal, 100, 600.0)).await;
        });

        let out2 = live_loop_with_clock_shared(&sim2, "Hero", k, &p, Some(10), &fixed_clock, &account2).await;
        assert_eq!(out2.end, crate::supervisor::RunEnd::Finished);
        assert!(saw_stuck.load(std::sync::atomic::Ordering::SeqCst), "ficou stuck durante os ticks travados");
        assert_eq!(
            t2.snapshot().unwrap().characters[0].stuck,
            None,
            "limpa stuck assim que a meta muda / progride"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn pinned_goal_api_refusal_never_skips_sets_stuck_and_clears_on_achieve_success() {
        use crate::planner::cost::WorkKind;
        use crate::planner::rank::Goal;
        use crate::telemetry::Telemetry;

        let k = world(); // copper_rocks (2,0), nível 1
        let mut ch = character_full_hp(2, 0);
        ch.name = "Hero".into();
        ch.account = String::new();
        ch.mining_level = 1;
        let ch_after = ch.clone();
        let mock = MockGameClient::new(ch);
        mock.set_action_delay(std::time::Duration::from_secs(1));
        // 1º gather recusado (493 skill/regra → is_gear_refusal == true), 2º gather OK.
        mock.push_gather(Err(GameError::SkillLevelTooLow { message: "skill too low".into() }));
        mock.push_gather(Ok(crate::models::GatherData { character: ch_after, ..gather_ok() }));

        let t = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        let goal = Goal {
            achievement: "mine_copper".into(),
            objective: 0,
            kind: WorkKind::Gather { resource: "copper_rocks".into(), item: "copper_ore".into() },
            prerequisite: None,
            value: 5.0,
            since: 0,
        };
        account.with(|a| set_pinned_goal(a, "Hero", goal.clone(), 100, 600.0)).await;

        let t_obs = t.clone();
        let saw_stuck = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_stuck_c = saw_stuck.clone();
        tokio::spawn(async move {
            // Logo após a 1ª recusa (durante o NOOP_TICK_SECS = 5s): stuck deve estar preenchido.
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if t_obs.snapshot().unwrap().characters[0].stuck.is_some() {
                saw_stuck_c.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });

        let out = live_loop_with_clock_shared(&mock, "Hero", &k, &prof(), Some(1), &fixed_clock, &account).await;
        assert_eq!(out.end, crate::supervisor::RunEnd::Finished);
        let now_tick = account.with(|a| a.account_tick()).await;
        assert!(!account.with(|a| a.goal_skipped("Hero", &goal, now_tick)).await, "recusa em meta fixada não chama skip_goal");
        assert!(saw_stuck.load(std::sync::atomic::Ordering::SeqCst), "stuck foi publicado após a recusa");
        assert_eq!(t.snapshot().unwrap().characters[0].stuck, None, "sucesso do passo Achieve limpa stuck");
    }

    #[test]
    fn pinned_refusal_backoff_doubles_from_the_noop_tick_up_to_ten_minutes() {
        let s = |n| pinned_refusal_backoff(n).as_secs();
        assert_eq!((s(0), s(1), s(2), s(3)), (5, 10, 20, 40));
        assert_eq!(s(7), 600, "5 × 2^7 = 640 → teto de 10 min");
        assert_eq!(s(u32::MAX), 600, "sem overflow");
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_pinned_refusals_back_off_exponentially_keep_the_pin_and_reset_on_success() {
        use crate::planner::cost::WorkKind;
        use crate::planner::rank::Goal;
        use crate::telemetry::Telemetry;

        let k = world();
        let mut ch = character_full_hp(2, 0);
        ch.name = "Hero".into();
        ch.account = String::new();
        ch.mining_level = 1;
        let ch_after = ch.clone();
        let mock = MockGameClient::new(ch);
        // 3 recusas seguidas da API e depois sucesso.
        for _ in 0..3 {
            mock.push_gather(Err(GameError::SkillLevelTooLow { message: "skill too low".into() }));
        }
        mock.push_gather(Ok(crate::models::GatherData { character: ch_after, ..gather_ok() }));
        let t = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        let goal = Goal {
            achievement: "mine_copper".into(), objective: 0,
            kind: WorkKind::Gather { resource: "copper_rocks".into(), item: "copper_ore".into() },
            prerequisite: None, value: 5.0, since: 0,
        };
        account.with(|a| set_pinned_goal(a, "Hero", goal.clone(), 100, 600.0)).await;

        // Durante a 3ª espera (20 s, começa em ~15 s) o pin segue com o motivo de travamento.
        let t_obs = t.clone();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let seen_c = seen.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(25)).await;
            *seen_c.lock().unwrap() = t_obs.snapshot().unwrap().characters[0].stuck.clone();
        });
        let started = tokio::time::Instant::now();
        let out = live_loop_with_clock_shared(&mock, "Hero", &k, &prof(), Some(1), &fixed_clock, &account).await;
        assert_eq!(out.end, crate::supervisor::RunEnd::Finished);
        // Esperas 5 + 10 + 20 s (sem backoff seriam 3 × 5 s).
        assert!(started.elapsed() >= std::time::Duration::from_secs(35), "{:?}", started.elapsed());
        assert!(seen.lock().unwrap().as_deref().is_some_and(|s| s.contains("recusado")), "{:?}", seen.lock().unwrap());
        let now_tick = account.with(|a| a.account_tick()).await;
        assert!(!account.with(|a| a.goal_skipped("Hero", &goal, now_tick)).await, "pin mantido, sem skip");
        assert_eq!(t.snapshot().unwrap().characters[0].stuck, None, "sucesso limpa");
    }

    // Cenário do backoff com uma "mexida" aos 17 s (durante a 3ª espera, de 20 s, que começa em
    // ~15 s): 4 recusas e depois sucesso. Devolve o tempo virtual até o loop terminar.
    async fn backoff_with_poke_at_17s(change_control: bool) -> std::time::Duration {
        use crate::planner::cost::WorkKind;
        use crate::planner::rank::Goal;
        use crate::telemetry::Telemetry;

        let k = world();
        let mut ch = character_full_hp(2, 0);
        ch.name = "Hero".into();
        ch.account = String::new();
        ch.mining_level = 1;
        let ch_after = ch.clone();
        let mock = MockGameClient::new(ch);
        for _ in 0..4 {
            mock.push_gather(Err(GameError::SkillLevelTooLow { message: "skill too low".into() }));
        }
        mock.push_gather(Ok(crate::models::GatherData { character: ch_after, ..gather_ok() }));
        let t = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t);
        let goal = Goal {
            achievement: "mine_copper".into(), objective: 0,
            kind: WorkKind::Gather { resource: "copper_rocks".into(), item: "copper_ore".into() },
            prerequisite: None, value: 5.0, since: 0,
        };
        account.with(|a| set_pinned_goal(a, "Hero", goal.clone(), 100, 600.0)).await;
        let acc = account.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(17)).await;
            // Mudança de controle do personagem (re-pin) ou só um replanejamento / outro personagem.
            acc.with(|a| if change_control { a.bump_control("Hero") }).await;
            acc.notify_control();
        });
        let started = tokio::time::Instant::now();
        let out = live_loop_with_clock_shared(&mock, "Hero", &k, &prof(), Some(1), &fixed_clock, &account).await;
        assert_eq!(out.end, crate::supervisor::RunEnd::Finished);
        started.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn control_change_wakes_the_pinned_refusal_backoff_and_resets_the_counter() {
        // Acorda aos 17 s e a 4ª recusa espera de novo só 5 s (contador zerado): ~22 s, não 17 + 3 + 40.
        let elapsed = backoff_with_poke_at_17s(true).await;
        assert!(elapsed < std::time::Duration::from_secs(30), "{elapsed:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn notify_without_control_change_does_not_cut_the_backoff() {
        // Replanejamento que mantém o mesmo pin (ou mudança de OUTRO personagem): 5 + 10 + 20 + 40.
        let elapsed = backoff_with_poke_at_17s(false).await;
        assert!(elapsed >= std::time::Duration::from_secs(75), "{elapsed:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn pinned_goal_budget_exhausted_never_skips_and_sets_stuck() {
        use crate::planner::cost::WorkKind;
        use crate::planner::rank::Goal;
        use crate::telemetry::Telemetry;

        let k = world(); // copper_rocks (2,0), nível 1
        let mut ch = character_full_hp(2, 0);
        ch.name = "Hero".into();
        ch.account = String::new();
        ch.mining_level = 1;
        ch.inventory_max_items = 200;
        let ch_after = ch.clone();
        let mock = MockGameClient::new(ch);
        // Orçamento mínimo de conquista = GEAR_BUDGET_MIN_ACTIONS (40); na 41ª ação sem progresso
        // medido (remaining não cai porque account == ""), BudgetVerdict::Exhausted dispara.
        let budget_limit = crate::brain::budget::GEAR_BUDGET_MIN_ACTIONS as usize;
        for _ in 0..budget_limit + 6 {
            mock.push_gather(Ok(crate::models::GatherData { character: ch_after.clone(), ..gather_ok() }));
        }

        let t = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());
        let goal = Goal {
            achievement: "mine_copper".into(),
            objective: 0,
            kind: WorkKind::Gather { resource: "copper_rocks".into(), item: "copper_ore".into() },
            prerequisite: None,
            value: 5.0,
            since: 0,
        };
        // seconds = 150.0 → ach_budget_for = 40 (GEAR_BUDGET_MIN_ACTIONS).
        account.with(|a| set_pinned_goal(a, "Hero", goal.clone(), 100, 150.0)).await;

        let out = live_loop_with_clock_shared(&mock, "Hero", &k, &prof(), Some(budget_limit + 6), &fixed_clock, &account).await;
        assert_eq!(out.end, crate::supervisor::RunEnd::Finished);
        let now_tick = account.with(|a| a.account_tick()).await;
        assert!(
            !account.with(|a| a.goal_skipped("Hero", &goal, now_tick)).await,
            "orçamento esgotado em meta fixada não chama skip_goal"
        );
        let stuck = t.snapshot().unwrap().characters[0].stuck.clone();
        assert!(
            stuck.as_deref().is_some_and(|s| s.contains("orçamento")),
            "stuck de orçamento persiste após passos sem progresso medido: {stuck:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn new_run_clears_stuck_left_by_previous_run() {
        use crate::telemetry::Telemetry;

        let k = world();
        let mut ch = character_full_hp(2, 0);
        ch.name = "Hero".into();
        ch.account = String::new();
        let mock = MockGameClient::new(ch);
        let t = Telemetry::enabled(&[("Hero".into(), "generalist".into())]);
        // Marca deixada pela execução anterior (encerrada por circuit-breaker/idle).
        t.character_stuck("Hero", Some("erro: antigo".into()));
        let account = crate::brain::account::AccountHandle::with_telemetry(t.clone());

        live_loop_with_clock_shared(&mock, "Hero", &k, &prof(), Some(0), &fixed_clock, &account).await;
        assert_eq!(t.snapshot().unwrap().characters[0].stuck, None);
    }
}
