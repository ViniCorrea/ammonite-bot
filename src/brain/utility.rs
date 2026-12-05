use crate::brain::step::Step;
use crate::brain::training::{best_training, best_training_hunting, TrainAction, TrainPlan};
use crate::brain::profile::CharacterProfile;
use crate::brain::food;
use crate::brain::profile::Role;
use crate::brain::loadout::{best_gear_goal, best_loadout, hunt_table, plan_swap, potential_target_excluding, GearCtx, GearGoal, GearPool, LoadoutPlan, PotentialTarget};
use crate::gear::{GearStats, Loadout, Slot};
use crate::models::{ActiveTask, CombatStats, InventorySlot, ItemStack, Skills, TaskKind, TASKS_COIN};
use crate::world::knowledge::Knowledge;
use crate::world::models::CraftInfo;
use crate::world::market::{may_spend, BuyOffer, Market, OfferSource, SellRoute, DAILY_SPEND_CAP, GOLD_RESERVE};
use crate::world::models::GeOrder;
use crate::brain::selling::{ingredient_codes, surplus_to_sell, SellPlan};
use crate::world::resolver::{resolve_batched, resolve_batched_hunting, HuntTable, MarketCtx, Need, Owned, MAX_DEPTH};
use crate::world::skills::SkillXp;
use crate::brain::account::{BoardView, Request, RequestId};
use crate::brain::requests::{producer_effort, FULFILL_MAX_EFFORT_ACTIONS};

pub struct WorldState<'a> {
    pub hp: i32,
    pub max_hp: i32,
    pub level: i32,
    pub pos: (i32, i32),
    pub inv_count: u32,
    pub inv_max: u32,
    pub stats: CombatStats, // stats de combate (a L1 os passa ao estimador via best_fightable)
    pub knowledge: &'a Knowledge,
    pub inventory: &'a [InventorySlot],
    pub bank_items: &'a [ItemStack],
    // Banco INTEIRO (cache do live_loop, relido a cada N ticks e após depósito/saque): estoque
    // que a meta de gear e o resolvedor descontam da cadeia (bank_items só cobre o CRAFT_TARGET).
    pub bank_all: &'a [ItemStack],
    pub task: Option<ActiveTask<'a>>, // task ativa do personagem (None = sem task)
    pub profile: &'a CharacterProfile, // especialidade: quais tipos de task aceitar
    pub loadout: &'a Loadout,          // gear vestido agora (Character::loadout)
    pub gear_pool: &'a GearPool,       // gear possuída e equipável (vestido + inventário + banco)
    pub base: GearStats,               // stats SEM gear (Character::base_stats); base.hp = HP máx sem gear
    // (code, slot) que a API recusou nesta sessão (não repetir). code "" = unequip recusado.
    pub skip_equip: &'a [(String, Slot)],
    pub skills: Skills,                // níveis por skill (viabilidade de tasks de item)
    pub skill_xp: SkillXp,             // XP atual por skill (custo de treino das metas de gear)
    // Itens de gear cuja meta (GearCraft/GearGather) falhou ao vivo: fora de best_gear_goal.
    pub skip_gear: &'a [String],
    // Lutas PERDIDAS (monstro, gear_signature do equipamento vestido na hora): o simulador
    // previu vitória e errou. Excluídas enquanto a assinatura for a mesma; trocar de gear
    // muda a assinatura e o monstro volta a ser elegível automaticamente.
    pub lost_fights: &'a [(String, u64)],
    // Economia (slice 4): snapshot do mercado (None = sem mercado → slice 3 exata), riqueza TOTAL
    // (ouro na mão + ouro do banco; a reserva vale sobre ela) e quanto já foi gasto hoje em compras
    // (brain::economy::SpendLedger; saques do banco não contam).
    pub market: Option<&'a Market>,
    pub gold: i32,
    pub spent_today: i32,
    // Ordens PRÓPRIAS ativas no GE (conta inteira; relidas a cada refresh do mercado), a ordem de
    // venda velha/furada a cancelar neste tick (selling::stale_order, calculada no live_loop, que
    // tem o tick e o first_seen) e os códigos comprados há pouco (nunca revender o que comprou).
    pub own_orders: &'a [GeOrder],
    pub stale_order: Option<&'a str>,
    pub recently_bought: &'a [String],
    // Códigos cuja compra anterior NÃO apareceu no inventário (ex.: foi para pending items):
    // nenhuma nova compra deles até chegar (ou expirar) — ver Economy::buy_blocked.
    pub buy_blocked: &'a [String],
    // Ouro NA MÃO (character.gold). `gold` acima é a riqueza TOTAL (mão + banco): a reserva e o
    // may_spend valem sobre o total; a mão só decide se é preciso sacar antes de comprar.
    pub hand_gold: i32,
    // Maior preço unitário pago por código nesta sessão: nunca vender abaixo dele.
    pub bought_cost: &'a [(String, i32)],
    // Produtos de treino de papel vistos nesta sessão (rodadas ANTERIORES, outra skill/alvo):
    // lixo para a venda como o produto atual, exceto se o keep (meta/task/insumos) ou o pool os
    // protege. Vazio para Fighter/Generalist.
    pub role_junk: &'a [String],
    // Quadro de pedidos (slice 5, Task 4): a vista DESTE personagem no tick (produtores, meus
    // pedidos, cooldowns, o claim que eu seguro). None (REPL/testes antigos) ou vista vazia (1
    // personagem) = comportamento da slice 4 exato. `bank_all`/`bank_items` já chegam SEM as
    // reservas de outros personagens (o live_loop desconta).
    pub board: Option<&'a BoardView>,
    // Códigos que o banco recusou por estar cheio (462) há pouco (janela do live_loop): o Deposit não
    // tenta de novo esses e não pontua se só eles sobram; a venda volta a valer com a mochila cheia.
    pub bank_full_codes: &'a [String],
    // Meta de conquista deste personagem (slice 6, Task 4): a que o planejador da conta deu, já sem
    // as puladas. None (sem meta, sem dados de conquista, REPL/testes antigos) = L1 das slices 1–5.
    pub achievement: Option<crate::brain::achieve::GoalView<'a>>,
    // Pode cancelar uma task de monstro que este personagem não vence (slice 6)? O live_loop desliga
    // por uma janela depois de cada cancelamento (o mestre pode sortear o mesmo monstro de novo:
    // nunca queima as moedas em laço). Testes antigos: false (= comportamento anterior).
    pub task_cancel_ok: bool,
}

// O objetivo escolhido pela L1. Gather carrega o recurso JÁ resolvido (code+tile).
// `code` é uma String DONA: best_gatherable devolve um clone dono, não há nada com
// vida 'a pra emprestar (um &str aqui daria E0515 — dangling ref pro clone local).
#[derive(Debug, PartialEq, Clone)]
pub enum Candidate {
    Gather { code: String, tile: (i32, i32) },
    Rest,
    Deposit,
    Fight { code: String, tile: (i32, i32) }, // String dona, como Gather
    Craft { code: String, tile: (i32, i32) },
    Withdraw { items: Vec<(String, i32)> },
    // Tasks Master: carregam o mestre JÁ resolvido (tipo + tile), como Gather/Craft.
    AcceptTask { kind: TaskKind, tile: (i32, i32) },
    CompleteTask { kind: TaskKind, tile: (i32, i32) },
    // Aplica o melhor loadout possuído contra `target` (alvo escolhido pelo gear POTENCIAL).
    // Equip/unequip são remotos; só o saque do banco exige ir até ele.
    EquipLoadout { plan: LoadoutPlan, target: String },
    // Tasks de item (spec 2026-11-15-tasks-item): produzir, entregar e cancelar.
    // TaskGather/TaskCraft são Gather/Craft a serviço da task (score próprio).
    TaskGather { code: String, tile: (i32, i32) }, // code = RECURSO a coletar
    TaskCraft { code: String, tile: (i32, i32) },  // code = ITEM a fabricar
    TradeTask { code: String, quantity: i32, tile: (i32, i32) },
    CancelTask { tile: (i32, i32) },
    // AcquireGear: o PRÓXIMO passo da cadeia (qualquer profundidade) da meta de best_gear_goal,
    // dado pelo resolvedor em lote por craft (resolve_batched) a cada tick.
    GearCraft { code: String, tile: (i32, i32) },  // code = ITEM a fabricar (intermediário ou o gear)
    GearGather { code: String, tile: (i32, i32) }, // code = RECURSO do ingrediente que falta
    // Lutar por um material que a meta de gear precisa e só cai de monstro.
    GearHunt { monster: String, item: String, tile: (i32, i32) },
    GearWithdraw { items: Vec<(String, i32)> },    // ingredientes/intermediários da cadeia no banco
    // Treino de skill (só a serviço da meta de gear): a cadeia está bloqueada por `skill`. A
    // `action` é a atividade de best_training, com o tile escolhido do pos REAL.
    Train { skill: String, action: TrainAction },
    // Staging: o saque da cadeia não cabe → ir ao banco e depositar tudo menos `keep` (o próximo
    // craft de cada receita da cadeia). Ver stage_room.
    GearStage { keep: Vec<(String, i32)> },
    // ---- Economia (slice 4) ----
    // Comprar `qty` de `item` pela `offer` (GE ou NPC): o PRÓXIMO passo da meta de gear quando o
    // resolvedor diz que comprar sai mais barato que fabricar (Need::Buy). qty já capada (ver
    // buy_candidate). Ir ao tile da oferta, depois GeBuy/NpcBuy.
    BuyItem { item: String, qty: i32, offer: BuyOffer },
    // Vender um excedente (brain::selling::surplus_to_sell) no tile da rota (NPC ou GE).
    SellSurplus { plan: SellPlan, tile: (i32, i32) },
    // Cancelar uma ordem de venda própria velha/furada (selling::stale_order) no tile do GE.
    CancelStaleOrder { id: String, tile: (i32, i32) },
    // ---- Papéis (slice 5) ----
    // Treino de papel: "subir a minha skill principal" (ver role_train_goal). Meta PRÓPRIA, fora
    // da meta de gear: o passo é a atividade de best_training (coleta/craft, tile do pos REAL), o
    // saque dos insumos do banco ou o staging para caber o saque.
    RoleTrain { skill: String, step: RoleTrainStep },
    // ---- Quadro de pedidos (slice 5, Task 4) ----
    // Produtor atendendo o pedido `request_id` (o claim que ele segura): o próximo passo da cadeia
    // de `item` pelo resolvedor em lote com AS SKILLS DELE e o banco (coletar / fabricar / sacar /
    // staging) e, com o produto na mão, depositá-lo no banco (o live_loop marca Ready).
    FulfillRequest { request_id: RequestId, item: String, qty: i32, step: FulfillStep },
    // ---- Conquistas (slice 6, Task 4) ----
    // Passo a serviço da meta de conquista do personagem (brain::achieve). Score ACHIEVEMENT_SCORE.
    Achieve { step: crate::brain::achieve::AchieveStep },
    // ---- Comida ----
    // Lutador ferido e sem comida: sacar um lote do banco (brain::food::restock). Comer em si não é
    // candidato: é o passo do Rest quando há comida na mochila.
    FoodRestock { items: Vec<(String, i32)> },
}

// Passo do atendimento de um pedido (mesma tradução do gear: GearGather/GearCraft/GearWithdraw/
// GearStage), mais o depósito do PRODUTO.
#[derive(Debug, PartialEq, Clone)]
pub enum FulfillStep {
    Gather { resource: String, tile: (i32, i32) },
    Craft { item: String, tile: (i32, i32) },
    Withdraw(Vec<(String, i32)>),
    Stage(Vec<(String, i32)>),
    Deposit,
}

// Passo do treino de papel. Act = a mesma atividade do Train da slice 3 (Move e Gather/Craft);
// Withdraw/Stage = o saque capado dos insumos e o staging, como GearWithdraw/GearStage.
#[derive(Debug, PartialEq, Clone)]
pub enum RoleTrainStep {
    Act(TrainAction),
    Withdraw(Vec<(String, i32)>),
    Stage(Vec<(String, i32)>),
}

// Meta de treino de papel do tick: a skill principal de MENOR nível (empate → nome), alvo =
// nível atual + ROLE_TRAIN_STEP (reavaliado a cada tick), e o plano de best_training.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleTrainGoal {
    pub skill: String,
    pub target_level: i32,
    pub plan: TrainPlan,
}

impl RoleTrainGoal {
    // Chave no GoalBudget e nos skip-lists de meta (mesmo espaço de nomes dos itens de gear: o
    // prefixo nunca colide com um código de item).
    pub fn key(&self) -> String { role_train_key(&self.skill) }
    // Ações esperadas até o alvo (o "esforço" da meta, base do orçamento).
    pub fn effort(&self) -> f64 { self.plan.actions_to_target }
    // Item fabricado pelo treino (None no treino por coleta): produto LIXO — vendável.
    pub fn product(&self) -> Option<&str> {
        match &self.plan.action { TrainAction::Craft { item, .. } => Some(item.as_str()), TrainAction::Gather { .. } => None }
    }
}

pub fn role_train_key(skill: &str) -> String { format!("role-train:{skill}") }

impl Candidate {
    // Rest (5) > Deposit (4) > Craft/Withdraw (3) > Fight (2) > Gather (1).
    fn tiebreak_priority(&self) -> u8 {
        match self {
            Candidate::Rest => 5,
            Candidate::FoodRestock { .. } => 3,
            Candidate::Deposit => 4,
            Candidate::CompleteTask { .. } => 4,
            Candidate::EquipLoadout { .. } => 4,
            Candidate::TradeTask { .. } => 4,
            Candidate::CancelTask { .. } => 4,
            Candidate::TaskCraft { .. } => 3,
            Candidate::TaskGather { .. } => 1,
            Candidate::AcceptTask { .. } => 4,
            Candidate::Craft { .. } => 3,
            Candidate::Withdraw { .. } => 3,
            Candidate::Fight { .. } => 2,
            Candidate::Gather { .. } => 1,
            Candidate::GearCraft { .. } => 3,
            Candidate::GearGather { .. } => 1,
            Candidate::GearHunt { .. } => 2,
            Candidate::GearWithdraw { .. } => 3,
            Candidate::Train { .. } => 1,
            Candidate::GearStage { .. } => 4,
            Candidate::BuyItem { .. } => 3,
            Candidate::SellSurplus { .. } => 2,
            Candidate::CancelStaleOrder { .. } => 2,
            Candidate::RoleTrain { .. } => 1,
            Candidate::FulfillRequest { .. } => 1,
            Candidate::Achieve { step } => step.tiebreak(),
        }
    }
}

pub const GATHER_SCORE: f64 = 0.5;
pub const REST_HP: f64 = 0.35;
// Buscar comida: acima da meta de conquista (mesmo fixada, 0.62) e da preempção de gear, abaixo do
// EquipLoadout (0.65): a viagem é rara (um lote dura muitas lutas) e economiza ~70 s por descanso.
pub const FOOD_RESTOCK_SCORE: f64 = 0.63;
pub const DEPOSIT_FULL: f64 = 0.80;
pub const FIGHT_SCORE: f64 = 0.5;      // baseline, análogo a GATHER_SCORE (knob de tuning)
// Gate de segurança: nunca INICIAMOS luta abaixo desta fração de HP. Acima da margem
// do estimador (que já usa HP atual), é uma folga extra. Knob — histerese é follow-up.
pub const FIGHT_HP_FLOOR: f64 = 0.5;
// "Descansar para poder lutar": se há luta vencível a HP cheio mas o gate de HP a bloqueia
// agora, Rest vale isto — acima de Fight/Gather (0.5), abaixo de Craft/Withdraw (0.6) e de
// um Deposit urgente. Sem isso o bot coletava com 35–50% de HP até regenerar sozinho.
pub const REST_TO_FIGHT_SCORE: f64 = 0.55;
// Alvo de craft hardcoded desta fatia — sem seleção dinâmica de alvo (adiado).
pub const CRAFT_TARGET: &str = "copper_dagger";
pub const CRAFT_SCORE: f64 = 0.6;
pub const WITHDRAW_SCORE: f64 = 0.6;
// Tasks (spec 2026-11-15): entregar > aceitar > lutar-pela-task > luta/coleta comuns.
// Rest urgente e Deposit com inventário cheio continuam vencendo (scores até 1.0).
pub const COMPLETE_TASK_SCORE: f64 = 0.7;
// Equipar loadout melhor: barato (3s/item) e melhora todo o combate seguinte → acima de
// Craft/Accept e de Fight (equipa ANTES de lutar). Rest urgente/Deposit cheio/tasks vencem.
pub const EQUIP_LOADOUT_SCORE: f64 = 0.65;
// Teto de ocupação do inventário DEPOIS de um saque de gear. Abaixo de DEPOSIT_FULL (0.80)
// com folga: o Deposit (que esvazia TUDO, inclusive a gear sacada) não pode vencer o
// EquipLoadout no tick seguinte — senão saque → depósito → saque em livelock.
pub const GEAR_WITHDRAW_MAX_FULL: f64 = 0.75;
// Tasks de item: entregar > craftar > cancelar... Altos de propósito: fechar a task antes de um
// Deposit. O deposit_step poupa os materiais da task (G2), mas na última camada (só os poupados
// já passam de DEPOSIT_FULL) ainda deposita tudo. Rest crítico (até 1.0) ainda vence.
pub const TRADE_TASK_SCORE: f64 = 0.9;
pub const TASK_CRAFT_SCORE: f64 = 0.85;
pub const CANCEL_TASK_SCORE: f64 = 0.8;
pub const TASK_GATHER_SCORE: f64 = 0.58;
// Entrega parcial quando o inventário passa desta fração (libera espaço).
pub const TRADE_FULLNESS: f64 = 0.5;
pub const ACCEPT_TASK_SCORE: f64 = 0.6;
pub const TASK_FIGHT_SCORE: f64 = 0.58;
// AcquireGear. Dois regimes, decididos pela razão ganho/esforço da meta do tick:
//  - PREEMPÇÃO (ganho / max(esforço, 1) ≥ GEAR_PREEMPT_RATIO, ex.: destravar um monstro por
//    ≤ 200 ações): o candidato de gear vale GEAR_PREEMPT_SCORE (+ desvio fixo por tipo), ACIMA da
//    luta da task (0.58). Substitui a regra da slice 2 "gear fica abaixo de task fights": com ela
//    o gear nunca rodava enquanto houvesse task vencível (copper_helmet ficou em 0.156 ao vivo).
//  - ESCALADO (resto, ex.: margem pequena por muitas ações): base × min(1, gain), abaixo da task.
// Ordem final (maior → menor):
//   TradeTask 0.9 > TaskCraft 0.85 > CancelTask 0.8 > CompleteTask 0.7 > EquipLoadout 0.65
//   > Accept 0.6 (0.599… pela ordem do perfil) / Craft/Withdraw 0.6
//   > [preempção] GearWithdraw/GearStage 0.5902 > GearCraft 0.5900 > GearGather 0.5898 > Train 0.5895
//   > FulfillRequest de um Fighter 0.586 (review final, I4; ver FULFILL_FIGHTER_SCORE)
//   > Achieve 0.585 (meta de conquista, slice 6: brain::achieve::ACHIEVEMENT_SCORE)
//   > TaskFight/TaskGather 0.58 > RestToFight 0.55
//   > [escalado] GearWithdraw 0.545 > GearCraft 0.54 > GearGather 0.53 > Train 0.52 > Fight/Gather 0.5
//   > SellSurplus 0.45 > CancelStaleOrder 0.44.
// SellSurplus sobe para 0.51 (entre Train 0.52 e Fight/Gather 0.5) com mochila ≥ 60% ou venda de
// valor cotado ≥ 100 ouro; abaixo disso fica na faxina (0.45).
// Papéis (slice 5): faixa PRÓPRIA entre Fight/Gather 0.5 e SellSurplus ativo 0.51:
//   SellSurplus ativo 0.51 > RoleTrain 0.508 > RoleGather 0.505 > Fight/Gather 0.5.
// RoleGather = Candidate::Gather de um recurso cuja skill é principal do papel (Miner → mining,
// Woodcutter → woodcutting); RoleTrain = "subir a minha skill principal" (role_train_goal). Ficam
// abaixo de tudo que precisa de prioridade: venda ativa (senão a mochila entope), Train/gear (as
// duas faixas), RestToFight, tasks, Craft/Withdraw, EquipLoadout e as rampas urgentes de
// Rest/Deposit. Fighter e Generalist não têm skills principais: zero viés (= slice 4).
// Economia (slice 4): BuyItem é um passo da meta de gear (serve Need::Buy) e herda o regime dela:
// 0.5901 na preempção (entre GearWithdraw 0.5902 e GearCraft 0.5900 — comprar fecha o passo sem
// coletar) e GEAR_BUY_SCORE 0.542 no escalado (entre 0.545 e 0.54). Como só existe UM candidato de
// gear por tick, a posição interna é só determinismo. Venda e cancelamento são FAXINA: abaixo de
// Fight/Gather (rodam quando nada melhor existe), e somem com HP urgente ou mochila ≥ DEPOSIT_FULL
// (aí o Deposit cuida do espaço). Nenhum candidato de economia passa de Rest urgente, Deposit cheio,
// EquipLoadout (0.65) ou das tasks (≥ 0.58 / 0.6+).
// Rest urgente e Deposit cheio (rampas até 1.0) continuam vencendo os dois regimes. Os desvios da
// preempção ficam estritamente entre 0.58 e 0.599 (o menor Accept) e repetem a ordem do regime
// escalado: com os itens na mão, sacar/fabricar fecha o ciclo antes de coletar; Train é o passo
// mais longo e mais incerto. Só UM candidato de gear existe por tick, então a ordem interna só
// é determinismo; o que importa é a posição do bloco contra os outros.
// Anti-starvation: a meta some quando o item é obtido (possuído) ou vai ao skip-list (passo
// falhou ao vivo, ou o orçamento de ações da meta estourou — brain::budget) — o candidato de gear
// deixa de existir e a luta da task volta no tick seguinte.
pub const GEAR_PREEMPT_SCORE: f64 = 0.59;
// Ganho por ação esperada a partir do qual a meta preempta: 1 destravamento em ≤ 200 ações.
// Toda meta de destravar (ganho ≥ 1, esforço ≤ GEAR_MAX_EFFORT_ACTIONS 150) se qualifica.
pub const GEAR_PREEMPT_RATIO: f64 = 1.0 / 200.0;
const PREEMPT_WITHDRAW: f64 = GEAR_PREEMPT_SCORE + 0.0002;
const PREEMPT_BUY: f64 = GEAR_PREEMPT_SCORE + 0.0001;
const PREEMPT_CRAFT: f64 = GEAR_PREEMPT_SCORE;
const PREEMPT_GATHER: f64 = GEAR_PREEMPT_SCORE - 0.0002;
const PREEMPT_TRAIN: f64 = GEAR_PREEMPT_SCORE - 0.0005;
pub const GEAR_WITHDRAW_SCORE: f64 = 0.545;
pub const GEAR_CRAFT_SCORE: f64 = 0.54;
pub const GEAR_GATHER_SCORE: f64 = 0.53;
pub const TRAIN_SCORE: f64 = 0.52;
pub const GEAR_BUY_SCORE: f64 = 0.542;
pub const SELL_SCORE: f64 = 0.45;
// Venda ATIVA (fix da review): com a mochila ≥ SELL_ACTIVE_FULL ou uma venda de valor cotado ≥
// SELL_VALUE_URGENT, vender passa um pouco à frente de Fight/Gather (0.5) — senão nunca rodaria
// (há quase sempre uma coleta/luta). Fica abaixo de Train 0.52, de todo o gear, de RestToFight,
// das tasks, de EquipLoadout e das rampas urgentes.
pub const SELL_SCORE_ACTIVE: f64 = 0.51;
pub const SELL_ACTIVE_FULL: f64 = 0.60;
pub const SELL_VALUE_URGENT: i32 = 100;
pub const CANCEL_ORDER_SCORE: f64 = 0.44;
// Venda que rende menos que isto (ouro cotado total) não vale a viagem até o NPC/GE.
pub const SELL_MIN_VALUE: i32 = 20;
// Papéis (slice 5): ver a ordem de scores acima.
pub const ROLE_GATHER_SCORE: f64 = 0.505;
pub const ROLE_TRAIN_SCORE: f64 = 0.508;
// Níveis acima do atual que o treino de papel persegue (alvo reavaliado a cada tick).
// +1: o alvo próximo mantém o custo pequeno (um nível de cada vez) e é reavaliado a cada tick; o
// orçamento renova a cada alvo alcançado (repl::track_role_train).
pub const ROLE_TRAIN_STEP: i32 = 1;
// Teto de esforço (ações esperadas até o alvo) do treino de papel. Maior que o de gear (150):
// o treino de papel mora na faixa ociosa 0.505–0.508, então um teto maior só ocupa tempo que
// seria de luta/coleta comum. O orçamento da meta é capado à parte (budget::ROLE_BUDGET_MAX_ACTIONS).
pub const ROLE_MAX_EFFORT_ACTIONS: f64 = 500.0;
// Quadro de pedidos (slice 5, Task 4): atender o pedido de OUTRO personagem fica logo ACIMA dos
// scores de papel (o produtor prefere produzir o que alguém precisa a treinar/coletar à toa) e
// ABAIXO da venda ativa (0.51), do gear, das tasks e das rampas urgentes:
//   SellSurplus ativo 0.51 > FulfillRequest 0.509 > RoleTrain 0.508 > RoleGather 0.505 > Fight/Gather 0.5.
// Exceção (review final, I4): pedido de um solicitante FIGHTER vale FULFILL_FIGHTER_SCORE 0.586 —
// logo ACIMA do passo de conquista (0.585) e ainda ABAIXO da preempção de gear (Train 0.5895). Sem
// isso o quadro ficava desligado na prática: todo produtor com meta de conquista a 0.585 nunca
// fabricava o gear que o lutador pediu (e gear de lutador destrava luta/XP para a conta).
pub const FULFILL_SCORE: f64 = 0.509;
pub const FULFILL_FIGHTER_SCORE: f64 = 0.586;
// Conquistas (slice 6, Task 4; Stage 3 pin forte): todo passo da meta de conquista vale
// ACHIEVEMENT_SCORE = 0.585 (ou PINNED_ACHIEVEMENT_SCORE = 0.62 quando fixado pelo operador).
// Auto (0.585): ACIMA de TaskFight/TaskGather 0.58, RestToFight 0.55, Train/gear escalado, venda
// ativa e da faixa de papéis/pedidos (0.505–0.51) e ABAIXO de FulfillRequest de Fighter (0.586),
// preempção de gear (Train 0.5895 … GearWithdraw 0.5902), AcceptTask (≥ 0.598), Craft/Withdraw
// legados (0.6), EquipLoadout (0.65), tasks de item e rampas urgentes de Rest/Deposit.
// Pin forte (0.62): ACIMA de AcceptTask (≤ 0.60), preempção de gear (≤ 0.5902) e FulfillRequest
// (≤ 0.586), ainda ABAIXO de EquipLoadout (0.65), entrega/conclusão de tasks (0.70–0.90) e
// Rest/Deposit urgentes (> 0.62).
pub use crate::brain::achieve::{ACHIEVEMENT_SCORE, PINNED_ACHIEVEMENT_SCORE};

pub fn ramp_below(x: f64, t: f64) -> f64 {
    0.5 + 0.5 * ((t - x) / t).clamp(-1.0, 1.0)
}

pub fn ramp_above(x: f64, t: f64) -> f64 {
    0.5 + 0.5 * ((x - t) / (1.0 - t)).clamp(-1.0, 1.0)
}

pub fn hp_frac(s: &WorldState) -> f64 {
    if s.max_hp <= 0 { 1.0 } else { s.hp as f64 / s.max_hp as f64 }
}

pub fn fullness(s: &WorldState) -> f64 {
    if s.inv_max == 0 { 0.0 } else { s.inv_count as f64 / s.inv_max as f64 }
}

// Pura: quanto falta de cada material da receita, dado o inventário atual.
// Só entram materiais com deficit > 0 (o que já basta não aparece na lista).
pub fn recipe_deficit(recipe: &CraftInfo, inventory: &[InventorySlot]) -> Vec<(String, i32)> {
    recipe.items.iter()
        .filter_map(|req| {
            let have = inventory.iter().find(|s| s.code == req.code).map_or(0, |s| s.quantity);
            let missing = req.quantity - have;
            (missing > 0).then(|| (req.code.clone(), missing))
        })
        .collect()
}

// Gera o pool de candidatos deste tick como um Iterator (sem alocar um Vec).
// Rest sempre; Deposit só se há banco; Gather só se há recurso coletável.
// Ordem Rest → Deposit → Gather: o desempate do decide depende dela.
// PERF: cada Candidate::Gather e Candidate::Fight move a String que best_gatherable/
// best_fightable já clonou — até 2 allocs pequenas por tick. Caminho I/O-bound pelo
// cooldown (project_cpu_budget_cooldown), então é irrelevante; um &str evitaria as
// allocs mas exigiria emprestar o code do Knowledge (mudança de assinatura, adiada).
// Helper de distância (mesma lógica de nearest_bank/best_gatherable em knowledge.rs).
pub(crate) fn nearest_tile(tiles: &[(i32, i32)], pos: (i32, i32)) -> Option<(i32, i32)> {
    tiles.iter().copied()
        .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64)
}

// Fight viável a HP cheio, mas bloqueado pelo estado atual (piso de HP ou margem do estimador).
// PERF: roda best_fightable 2x por tick; custo desprezível frente ao cooldown (ver ADR-0004).
// `hunting` = monstro que a meta de gear (ou a de conquista) está caçando neste tick.
fn fight_blocked_by_hp(s: &WorldState, hunting: Option<&str>) -> bool {
    let full = CombatStats { hp: s.max_hp, ..s.stats };
    let task_monster = active_task_monster(s);
    let viable_when_full = s.knowledge.fight_target_excluding(&full, task_monster, s.pos, &lost_with_current_gear(s)).is_some();
    let viable_now = hp_frac(s) >= FIGHT_HP_FLOOR
        && s.knowledge.fight_target_excluding(&s.stats, task_monster, s.pos, &lost_with_current_gear(s)).is_some();
    if viable_when_full && !viable_now && s.hp < s.max_hp { return true; }
    // Meta de conquista de luta (slice 6): o monstro DELA vence a HP cheio mas não agora (ainda que
    // um mais fraco seja seguro já) → descansar, em vez de gastar o tick num monstro qualquer.
    let Some(m) = crate::brain::achieve::goal_monster(s).or(hunting) else { return false };
    let banned = lost_with_current_gear(s);
    let goal_full = s.knowledge.fight_target_excluding(&full, Some(m), s.pos, &banned).is_some_and(|(c, _)| c == m);
    let goal_now = hp_frac(s) >= FIGHT_HP_FLOOR
        && s.knowledge.fight_target_excluding(&s.stats, Some(m), s.pos, &banned).is_some_and(|(c, _)| c == m);
    goal_full && !goal_now && s.hp < s.max_hp
}

// Alvo potencial deste tick, já sem os monstros perdidos (ver potential_target_excluding).
// Meta de conquista de luta (slice 6): o alvo potencial prefere o monstro DELA (o EquipLoadout veste
// o gear que a vence); sem meta, o da task ativa (comportamento anterior).
pub(crate) fn potential(s: &WorldState) -> Option<PotentialTarget> {
    potential_target_excluding(s.knowledge, &s.base, s.loadout, s.gear_pool, crate::brain::achieve::preferred_monster(s), s.pos, s.lost_fights)
}

// Predicado "perdi para este monstro com o equipamento VESTIDO agora".
// PERF: recalcula a assinatura por chamada (FNV de ~16 strings curtas); desprezível.
pub(crate) fn lost_with_current_gear<'a>(s: &'a WorldState) -> impl Fn(&str) -> bool + 'a {
    let sig = crate::gear::gear_signature(s.loadout);
    move |code: &str| s.lost_fights.iter().any(|(c, g)| c == code && *g == sig)
}

// Monstro da task ativa (tipo monsters, ainda não concluída), se houver.
pub(crate) fn active_task_monster<'a>(s: &WorldState<'a>) -> Option<&'a str> {
    s.task.filter(|t| t.kind == Some(TaskKind::Monsters) && !t.is_done()).map(|t| t.code)
}

pub(crate) fn qty_in(inventory: &[InventorySlot], code: &str) -> i32 {
    inventory.iter().filter(|s| s.code == code).map(|s| s.quantity).sum()
}

fn coins(s: &WorldState) -> i32 { qty_in(s.inventory, TASKS_COIN) }

// Task de ITEM ativa e ainda incompleta, se houver.
fn active_item_task<'a>(s: &WorldState<'a>) -> Option<ActiveTask<'a>> {
    s.task.filter(|t| t.kind == Some(TaskKind::Items) && !t.is_done())
}

// Candidatos que cumprem a task de item ativa: entregar / fabricar / coletar, ou cancelar se
// inviável (e só com coin). Reativo e de 1 nível, como o Craft existente; sem L2.
// PERF: algumas buscas O(recursos) por tick; cold path, cooldown domina (ADR-0004).
pub(crate) fn item_task_candidates(s: &WorldState) -> Vec<Candidate> {
    let Some(t) = active_item_task(s) else { return Vec::new() };
    let k = s.knowledge;
    let master = k.task_master_tile(TaskKind::Items, s.pos);
    if !k.item_task_feasible(t.code, &s.skills) {
        return match (coins(s) >= 1, master) {
            (true, Some(tile)) => vec![Candidate::CancelTask { tile }],
            _ => Vec::new(), // sem coin/mestre: não dá para cancelar; a L1 segue com o resto
        };
    }
    let mut out = Vec::new();
    let need = (t.total - t.progress).max(0);
    let have = qty_in(s.inventory, t.code);
    if have > 0 && (have >= need || fullness(s) >= TRADE_FULLNESS) {
        if let Some(tile) = master {
            out.push(Candidate::TradeTask { code: t.code.to_string(), quantity: have.min(need), tile });
        }
    }
    if have < need {
        match k.recipe(t.code) {
            Some(r) => {
                if r.items.iter().all(|i| qty_in(s.inventory, &i.code) >= i.quantity) {
                    if let Some(tile) = nearest_tile(k.workshop_tiles(&r.skill), s.pos) {
                        out.push(Candidate::TaskCraft { code: t.code.to_string(), tile });
                    }
                } else if let Some(missing) = r.items.iter().find(|i| qty_in(s.inventory, &i.code) < i.quantity) {
                    if let Some((code, tile)) = k.raw_source(&missing.code, &s.skills, s.pos) {
                        out.push(Candidate::TaskGather { code, tile });
                    }
                }
            }
            None => {
                if let Some((code, tile)) = k.raw_source(t.code, &s.skills, s.pos) {
                    out.push(Candidate::TaskGather { code, tile });
                }
            }
        }
    }
    out
}

// Task de MONSTRO que este personagem não vence (slice 6, fix do Vangorime ignorando a task de cow):
// nem o melhor loadout do pool passa no gate de vitória segura (valor esperado + Monte Carlo, sem as
// lutas perdidas com o gear proposto). Com 1 tasks_coin e o mestre de monstros conhecido → cancelar
// (CANCEL_TASK_SCORE). Sem moeda: o comportamento anterior (a task fica parada). `task_cancel_ok`
// falso (janela do live_loop depois de um cancelamento) → nada: o mestre pode sortear o mesmo monstro.
// PERF: se o alvo potencial do tick já é o monstro da task, sai de graça; senão 1 potential_target
// (best_loadout por monstro até o 1º vencível) — só com task de monstro ativa e moeda na mão.
pub(crate) fn unbeatable_task_cancel(s: &WorldState, pt: Option<&PotentialTarget>) -> Option<Candidate> {
    if !s.task_cancel_ok || coins(s) < 1 { return None; }
    let m = active_task_monster(s)?;
    let tile = s.knowledge.task_master_tile(TaskKind::Monsters, s.pos)?;
    if pt.is_some_and(|p| p.code == m) { return None; }
    let beatable = potential_target_excluding(s.knowledge, &s.base, s.loadout, s.gear_pool, Some(m), s.pos, s.lost_fights)
        .is_some_and(|p| p.code == m);
    (!beatable).then_some(Candidate::CancelTask { tile })
}

// Pilha vestida num slot (utility tem quantidade; o resto é 1).
fn worn_qty(l: &Loadout, slot: Slot) -> i32 {
    match slot {
        Slot::Utility1 => l.utility1_qty.max(1),
        Slot::Utility2 => l.utility2_qty.max(1),
        _ => 1,
    }
}

// Cabe desvestir `slot` agora? O item volta ao inventário (API exige espaço).
fn unequip_fits(s: &WorldState, slot: Slot) -> bool {
    s.inv_count as i64 + worn_qty(s.loadout, slot) as i64 <= s.inv_max as i64
}

// EquipLoadout: alvo pelo gear potencial → melhor loadout contra ele → plano de troca.
// Sem estado: recalculado do personagem a cada tick, então o progresso (1 passo por tick)
// emerge do próprio loadout vestido. Slots com (code, slot) no skip-list voltam ao atual
// (equip recusado nunca é re-oferecido). Só emite se há um passo executável AGORA.
// PERF: potential_target domina (ver lá); plan_swap/clones de Loadout são ruído.
fn equip_loadout_candidate(s: &WorldState, pt: Option<&PotentialTarget>) -> Option<Candidate> {
    let pt = pt?;
    let mut target = pt.loadout.clone();
    for slot in Slot::ALL {
        let code = target.get(slot);
        if code != s.loadout.get(slot) && s.skip_equip.iter().any(|(c, sl)| c == code && *sl == slot) {
            target.set(slot, s.loadout.get(slot).to_string());
            match slot {
                Slot::Utility1 => target.utility1_qty = s.loadout.utility1_qty,
                Slot::Utility2 => target.utility2_qty = s.loadout.utility2_qty,
                _ => {}
            }
        }
    }
    if target == *s.loadout { return None; }
    let mut plan = plan_swap(s.loadout, &target, s.gear_pool);
    let free = (GEAR_WITHDRAW_MAX_FULL * s.inv_max as f64).floor() as i64 - s.inv_count as i64;
    cap_withdraw(&mut plan, free.clamp(0, i32::MAX as i64) as i32);
    let actionable = if plan.withdraw.is_empty() {
        plan.equip.iter().any(|(sl, code, _)| equip_fits(s, *sl, code))
            || plan.unequip.iter().any(|sl| unequip_fits(s, *sl))
    } else {
        s.knowledge.nearest_bank(s.pos).is_some()
    };
    actionable.then(|| Candidate::EquipLoadout { plan, target: pt.code.clone() })
}

// Limita o TOTAL sacado a `free` unidades (na ordem do plano). O corte sai também dos
// equips do mesmo código (o equip pede só o que de fato estará no inventário); equips que
// ficam com 0 e saques zerados somem do plano. Sem espaço nenhum → plano sem saque.
// PERF: O(saques × equips), ambos ≤ 16; cold path.
fn cap_withdraw(plan: &mut LoadoutPlan, mut free: i32) {
    for (code, q) in plan.withdraw.iter_mut() {
        let keep = (*q).min(free);
        let mut cut = *q - keep;
        free -= keep;
        *q = keep;
        for e in plan.equip.iter_mut().rev().filter(|e| e.1 == *code) {
            let d = cut.min(e.2);
            e.2 -= d;
            cut -= d;
        }
    }
    plan.withdraw.retain(|w| w.1 > 0);
    plan.equip.retain(|e| e.2 > 0);
}

// Cabe vestir `code` em `slot` agora? Calibrado ao vivo (Task 9): com o inventário cheio a
// API devolve 497 ao equip, mesmo numa troca neutra em quantidade. Slot ocupado por OUTRO
// item → o antigo volta ao inventário e precisa de espaço (como unequip_fits); slot vazio
// ou mesma pilha → basta o inventário não estar 100% cheio (conservador: o caso slot-vazio
// com inventário cheio não foi observado isoladamente).
fn equip_fits(s: &WorldState, slot: Slot, code: &str) -> bool {
    let worn = s.loadout.get(slot);
    if !worn.is_empty() && worn != code {
        unequip_fits(s, slot)
    } else {
        s.inv_count < s.inv_max
    }
}

// Um passo por tick: saque do banco primeiro (ir até ele), depois unequips que cabem no
// inventário, depois equips na ordem do plano. Unequip sem espaço é pulado neste tick.
fn equip_loadout_step(plan: &LoadoutPlan, s: &WorldState) -> Step {
    if !plan.withdraw.is_empty() {
        let bank = s.knowledge.nearest_bank(s.pos)
            .expect("next_step(EquipLoadout) com saque sem banco: candidates() não deveria ter emitido");
        return if s.pos == bank { Step::Withdraw { items: plan.withdraw.clone() } } else { Step::Move { x: bank.0, y: bank.1 } };
    }
    if let Some(slot) = plan.unequip.iter().copied().find(|sl| unequip_fits(s, *sl)) {
        return Step::Unequip { slot: slot.api_name().to_string(), quantity: worn_qty(s.loadout, slot) };
    }
    // Equip que não cabe (troca sem espaço para o item antigo) é pulado neste tick.
    let (slot, code, quantity) = plan.equip.iter().find(|(sl, code, _)| equip_fits(s, *sl, code))
        .expect("next_step(EquipLoadout) sem passo executável: candidates() não deveria ter emitido");
    Step::Equip { code: code.clone(), slot: slot.api_name().to_string(), quantity: *quantity }
}

// Objetivo de gear deste tick (ver loadout::best_gear_goal). `pt` = alvo do EquipLoadout.
fn gear_goal(s: &WorldState, pt: Option<&PotentialTarget>, hunts: &HuntTable) -> Option<GearGoal> {
    let goal = gear_goal_with(s, pt, hunts)?;
    if gear_preempts(&goal) {
        return Some(goal);
    }
    // Meta sem preferência não troca o equipamento para caçar (ver TickCache). Se o passo dela é
    // uma caça que o VESTIDO não faz, ela ficaria parada para sempre: escolhe de novo caçando só
    // o que o vestido vence (de vida cheia).
    // PERF: no pior caso um 2º best_gear_goal no tick; só quando a 1ª meta pede essa caça.
    let full = CombatStats { hp: s.max_hp, ..s.stats };
    let worn_beats = |monster: &str| {
        s.knowledge.fight_target_excluding(&full, Some(monster), s.pos, &lost_with_current_gear(s))
            .is_some_and(|(c, _)| c == monster)
    };
    match gear_candidate(s, &goal, hunts, true) {
        Some(Candidate::GearHunt { monster, .. }) if !worn_beats(&monster) => {
            let mut near = hunts.clone();
            near.retain(|_, h| worn_beats(&h.monster));
            gear_goal_with(s, pt, &near)
        }
        _ => Some(goal),
    }
}

fn gear_goal_with(s: &WorldState, pt: Option<&PotentialTarget>, hunts: &HuntTable) -> Option<GearGoal> {
    let market = market_ctx(s);
    best_gear_goal(s.knowledge, &GearCtx {
        base: &s.base, current: s.loadout, pool: s.gear_pool, target: pt,
        level: s.level, skills: &s.skills, skill_xp: &s.skill_xp, inventory: s.inventory,
        hunts, bank: s.bank_all, pos: s.pos, skip: s.skip_gear, market: market.as_ref(),
    })
}

// Entrada de mercado do resolvedor a partir do estado do tick (None sem snapshot de mercado).
pub(crate) fn market_ctx<'a>(s: &WorldState<'a>) -> Option<MarketCtx<'a>> {
    s.market.map(|market| MarketCtx { market, gold: s.gold, spent_today: s.spent_today })
}

// Item de gear que a L1 está perseguindo neste estado (para o live_loop pôr no skip-list
// quando um passo de GearCraft/GearGather/GearWithdraw/Train falha — eles carregam o recurso,
// o intermediário ou a skill, não o item da meta).
pub fn gear_goal_item(s: &WorldState) -> Option<String> {
    current_gear_goal(s).map(|g| g.item)
}

// Meta de gear deste estado (a mesma que decide() usa: potencial + best_gear_goal são
// determinísticos — Monte Carlo com semente fixa). O live_loop calcula 1x por tick e reusa
// para o log, o orçamento de ações (brain::budget) e o skip-list em caso de falha.
pub fn current_gear_goal(s: &WorldState) -> Option<GearGoal> {
    let pt = potential(s);
    gear_goal(s, pt.as_ref(), &hunts_for(s))
}

/// O que este personagem sabe caçar neste tick: monstros que vence com o que possui, fora os que
/// já o derrotaram com o equipamento que seria usado.
// PERF: um hunt_table (pool_beats por monstro com drop útil) por chamada; o tick calcula no
// TickCache e reusa.
pub(crate) fn hunts_for(s: &WorldState) -> HuntTable {
    let lost = |code: &str| {
        s.knowledge.monster(code).is_some_and(|mob| {
            s.lost_fights.iter().any(|(c, _)| c == code) && {
                let (loadout, _) = best_loadout(s.knowledge, &s.base, s.base.hp, s.loadout, s.gear_pool, mob);
                let sig = crate::gear::gear_signature(&loadout);
                s.lost_fights.iter().any(|(c, g)| c == code && *g == sig)
            }
        })
    };
    hunt_table(s.knowledge, &s.base, s.loadout, s.gear_pool, &lost)
}

// O passo de lutar por um material. Só com o que está VESTIDO já dando conta e HP acima do piso
// (senão o EquipLoadout ou o Rest vêm antes); `relaxed` = só para saber se existe caça.
fn hunt_candidate(s: &WorldState, monster: &str, item: &str, relaxed: bool) -> Option<Candidate> {
    let tile = nearest_tile(s.knowledge.monster_tiles(monster), s.pos)?;
    let ready = relaxed
        || (hp_frac(s) >= FIGHT_HP_FLOOR
            && s.knowledge.fight_target_excluding(&s.stats, Some(monster), s.pos, &lost_with_current_gear(s))
                .is_some_and(|(c, _)| c == monster));
    ready.then(|| Candidate::GearHunt { monster: monster.to_string(), item: item.to_string(), tile })
}

// Candidato a serviço da meta de gear do tick (só esses gastam o orçamento da meta).
// BuyItem conta: comprar é um passo da meta (GoalBudget gasta o orçamento dela).
pub fn is_gear_candidate(c: &Candidate) -> bool {
    matches!(c, Candidate::GearCraft { .. } | Candidate::GearGather { .. } | Candidate::GearHunt { .. } | Candidate::GearWithdraw { .. }
        | Candidate::Train { .. } | Candidate::GearStage { .. } | Candidate::BuyItem { .. })
}

// Linha de log da meta de gear (observabilidade do live_loop): qual item, o ganho, o esforço, a
// lacuna de skill e o teto de score que os candidatos de gear podem alcançar (o do saque: na
// preempção ~0.590, senão GEAR_WITHDRAW_SCORE × min(1, ganho)) — mostra POR QUE a meta perde (ou
// não) para Fight/Task.
pub fn describe_gear_goal(g: Option<&GearGoal>) -> String {
    let Some(g) = g else { return "meta de gear: nenhuma".to_string() };
    let blocked = g.blocked_by.as_ref().map_or("nenhum".to_string(), |(sk, lv)| format!("{} {}", sk, lv));
    format!("meta de gear: {} (ganho {:.3}, esforço {:.1} ações, bloqueio {}, score até {:.3})",
        g.item, g.gain, g.effort, blocked, gear_score(GEAR_WITHDRAW_SCORE, PREEMPT_WITHDRAW, Some(g)))
}

// Meta de gear deste estado já descrita (ver describe_gear_goal).
// PERF: recalcula potencial + meta (o TickCache do decide() não sai dele); o live_loop só chama
// isto 1x por tick e o custo é CPU entre cooldowns (ADR-0004).
// Meta de treino de papel deste estado (a mesma que decide() usa). O live_loop calcula 1x por
// tick para o orçamento (GoalBudget, chave role-train:<skill>) e o skip-list na falha.
pub fn current_role_train(s: &WorldState) -> Option<RoleTrainGoal> { role_train_goal(s) }

pub fn gear_goal_summary(s: &WorldState) -> String {
    describe_gear_goal(current_gear_goal(s).as_ref())
}

// Objetivo → próximo passo da cadeia, recalculado a cada tick pelo resolvedor EM LOTE POR
// CRAFT (resolve_batched) contra inventário + banco inteiro: coletar (fonte mais eficiente,
// tile mais perto do pos real), fabricar (intermediário ou o próprio gear, workshop mais perto),
// sacar do banco (capado ao espaço livre) ou treinar a skill que bloqueia. A ESCOLHA da meta
// independe do pos (best_gear_goal); o pos só escolhe tiles aqui.
// PERF: 1 resolve por tick (O(nós × recursos)) + best_training só quando bloqueado; cold path.
pub(crate) fn gear_candidate(s: &WorldState, goal: &GearGoal, hunts: &HuntTable, relaxed: bool) -> Option<Candidate> {
    let owned = Owned { inventory: s.inventory, bank: s.bank_all };
    // Mesmo mercado da escolha da meta (best_gear_goal): o passo segue o caminho que o esforço
    // da meta assumiu (comprar onde comprar venceu).
    let market = market_ctx(s);
    match resolve_batched_hunting(s.knowledge, &s.skills, &owned, &goal.item, 1, market.as_ref(), hunts).next {
        Need::Hunt { monster, item, .. } => hunt_candidate(s, &monster, &item, relaxed),
        // O resolvedor para de responder Blocked quando a skill chega ao nível: o treino acaba sozinho.
        // Lacuna de CRAFT que um produtor da conta cobre (quadro de pedidos): sem candidato — a meta
        // espera o item aparecer no banco (vira Withdraw sozinha). Sem produtor / em cooldown /
        // lacuna de coleta → o treino de sempre (slice 3).
        Need::Blocked { item, qty, .. } if waits_for_request(s, &item, qty) => None,
        Need::Blocked { skill, level, .. } => train_candidate(s, goal, &skill, level, hunts, relaxed),
        Need::Gather { resource, .. } => nearest_tile(s.knowledge.resource_tiles(&resource), s.pos)
            .map(|tile| Candidate::GearGather { code: resource, tile }),
        Need::Craft { item, .. } => workshop_for(s, &item).map(|tile| Candidate::GearCraft { code: item, tile }),
        Need::Withdraw { items } => gear_withdraw(s, goal, items),
        // Comprar: só com o guarda de gasto re-checado AGORA (ouro e gasto do dia atuais) e a
        // quantidade capada (ver buy_candidate). Sem mercado o resolvedor nunca devolve Buy.
        Need::Buy { item, qty, offer } => buy_candidate(s, goal, item, qty, offer),
        Need::Done | Need::Unresolvable => None,
    }
}

/// Compra que o candidato faria (item, quantidade, oferta): BuyItem (meta de gear) ou o passo de
/// compra da meta de conquista. O live_loop usa para reservar o gasto da conta e conferir a entrega.
pub fn buy_of(c: &Candidate) -> Option<(&str, i32, &BuyOffer)> {
    match c {
        Candidate::BuyItem { item, qty, offer }
        | Candidate::Achieve { step: crate::brain::achieve::AchieveStep::Buy { item, qty, offer } } => Some((item.as_str(), *qty, offer)),
        _ => None,
    }
}

/// Quanto sacar do banco para pagar `cost` com `hand` na mão: o que falta, nunca acima do custo
/// (o custo já passou pelo may_spend sobre a riqueza total, então o banco cobre a falta).
pub fn withdraw_needed(hand: i32, cost: i32) -> i32 {
    (cost.max(0) - hand.max(0)).clamp(0, cost.max(0))
}

// HP urgente: a mesma linha do Rest urgente (ramp_below passa de 0.5 abaixo de REST_HP). Nenhuma
// ação de economia COMEÇA assim (descansar vem antes de andar até o mercado).
pub(crate) fn hp_urgent(s: &WorldState) -> bool { hp_frac(s) < REST_HP }

// Need::Buy → BuyItem, com defesa em profundidade (o resolvedor já filtrou pela mesma regra, mas
// com os números da escolha da meta; aqui vale o estado deste tick). A quantidade é o MENOR de:
//   - o que o resolvedor pediu (nunca compra a mais);
//   - o disponível na ordem do GE (`available` do snapshot);
//   - o espaço até GEAR_WITHDRAW_MAX_FULL (0.75 < DEPOSIT_FULL): a compra nunca faz o Deposit vencer
//     no tick seguinte (mesma regra do saque de gear, contra livelock compra → depósito);
//   - o que may_spend permite (reserva GOLD_RESERVE e teto DAILY_SPEND_CAP).
// Compra parcial é ok: o resolvedor re-planeja a cada tick. Sem espaço nenhum → staging (como o
// saque). Preço ≤ 0, HP urgente, ou nada sobra → sem candidato. O guarda final é may_spend (o único
// lugar da regra de gasto).
// PERF: aritmética inteira O(1); só roda quando o resolvedor devolve Buy.
fn buy_candidate(s: &WorldState, goal: &GearGoal, item: String, qty: i32, offer: BuyOffer) -> Option<Candidate> {
    if hp_urgent(s) || offer.unit_price <= 0 || qty <= 0 || s.buy_blocked.contains(&item) {
        return None;
    }
    let mut q = qty as i64;
    if let OfferSource::Ge { available, .. } = &offer.source {
        q = q.min(*available as i64);
    }
    let free = (GEAR_WITHDRAW_MAX_FULL * s.inv_max as f64).floor() as i64 - s.inv_count as i64;
    if free < 1 {
        return stage_room(s, goal);
    }
    let price = offer.unit_price as i64;
    let by_reserve = (s.gold as i64 - GOLD_RESERVE as i64) / price;
    let by_cap = (DAILY_SPEND_CAP as i64 - s.spent_today as i64) / price;
    // 100 = teto do jogo por transação no GE (e por compra no NPC).
    q = q.min(free).min(by_reserve).min(by_cap).min(100);
    let q = i32::try_from(q).ok().filter(|q| *q >= 1)?;
    // Falta ouro na mão: o saque exige um banco conhecido (senão não há como pagar).
    if withdraw_needed(s.hand_gold, offer.unit_price.saturating_mul(q)) > 0 && s.knowledge.nearest_bank(s.pos).is_none() {
        return None;
    }
    may_spend(s.gold, offer.unit_price, q, s.spent_today).then_some(Candidate::BuyItem { item, qty: q, offer })
}

// Venda e cancelamento (faxina da economia). Só com mercado, HP não urgente e mochila abaixo de
// DEPOSIT_FULL. Keep da venda = cadeia da meta de gear + task de item (needed_codes) + a cadeia do
// CRAFT_TARGET legado (o Craft/Withdraw da slice 1 conta com ela). Cancelar devolve os itens ao
// inventário: só se couberem sob GEAR_WITHDRAW_MAX_FULL.
// PERF: needed_codes (DFS) + ingredient_codes (catálogo inteiro × árvore) + surplus_to_sell por
// tick com mercado — CPU entre cooldowns (ADR-0004); cachear por nível seria o próximo passo.
fn economy_candidates(s: &WorldState, goal: Option<&GearGoal>, role: Option<&RoleTrainGoal>) -> Vec<Candidate> {
    let Some(m) = s.market else { return Vec::new() };
    // Mochila cheia: o Deposit cuida — salvo com o banco cheio para o que sobrou (C1): aí vender é
    // a única saída (a política de venda ainda protege meta/task/vestido/pool/reservas).
    if hp_urgent(s) || (fullness(s) >= DEPOSIT_FULL && deposit_can_progress(s)) {
        return Vec::new();
    }
    let k = s.knowledge;
    let mut out = Vec::new();
    let room = (GEAR_WITHDRAW_MAX_FULL * s.inv_max as f64).floor() as i64 - s.inv_count as i64;
    if let (Some(id), Some(tile)) = (s.stale_order, m.ge_tile())
        && let Some(o) = s.own_orders.iter().find(|o| o.id == id && o.is_sell())
        && o.quantity as i64 <= room
    {
        out.push(Candidate::CancelStaleOrder { id: o.id.clone(), tile });
    }
    let needed = needed_codes(k, goal.map(|g| g.item.as_str()), s.task);
    let mut keep = needed.clone();
    keep.extend(chain_per_craft(k, CRAFT_TARGET).into_keys());
    // Treino de papel (slice 5): os INSUMOS ficam; o PRODUTO é lixo e vai para a venda (senão a
    // mochila/banco entopem de kits) — mesmo se for da cadeia legada do CRAFT_TARGET ou estiver
    // no pool de gear. Só a meta de gear / task de item (needed) e o vestido ainda o protegem.
    let inputs = role_train_inputs(k, role);
    keep.extend(inputs.keys().cloned());
    let junk = role.and_then(|g| g.product()).filter(|p| !needed.contains(*p));
    if let Some(p) = junk { keep.remove(p); }
    // Produtos de rodadas ANTERIORES do treino (role_junk): também lixo, salvo se a meta/task ou os
    // insumos do treino atual os usam; o pool de gear ainda os protege (só o atual sai do pool).
    for p in s.role_junk.iter().filter(|p| !needed.contains(*p) && !inputs.contains_key(*p)) {
        keep.remove(p);
    }
    // Quadro de pedidos (slice 5): nunca vende um código reservado (de qualquer solicitante) nem a
    // cadeia do pedido que este produtor atende (o produto vai para o banco, não para a venda).
    if let Some(b) = s.board { keep.extend(b.reserved_codes.iter().cloned()); }
    if let Some(r) = my_claim(s) { keep.extend(chain_per_craft(k, &r.item).into_keys()); }
    // Meta de conquista (slice 6): insumos e o item a usar/reciclar/vender nunca vão à venda comum.
    keep.extend(crate::brain::achieve::achieve_keep(s).into_keys());
    // Comida do lutador nunca vai à venda.
    if s.profile.role() == Role::Fighter {
        keep.extend(food::keep(k, s.inventory, s.level, &s.skills, s.inv_max).into_iter().map(|(c, _)| c));
    }
    // PERF: clona o pool (≤ dezenas de entradas) só com produto de treino a descartar.
    let pool_for_sale = junk.map(|p| GearPool { items: s.gear_pool.items.iter().filter(|(c, _, _)| c != p).cloned().collect() });
    let pool = pool_for_sale.as_ref().unwrap_or(s.gear_pool);
    // PERF: HashSet a partir do slice (dezenas de códigos) por tick com mercado.
    let recent: std::collections::HashSet<String> = s.recently_bought.iter().cloned().collect();
    let ingredients = ingredient_codes(k, s.level);
    // Comprado nesta sessão: só vende pelo menos ao preço pago (fora da venda se a cotação é menor).
    let paid = |code: &str| s.bought_cost.iter().find(|(c, _)| c == code).map(|(_, p)| *p);
    let below_cost = |code: &str, quote_price: i32| paid(code).is_some_and(|p| quote_price < p);
    let quote_price = |code: &str| m.sell_quote(code, 1).map(|q| match q.route {
        SellRoute::Npc { price, .. } | SellRoute::Ge { price } => price,
    });
    // PERF: clona o inventário sem os itens abaixo do custo (dezenas de slots) por tick com mercado.
    let sellable: Vec<InventorySlot> = s.inventory.iter()
        .filter(|x| !below_cost(&x.code, quote_price(&x.code).unwrap_or(0)))
        .cloned().collect();
    if let Some(plan) = surplus_to_sell(&sellable, &keep, s.loadout, pool, m, s.own_orders,
        s.own_orders.len(), SELL_MIN_VALUE, &recent, &ingredients)
        .filter(|p| !below_cost(&p.item, p.unit_price()))
    {
        let tile = match &plan.quote.route {
            SellRoute::Npc { tile, .. } => Some(*tile),
            SellRoute::Ge { .. } => m.ge_tile(),
        };
        if let Some(tile) = tile {
            out.push(Candidate::SellSurplus { plan, tile });
        }
    }
    out
}

// Workshop mais perto (pos real) da skill da receita de `item`.
pub(crate) fn workshop_for(s: &WorldState, item: &str) -> Option<(i32, i32)> {
    let r = s.knowledge.recipe(item)?;
    nearest_tile(s.knowledge.workshop_tiles(&r.skill), s.pos)
}

// Saque da cadeia capado ao espaço até GEAR_WITHDRAW_MAX_FULL (< DEPOSIT_FULL): o que entra
// nunca dispara o Deposit no tick seguinte (saque → depósito → saque seria livelock). O resto
// vem num saque posterior, depois que os crafts em lote consumirem o que está na mão.
// Sem espaço nenhum → GearStage (abre espaço no banco; ver stage_room). Sem banco → nada.
fn gear_withdraw(s: &WorldState, goal: &GearGoal, items: Vec<(String, i32)>) -> Option<Candidate> {
    s.knowledge.nearest_bank(s.pos)?;
    let items = cap_to_room(s, items);
    if !items.is_empty() { return Some(Candidate::GearWithdraw { items }); }
    stage_room(s, goal)
}

// Saque capado ao espaço até GEAR_WITHDRAW_MAX_FULL (na ordem dada); o que não cabe fica de fora.
pub(crate) fn cap_to_room(s: &WorldState, items: Vec<(String, i32)>) -> Vec<(String, i32)> {
    let mut free = (GEAR_WITHDRAW_MAX_FULL * s.inv_max as f64).floor() as i64 - s.inv_count as i64;
    items.into_iter()
        .filter_map(|(code, q)| {
            let take = (q as i64).min(free.max(0));
            free -= take;
            (take > 0).then_some((code, take as i32))
        })
        .collect()
}

// Staging (review da Task 5): um saque pendente que NÃO cabe sob GEAR_WITHDRAW_MAX_FULL não pode
// virar "sem candidato" — o farm (lutas) sujava a mochila, o Deposit poupava todos os itens da
// cadeia (< DEPOSIT_FULL) e devolvia ao mesmo estado para sempre. Em vez disso, vai ao banco e
// deposita tudo exceto o PRÓXIMO craft de cada receita da cadeia (trimmed_keep).
// Invariante: Withdraw pendente que não cabe → GearStage (≤ 2 ticks: ir + depositar) → a mochila
// fica com ≤ Σ(1 craft por código da cadeia) e o saque em lote (também ≤ 1 craft por código,
// resolve_batched) cabe — desde que essa soma caiba no teto de 75%. Se o staging não depositaria
// nada (já está no mínimo), não é emitido: nunca repete em ciclo; a meta só fica sem passo
// nesse caso degenerado (receitas que nem 1 craft cabem em 75% da mochila).
fn stage_room(s: &WorldState, goal: &GearGoal) -> Option<Candidate> {
    stage_keep(s, &chain_per_craft(s.knowledge, &goal.item)).map(|keep| Candidate::GearStage { keep })
}

// Keep do staging (o próximo craft de cada receita de `per`), ou None se o staging não
// depositaria nada (já está no mínimo: nunca repete em ciclo).
// Banco cheio (re-check): os códigos recusados (bank_full_codes) ficam INTEIROS no keep — o staging
// nunca tenta de novo o que não entra, e se só eles sobram não há staging (nada a depositar).
pub(crate) fn stage_keep(s: &WorldState, per: &std::collections::BTreeMap<String, i32>) -> Option<Vec<(String, i32)>> {
    let mut keep = trimmed_keep(s.inventory, per);
    for code in s.bank_full_codes {
        let have = qty_in(s.inventory, code);
        if have <= 0 { continue; }
        match keep.iter_mut().find(|(c, _)| c == code) {
            Some(e) => e.1 = e.1.max(have),
            None => keep.push((code.clone(), have)),
        }
    }
    keep.sort();
    let held: i32 = s.inventory.iter().filter(|x| x.code != TASKS_COIN).map(|x| x.quantity.max(0)).sum();
    let kept: i32 = keep.iter().filter(|(c, _)| c != TASKS_COIN).map(|(_, q)| *q).sum();
    (held > kept).then_some(keep)
}

// Itens da cadeia no inventário, cada um limitado ao que 1 craft consome (`per`).
fn trimmed_keep(inventory: &[InventorySlot], per: &std::collections::BTreeMap<String, i32>) -> Vec<(String, i32)> {
    let mut keep: std::collections::BTreeMap<String, i32> = std::collections::BTreeMap::new();
    for slot in inventory.iter().filter(|x| x.quantity > 0 && per.contains_key(&x.code)) {
        *keep.entry(slot.code.clone()).or_default() += slot.quantity;
    }
    keep.into_iter().map(|(c, q)| { let q = q.min(per[&c]); (c, q) }).collect()
}

// Treino de `skill` rumo a `level`: a atividade de best_training (independe do pos), com o tile
// do pos REAL. Treino por craft precisa dos insumos: a cadeia do item de treino passa pelo
// mesmo resolvedor em lote (coleta/sub-craft viram a ação do Train; saque vira GearWithdraw).
// O produto possuído é tirado do estoque (como best_training faz), senão o resolvedor diria Done.
// PERF: best_training é O(receitas × resolve); só roda quando a meta está bloqueada.
fn train_candidate(s: &WorldState, goal: &GearGoal, skill: &str, level: i32, hunts: &HuntTable, relaxed: bool) -> Option<Candidate> {
    let k = s.knowledge;
    let plan = best_training_hunting(k, &s.skills, &s.skill_xp, skill, level, s.inventory, s.bank_all, s.pos, hunts)?;
    let train = |action| Some(Candidate::Train { skill: skill.to_string(), action });
    let TrainAction::Craft { item, .. } = plan.action else { return train(plan.action) };
    let yield_ = k.recipe(&item)?.quantity;
    // PERF: clona inventário/banco sem o produto (dezenas de slots); só no ramo de treino por craft.
    let inv: Vec<InventorySlot> = s.inventory.iter().filter(|x| x.code != item).cloned().collect();
    let bank: Vec<ItemStack> = s.bank_all.iter().filter(|x| x.code != item).cloned().collect();
    // Treino sem mercado: os insumos do item de treino são produzidos (o XP vem de produzir;
    // comprar o item de treino não treinaria nada).
    match resolve_batched_hunting(k, &s.skills, &Owned { inventory: &inv, bank: &bank }, &item, yield_, None, hunts).next {
        // Insumo do item de treino que só cai de monstro: caça.
        Need::Hunt { monster, item, .. } => hunt_candidate(s, &monster, &item, relaxed),
        Need::Gather { resource, .. } => nearest_tile(k.resource_tiles(&resource), s.pos)
            .and_then(|tile| train(TrainAction::Gather { resource, tile })),
        Need::Craft { item, .. } => workshop_for(s, &item).and_then(|tile| train(TrainAction::Craft { item, tile })),
        Need::Withdraw { items } => gear_withdraw(s, goal, items),
        Need::Blocked { .. } | Need::Buy { .. } | Need::Done | Need::Unresolvable => None,
    }
}

// ---- Quadro de pedidos (slice 5, Task 4) ----

// A meta de gear deste personagem está bloqueada no nó `item` (qty `qty`) e deve ESPERAR um
// produtor em vez de treinar? Só se: há quadro; `item` tem receita (lacuna de skill de CRAFT, não
// de coleta — essa o treino resolve); e (já existe pedido meu ativo para ele) OU (não está em
// cooldown E algum OUTRO personagem produtor consegue fabricá-lo agora: resolvedor com as skills
// dele + o banco, sem lacuna, esforço ≤ FULFILL_MAX_EFFORT_ACTIONS). Um personagem sozinho nunca
// vê produtor → nunca espera (slice 4 exata).
// PERF: ≤ 4 resolves (1 por produtor) só no tick em que a meta está bloqueada.
fn waits_for_request(s: &WorldState, item: &str, qty: i32) -> bool {
    let Some(b) = s.board else { return false };
    if s.knowledge.recipe(item).is_none() { return false; }
    // Já em produção (Claimed) ou pronto: espera. Open: só enquanto algum produtor capaz ainda não
    // desistiu do item (skip de sessão/janela dele, publicado no quadro) — senão cai no treino já.
    if b.mine_for(item).is_some_and(|r| !r.is_open()) { return true; }
    let capable = || b.producers.iter()
        .filter(|(n, _)| !b.skipped.iter().any(|(i, p)| i == item && p == n))
        .any(|(_, sk)| producer_effort(s.knowledge, sk, s.bank_all, item, qty, FULFILL_MAX_EFFORT_ACTIONS).is_some());
    if b.mine_for(item).is_some() { return capable(); }
    !b.in_cooldown(item) && capable()
}

/// O que este personagem deve ter postado no quadro neste tick para a meta `goal`: o nó bloqueado
/// (item, qty) quando a meta espera um produtor (waits_for_request). O live_loop posta (o quadro
/// deduplica). Mesma regra do gear_candidate: a L1 nunca espera sem que o pedido exista/vá existir.
pub fn requested_item(s: &WorldState, goal: Option<&GearGoal>) -> Option<(String, i32)> {
    let goal = goal?;
    s.board?;
    let owned = Owned { inventory: s.inventory, bank: s.bank_all };
    let market = market_ctx(s);
    match resolve_batched(s.knowledge, &s.skills, &owned, &goal.item, 1, market.as_ref()).next {
        Need::Blocked { item, qty, .. } if waits_for_request(s, &item, qty) => Some((item, qty)),
        _ => None,
    }
}

// Passo do produtor para o pedido `req` (o claim que ele segura): produto na mão (≥ o que falta) →
// depositar; senão o resolvedor em lote com as skills DELE e o banco (sem mercado: pedido nunca
// gasta ouro). Lacuna/inresolvível → sem candidato (o claim fica velho e volta a Open: CLAIM_TTL).
// PERF: 1 resolve_batched por tick enquanto há claim; cold path.
fn fulfill_candidate(s: &WorldState, req: &Request) -> Option<Candidate> {
    if !s.profile.role().produces() { return None; }
    let k = s.knowledge;
    let remaining = (req.qty - req.delivered).max(1);
    let wrap = |step| Some(Candidate::FulfillRequest { request_id: req.id, item: req.item.clone(), qty: remaining, step });
    if qty_in(s.inventory, &req.item) >= remaining {
        // Banco cheio há pouco (462): espera a janela do live_loop, o produto fica na mão.
        if s.board.is_some_and(|b| b.deposit_blocked) { return None; }
        k.nearest_bank(s.pos)?;
        return wrap(FulfillStep::Deposit);
    }
    // O produto no banco não é insumo: nunca saca o próprio item para "entregá-lo" de novo.
    let bank = crate::brain::requests::without(s.bank_all, &req.item);
    let owned = Owned { inventory: s.inventory, bank: &bank };
    match resolve_batched(k, &s.skills, &owned, &req.item, remaining, None).next {
        Need::Gather { resource, .. } => nearest_tile(k.resource_tiles(&resource), s.pos)
            .and_then(|tile| wrap(FulfillStep::Gather { resource, tile })),
        Need::Craft { item, .. } => workshop_for(s, &item).and_then(|tile| wrap(FulfillStep::Craft { item, tile })),
        Need::Withdraw { items } => {
            k.nearest_bank(s.pos)?;
            let items = cap_to_room(s, items);
            if !items.is_empty() { return wrap(FulfillStep::Withdraw(items)); }
            stage_keep(s, &chain_per_craft(k, &req.item)).and_then(|keep| wrap(FulfillStep::Stage(keep)))
        }
        Need::Blocked { .. } | Need::Buy { .. } | Need::Done | Need::Unresolvable | Need::Hunt { .. } => None,
    }
}

/// O claim deste produtor tem passo possível agora? (o live_loop larga cedo um claim travado).
pub fn fulfill_possible(s: &WorldState) -> bool { my_claim(s).and_then(|r| fulfill_candidate(s, r)).is_some() }

// Pedido que este personagem segura como produtor (None sem quadro / sem claim).
fn my_claim<'a>(s: &WorldState<'a>) -> Option<&'a Request> { s.board.and_then(|b| b.claim.as_ref()) }

// ---- Papéis (slice 5) ----

// `code` (RECURSO) é de uma skill principal do papel E a skill já o alcança (nível do recurso ≤
// nível da skill — a mesma regra de role_gather)? Fighter/Generalist: nunca (sem viés). Sem a
// checagem de nível, a coleta GENÉRICA (filtrada pelo nível do personagem) de um recurso acima da
// skill ganharia o bônus e dependeria da ordem do max_by para não vencer a do papel.
// PERF: 1 lookup no HashMap de recursos + busca em ≤ 3 &str; por candidato Gather pontuado.
fn is_role_resource(s: &WorldState, code: &str) -> bool {
    let primary = s.profile.role().primary_skills();
    !primary.is_empty() && s.knowledge.resource(code)
        .is_some_and(|r| primary.contains(&r.skill.as_str()) && r.level <= s.skills.level(&r.skill))
}

// Coleta do papel: entre os recursos das skills principais que a SKILL alcança (nível do
// recurso ≤ nível da skill) e com tile conhecido, o de MAIOR nível; empate → menor código. A
// escolha independe do pos (o pos só escolhe o tile mais perto do recurso já escolhido). O
// artesão não tem recurso de craft → nenhum viés de coleta crua.
// PERF: O(recursos) por tick; cold path (ADR-0004).
fn role_gather(s: &WorldState) -> Option<Candidate> {
    let primary = s.profile.role().primary_skills();
    if primary.is_empty() { return None; }
    let k = s.knowledge;
    let best = k.resources()
        .filter(|r| primary.contains(&r.skill.as_str()) && r.level <= s.skills.level(&r.skill)
            && !k.resource_tiles(&r.code).is_empty())
        .max_by(|a, b| a.level.cmp(&b.level).then_with(|| b.code.cmp(&a.code)))?;
    nearest_tile(k.resource_tiles(&best.code), s.pos).map(|tile| Candidate::Gather { code: best.code.clone(), tile })
}

// Meta de treino de papel: a skill principal de MENOR nível (empate → nome), fora as que estão
// no skip-list (chave role-train:<skill>: falha ao vivo ou orçamento estourado), rumo a nível
// atual + ROLE_TRAIN_STEP. Sem atividade (best_training None) ou custo acima de
// ROLE_MAX_EFFORT_ACTIONS → sem meta: o papel só coleta/fabrica/luta normalmente. A ESCOLHA
// (skill e atividade) independe do pos — best_training só usa o pos para o tile.
// Fonte EXTRA de treino: o treino da slice 3 (Train, só a serviço da meta de gear) continua.
// PERF: best_training é O(receitas × resolve) — 1x por TickCache (decide, deposit_step, score de
// gear) e 1x no live_loop; CPU entre cooldowns (ADR-0004).
fn role_train_goal(s: &WorldState) -> Option<RoleTrainGoal> {
    let skill = s.profile.role().primary_skills().iter().copied()
        .filter(|sk| !s.skip_gear.iter().any(|x| *x == role_train_key(sk)))
        .min_by_key(|sk| (s.skills.level(sk), *sk))?;
    let target_level = s.skills.level(skill) + ROLE_TRAIN_STEP;
    let plan = best_training(s.knowledge, &s.skills, &s.skill_xp, skill, target_level, s.inventory, s.bank_all, s.pos)?;
    (plan.actions_to_target.is_finite() && plan.actions_to_target <= ROLE_MAX_EFFORT_ACTIONS)
        .then(|| RoleTrainGoal { skill: skill.to_string(), target_level, plan })
}

// Insumos que o treino de papel consome (a cadeia do item de treino SEM o próprio produto —
// o produto é lixo e vai para a venda). Treino por coleta → vazio.
fn role_train_inputs(k: &Knowledge, goal: Option<&RoleTrainGoal>) -> std::collections::BTreeMap<String, i32> {
    let Some(item) = goal.and_then(|g| g.product()) else { return Default::default() };
    let mut per = chain_per_craft(k, item);
    per.remove(item);
    per
}

// Passo do treino de papel: a mesma tradução do train_candidate (insumos pelo resolvedor em lote,
// produto possuído fora do estoque), com saque/staging próprios — o keep do staging é a cadeia de
// insumos do treino (role_train_inputs), não a de uma meta de gear.
// PERF: clona inventário/banco sem o produto (dezenas de slots), só no treino por craft.
fn role_train_candidate(s: &WorldState, goal: &RoleTrainGoal) -> Option<Candidate> {
    let k = s.knowledge;
    let rt = |step| Some(Candidate::RoleTrain { skill: goal.skill.clone(), step });
    let TrainAction::Craft { item, .. } = &goal.plan.action else { return rt(RoleTrainStep::Act(goal.plan.action.clone())) };
    let yield_ = k.recipe(item)?.quantity;
    let inv: Vec<InventorySlot> = s.inventory.iter().filter(|x| x.code != *item).cloned().collect();
    let bank: Vec<ItemStack> = s.bank_all.iter().filter(|x| x.code != *item).cloned().collect();
    match resolve_batched(k, &s.skills, &Owned { inventory: &inv, bank: &bank }, item, yield_, None).next {
        Need::Gather { resource, .. } => nearest_tile(k.resource_tiles(&resource), s.pos)
            .and_then(|tile| rt(RoleTrainStep::Act(TrainAction::Gather { resource, tile }))),
        Need::Craft { item, .. } => workshop_for(s, &item).and_then(|tile| rt(RoleTrainStep::Act(TrainAction::Craft { item, tile }))),
        Need::Withdraw { items } => {
            k.nearest_bank(s.pos)?;
            let items = cap_to_room(s, items);
            if !items.is_empty() { return rt(RoleTrainStep::Withdraw(items)); }
            stage_keep(s, &role_train_inputs(k, Some(goal))).and_then(|keep| rt(RoleTrainStep::Stage(keep)))
        }
        Need::Blocked { .. } | Need::Buy { .. } | Need::Done | Need::Unresolvable | Need::Hunt { .. } => None,
    }
}

// Quanto 1 craft consome de cada código da cadeia de `item` (o maior entre as receitas que o
// usam), mais o próprio `item` (1). São os códigos que o Deposit poupa enquanto a meta vive.
// PERF: DFS O(nós da árvore), cada código expandido 1x (também é a guarda de ciclo).
pub(crate) fn chain_per_craft(k: &Knowledge, item: &str) -> std::collections::BTreeMap<String, i32> {
    fn walk(k: &Knowledge, item: &str, depth: usize, out: &mut std::collections::BTreeMap<String, i32>) {
        let Some(r) = k.recipe(item) else { return };
        if depth > MAX_DEPTH { return; }
        for ing in &r.items {
            let first = !out.contains_key(&ing.code);
            let e = out.entry(ing.code.clone()).or_insert(0);
            *e = (*e).max(ing.quantity);
            if first { walk(k, &ing.code, depth + 1, out); }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    out.insert(item.to_string(), 1);
    walk(k, item, 0, &mut out);
    out
}

// Códigos que a task de ITEM ativa (incompleta) ainda consome, com o limite do corte da camada 2
// do deposit_step: o produto até o que falta entregar, cada insumo da receita até 1 craft (o
// mesmo critério de chain_per_craft). Sem task de item → vazio.
// PERF: 1 lookup de receita + BTreeMap de ≤ ~5 entradas; só no tick do depósito.
fn item_task_per_craft(s: &WorldState) -> std::collections::BTreeMap<String, i32> {
    task_per_craft(s.knowledge, active_item_task(s))
}

// Núcleo de item_task_per_craft sem o WorldState (o filtro "task de ITEM incompleta" fica com
// quem chama): o mesmo corte serve ao depósito e à política de venda (needed_codes).
fn task_per_craft(k: &Knowledge, task: Option<ActiveTask>) -> std::collections::BTreeMap<String, i32> {
    let mut per = std::collections::BTreeMap::new();
    let Some(t) = task else { return per };
    per.insert(t.code.to_string(), (t.total - t.progress).max(1));
    if let Some(r) = k.recipe(t.code) {
        for ing in &r.items {
            let e = per.entry(ing.code.clone()).or_insert(0);
            *e = (*e).max(ing.quantity);
        }
    }
    per
}

// Códigos que o bot NÃO pode vender (política de venda, brain::selling): toda a cadeia da meta de
// gear ativa (`goal_item`, via chain_per_craft — a mesma que o DepositExcept poupa) mais o produto
// e os insumos da task de ITEM ativa e incompleta (task_per_craft). Só os CÓDIGOS importam: para
// venda, qualquer unidade de um código da cadeia é protegida (o depósito é que corta por craft).
// Recebe as entradas explícitas (não o WorldState) para o selling ficar desacoplado do tick.
// PERF: DFS da cadeia + 1 receita; HashSet de dezenas de Strings; 1x por decisão de venda.
pub(crate) fn needed_codes(k: &Knowledge, goal_item: Option<&str>, item_task: Option<ActiveTask>)
    -> std::collections::HashSet<String>
{
    let task = item_task.filter(|t| t.kind == Some(TaskKind::Items) && !t.is_done());
    let mut out = std::collections::HashSet::new();
    // Review I3: a árvore INTEIRA da receita da task (chain_per_craft inclui o produto), não só
    // o 1º nível de task_per_craft — o insumo cru de um intermediário também não pode ser
    // vendido. O depósito continua com task_per_craft (comportamento do slice 3 intocado).
    if let Some(t) = task {
        out.extend(chain_per_craft(k, t.code).into_keys());
    }
    if let Some(item) = goal_item {
        out.extend(chain_per_craft(k, item).into_keys());
    }
    out
}

// Deposit com meta de gear ativa (staging, spec slice 3 Goal 5). Camadas:
//  1. Poupa TUDO da cadeia que está no inventário (ingredientes, intermediários, produto): o
//     Deposit nunca desfaz o progresso (regressão M1 da slice 2: banco → recoleta).
//  2. Se só os itens da cadeia já passam de DEPOSIT_FULL, poupar tudo não depositaria nada e o
//     Deposit (score máximo) repetiria para sempre (classe do livelock do tasks_coin): poupa só
//     o que 1 craft de cada receita consome; o excedente vai ao banco e o resolvedor o saca de
//     volta (capado) quando for a vez dele.
//  3. Ainda acima do limite, ou nada a depositar → Deposit total (garante progresso).
// Os materiais da task de ITEM ativa (o produto e os insumos da receita) entram no mesmo keep
// (review G2): item_task_candidates só conta o INVENTÁRIO, então o que fosse ao banco seria
// recoletado/refabricado (progresso perdido). Sem meta de gear E sem task de item → o Deposit de
// sempre.
// PERF: TickCache::new extra (potencial + meta de gear: Monte Carlo + best_loadout) porque
// next_step não recebe o cache do decide(); só no tick em que deposita no banco, raro frente
// ao cooldown. Passar a meta no Candidate::Deposit evitaria o recálculo (muda a assinatura).
// Banco cheio (C1): os códigos que não couberam há pouco ficam INTEIROS na mochila (não adianta
// tentar de novo dentro da janela) — o resto segue a política de sempre.
fn deposit_step(s: &WorldState) -> Step {
    let step = deposit_step_inner(s);
    // O lutador fica com a comida (senão o depósito desfaz o saque e ele volta a descansar).
    let food = if s.profile.role() == Role::Fighter {
        food::keep(s.knowledge, s.inventory, s.level, &s.skills, s.inv_max)
    } else { Vec::new() };
    if s.bank_full_codes.is_empty() && food.is_empty() { return step; }
    let mut keep: std::collections::BTreeMap<String, i32> = match step {
        Step::DepositExcept { keep } => keep.into_iter().collect(),
        _ => Default::default(),
    };
    for (code, q) in food {
        let e = keep.entry(code).or_default();
        *e = (*e).max(q);
    }
    for x in s.inventory.iter().filter(|x| x.quantity > 0 && s.bank_full_codes.contains(&x.code)) {
        let e = keep.entry(x.code.clone()).or_default();
        *e = (*e).max(qty_in(s.inventory, &x.code));
    }
    if keep.is_empty() { Step::Deposit } else { Step::DepositExcept { keep: keep.into_iter().collect() } }
}

/// O Deposit ainda move algo para o banco? Falso só quando TUDO que sobraria para depositar é de
/// código que o banco recusou por estar cheio (janela de bank_full_codes) — aí ir ao banco seria um
/// laço sem progresso. Sem códigos bloqueados: sempre verdade (slice 4 exata).
// Re-review: decidido pelo passo REAL (deposit_step, com o keep-set da meta/task/treino/claim E os
// códigos bloqueados): sobra ao menos 1 unidade para depositar? Olhar só os bloqueados deixava um
// código POUPADO contar como depositável — DepositExcept vazio, Deposit em ~0.75 e venda desligada:
// laço quente sem cooldown.
// PERF: deposit_step refaz o TickCache (potencial + meta) — só roda com códigos bloqueados (raro).
pub fn deposit_can_progress(s: &WorldState) -> bool {
    if s.bank_full_codes.is_empty() { return true; }
    let keep: Vec<(String, i32)> = match deposit_step(s) { Step::DepositExcept { keep } => keep, _ => Vec::new() };
    let mut seen: Vec<&str> = Vec::new();
    s.inventory.iter().filter(|x| x.quantity > 0 && !x.code.is_empty()).any(|x| {
        if seen.contains(&x.code.as_str()) { return false; }
        seen.push(x.code.as_str());
        let have = qty_in(s.inventory, &x.code);
        let kept = keep.iter().filter(|(c, _)| *c == x.code).map(|(_, q)| *q).sum::<i32>()
            + if x.code == TASKS_COIN { crate::models::TASKS_COIN_RESERVE } else { 0 };
        !s.bank_full_codes.contains(&x.code) && have > kept
    })
}

/// O candidato precisa de vaga na mochila (coleta/luta: o drop entra nela)? Mochila sem vaga → a
/// API responde 497 (estado, não falha); esses candidatos nem são emitidos.
fn needs_room(c: &Candidate) -> bool {
    matches!(c, Candidate::Gather { .. } | Candidate::Fight { .. } | Candidate::TaskGather { .. } | Candidate::GearGather { .. }
        | Candidate::GearHunt { .. }
        | Candidate::Train { action: TrainAction::Gather { .. }, .. }
        | Candidate::RoleTrain { step: RoleTrainStep::Act(TrainAction::Gather { .. }), .. }
        | Candidate::FulfillRequest { step: FulfillStep::Gather { .. }, .. })
        || matches!(c, Candidate::Achieve { step } if step.needs_room())
}

fn deposit_step_inner(s: &WorldState) -> Step {
    let mut per = item_task_per_craft(s);
    let cache = TickCache::new(s);
    if let Some(goal) = &cache.goal {
        for (code, q) in chain_per_craft(s.knowledge, &goal.item) {
            let e = per.entry(code).or_insert(0);
            *e = (*e).max(q);
        }
    }
    // Insumos do treino de papel (slice 5) entram no keep; o produto (lixo) não.
    for (code, q) in role_train_inputs(s.knowledge, cache.role.as_ref()) {
        let e = per.entry(code).or_insert(0);
        *e = (*e).max(q);
    }
    // Pedido que este produtor atende (slice 5): os insumos ficam (o depósito não desfaz o
    // progresso), o PRODUTO nunca fica — ele tem de ir ao banco (lá o live_loop marca Ready).
    if let Some(r) = my_claim(s) {
        for (code, q) in chain_per_craft(s.knowledge, &r.item) {
            let e = per.entry(code).or_insert(0);
            *e = (*e).max(q);
        }
        // Com o banco cheio (462) o produto fica protegido na mão até a janela passar.
        if !s.board.is_some_and(|b| b.deposit_blocked) { per.remove(&r.item); }
    }
    // Meta de conquista (slice 6): os materiais dela também ficam (mesmo corte por craft na camada 2).
    for (code, q) in crate::brain::achieve::achieve_keep(s) {
        let e = per.entry(code).or_insert(0);
        *e = (*e).max(q);
    }
    if per.is_empty() { return Step::Deposit; }
    let limit = DEPOSIT_FULL * s.inv_max as f64;
    let mut keep: std::collections::BTreeMap<String, i32> = std::collections::BTreeMap::new();
    for slot in s.inventory.iter().filter(|x| x.quantity > 0 && per.contains_key(&x.code)) {
        *keep.entry(slot.code.clone()).or_default() += slot.quantity;
    }
    let total = |m: &std::collections::BTreeMap<String, i32>| m.values().map(|q| *q as f64).sum::<f64>();
    if total(&keep) >= limit {
        keep = trimmed_keep(s.inventory, &per).into_iter().collect();
    }
    let held: i32 = s.inventory.iter().filter(|x| x.code != TASKS_COIN).map(|x| x.quantity.max(0)).sum();
    let kept: i32 = keep.iter().filter(|(c, _)| *c != TASKS_COIN).map(|(_, q)| *q).sum();
    if keep.is_empty() || total(&keep) >= limit || held <= kept {
        return Step::Deposit;
    }
    Step::DepositExcept { keep: keep.into_iter().collect() }
}

// A meta vale a preempção da task (ver GEAR_PREEMPT_SCORE)? ganho por ação ≥ GEAR_PREEMPT_RATIO.
// Numa cadeia de COLETA a razão é não-decrescente (o esforço cai, o ganho fica): a meta não volta
// para baixo da task no meio do caminho. No TREINO POR CRAFT ela pode oscilar: cada craft consome
// os insumos da mochila e a estimativa de esforço sobe de novo até a próxima coleta. Em qualquer
// caso o custo total é limitado pelo orçamento de ações por meta (brain::budget::GoalBudget, no
// live_loop): estourou 2× o esforço inicial, a meta sai pela sessão.
pub fn gear_preempts(g: &GearGoal) -> bool {
    g.gain / g.effort.max(1.0) >= GEAR_PREEMPT_RATIO
}

// Score de um candidato de gear: `preempt` se a meta preempta, senão base × min(1, gain)
// (ganho pequeno não passa por cima de Fight/Gather comuns). Sem meta → 0.
fn gear_score(base: f64, preempt: f64, goal: Option<&GearGoal>) -> f64 {
    goal.map_or(0.0, |g| if gear_preempts(g) { preempt } else { base * g.gain.min(1.0) })
}

// Cálculos caros de um tick, compartilhados por candidates() e score(): o alvo potencial
// (best_loadout por monstro + Monte Carlo) e a meta de gear (até 2 best_loadout por item).
// PERF: antes, potential_target + best_gear_goal rodavam 2x por tick (em candidates() e de
// novo em score() do candidato de gear). decide() agora calcula 1x e repassa; as funções
// públicas candidates()/score() continuam autossuficientes (calculam o próprio cache), então
// o comportamento é idêntico — só o caminho quente de decide() deixa de repetir trabalho.
struct TickCache {
    pt: Option<PotentialTarget>,
    goal: Option<GearGoal>,
    // Meta de treino de papel (slice 5); None para Fighter/Generalist.
    role: Option<RoleTrainGoal>,
    hunts: HuntTable,
    // Monstro caçado neste tick (o `pt` mira nele para o EquipLoadout vestir contra ele).
    hunting: Option<String>,
}

impl TickCache {
    fn new(s: &WorldState) -> TickCache {
        let pt = potential(s);
        let hunts = hunts_for(s);
        let goal = gear_goal(s, pt.as_ref(), &hunts);
        // Caça em andamento: a da conquista; senão a da meta de gear, mas só quando ela tem
        // preferência (senão a task e o farm de sempre mandam no equipamento). A meta é escolhida
        // com o `pt` original, então vestir-se para a caça não a muda (sem vai e volta).
        // Uma luta FIXADA pelo operador manda no equipamento: nenhuma caça de gear comum o toma.
        let pinned_fight = s.achievement.is_some_and(|a| a.pinned) && crate::brain::achieve::goal_monster(s).is_some();
        let hunting = crate::brain::achieve::hunting_monster(s, &hunts).or_else(|| {
            if pinned_fight {
                return None;
            }
            let g = goal.as_ref().filter(|g| gear_preempts(g))?;
            match gear_candidate(s, g, &hunts, true)? {
                Candidate::GearHunt { monster, .. } => Some(monster),
                _ => None,
            }
        });
        let pt = match &hunting {
            Some(m) => potential_target_excluding(s.knowledge, &s.base, s.loadout, s.gear_pool, Some(m), s.pos, s.lost_fights)
                .filter(|p| p.code == *m)
                .or(pt),
            None => pt,
        };
        TickCache { pt, goal, role: role_train_goal(s), hunts, hunting }
    }
}

// SEAM da opção C: hoje constante (menos um desempate pela ordem do perfil); no produto
// final vira custo/benefício (tempo esperado, recompensa, distância do mestre).
pub fn accept_task_score(kind: TaskKind, s: &WorldState) -> f64 {
    let idx = s.profile.task_kinds().iter().position(|k| *k == kind).unwrap_or(0);
    ACCEPT_TASK_SCORE - 0.001 * idx as f64
}

pub fn candidates(s: &WorldState) -> impl Iterator<Item = Candidate> {
    candidates_with(s, &TickCache::new(s))
}

// `cache` só é lido aqui dentro (os candidatos de gear saem prontos); o iterador devolvido
// não o empresta. `use<'s>` limita a captura ao `s` (edition 2024 capturaria `cache` também).
fn candidates_with<'s>(s: &'s WorldState, cache: &TickCache) -> impl Iterator<Item = Candidate> + use<'s> {
    let rest = Some(Candidate::Rest);
    let deposit = s.knowledge.nearest_bank(s.pos).map(|_| Candidate::Deposit);
    let gather = s.knowledge.best_gatherable(s.level, s.pos)
        .map(|(code, tile)| Candidate::Gather { code, tile });
    // Coleta do papel (pontua ROLE_GATHER_SCORE); se for a mesma da genérica, não duplica.
    let role_gather = role_gather(s).filter(|c| gather.as_ref() != Some(c));
    // Fight só se HP acima do gate E há monstro vencível conhecido.
    let fight = if hp_frac(s) >= FIGHT_HP_FLOOR {
        s.knowledge.fight_target_excluding(&s.stats, active_task_monster(s), s.pos, &lost_with_current_gear(s)).map(|(code, tile)| Candidate::Fight { code, tile })
    } else {
        None
    };

    let recipe = s.knowledge.recipe(CRAFT_TARGET);
    let deficit = recipe.map(|r| recipe_deficit(r, s.inventory)).unwrap_or_default();

    let craft = recipe
        .filter(|r| r.level <= s.level && deficit.is_empty())
        .and_then(|r| nearest_tile(s.knowledge.workshop_tiles(&r.skill), s.pos))
        .map(|tile| Candidate::Craft { code: CRAFT_TARGET.to_string(), tile });

    let withdraw = (!deficit.is_empty()
        && deficit.iter().all(|(code, missing)| {
            s.bank_items.iter().find(|b| &b.code == code).map_or(0, |b| b.quantity) >= *missing
        })
        && s.knowledge.nearest_bank(s.pos).is_some())
        .then(|| Candidate::Withdraw { items: deficit.clone() });

    // Sem task ativa: um AcceptTask por tipo do perfil (executável e com mestre conhecido).
    let accepts: Vec<Candidate> = if s.task.is_none() {
        s.profile.task_kinds().iter().copied()
            // Item só com reserva de 1 coin (para poder cancelar uma task inviável); monsters sempre.
            .filter(|k| *k != TaskKind::Items || coins(s) >= 1)
            .filter_map(|k| s.knowledge.task_master_tile(k, s.pos).map(|tile| Candidate::AcceptTask { kind: k, tile }))
            .collect()
    } else { Vec::new() };
    // Task concluída de um tipo do perfil: entregar no mestre correspondente.
    let complete = s.task.filter(|t| t.is_done())
        .and_then(|t| t.kind)
        .filter(|k| s.profile.accepts(*k))
        .and_then(|k| s.knowledge.task_master_tile(k, s.pos).map(|tile| Candidate::CompleteTask { kind: k, tile }));

    // Alvo potencial e meta de gear vêm do cache do tick (calculados 1x por decide()).
    let gear = cache.goal.as_ref().and_then(|g| gear_candidate(s, g, &cache.hunts, false));
    let equip = equip_loadout_candidate(s, cache.pt.as_ref());
    let economy = economy_candidates(s, cache.goal.as_ref(), cache.role.as_ref());
    let role_train = cache.role.as_ref().and_then(|g| role_train_candidate(s, g));
    let fulfill = my_claim(s).and_then(|r| fulfill_candidate(s, r));
    // Meta de conquista (slice 6): vazio sem meta.
    let achieve = crate::brain::achieve::achieve_candidates(s, cache.pt.as_ref(), &cache.hunts, false);
    let cancel_unbeatable = unbeatable_task_cancel(s, cache.pt.as_ref());

    // Mochila sem vaga: nada de coletar/lutar (497). Com banco, o Deposit (rampa ~1.0) já venceria;
    // isto só muda algo quando o Deposit não progride (banco cheio) ou não há banco.
    let full = s.inv_max > 0 && s.inv_count >= s.inv_max;
    rest.into_iter().chain(deposit).chain(gather).chain(fight).chain(craft).chain(withdraw)
        .chain(accepts).chain(complete).chain(equip).chain(item_task_candidates(s)).chain(gear)
        .chain(food_restock(s)).chain(economy).chain(role_gather).chain(role_train).chain(fulfill).chain(achieve).chain(cancel_unbeatable)
        .filter(move |c| !(full && needs_room(c)))
}

// Comer em vez de descansar: o que a task, o pedido que atendo ou a meta de conquista precisam
// não é comida.
// PERF: achieve_keep resolve a cadeia da meta; só no tick em que descansaria (cold path).
fn meal_step(s: &WorldState) -> Option<Step> {
    let keep = crate::brain::achieve::achieve_keep(s);
    let reserved = |code: &str| s.task.is_some_and(|t| t.code == code)
        || my_claim(s).is_some_and(|r| r.item == code)
        || keep.contains_key(code);
    food::meal(s.knowledge, s.inventory, s.level, &s.skills, s.hp, s.max_hp, reserved)
        .map(|(code, quantity)| Step::Use { code, quantity })
}

// Só o lutador, e só ferido (quem está com HP cheio não está lutando: não carrega comida à toa).
fn food_restock(s: &WorldState) -> Option<Candidate> {
    if s.profile.role() != Role::Fighter || s.hp >= s.max_hp { return None; }
    s.knowledge.nearest_bank(s.pos)?;
    food::restock(s.knowledge, s.inventory, s.bank_all, s.level, &s.skills, s.max_hp, s.inv_count, s.inv_max)
        .map(|items| Candidate::FoodRestock { items })
}

/// Pedido de cozimento que o lutador deve ter no quadro neste tick (item, qty): estoque de comida
/// pronta baixo e algum produtor capaz de cozinhar com os crus do banco. Um pedido de comida já
/// ativo é mantido (não troca de item conforme o banco muda).
pub fn food_request(s: &WorldState) -> Option<(String, i32)> {
    let b = s.board?;
    if s.profile.role() != Role::Fighter { return None; }
    if let Some(r) = b.mine.iter().find(|r| food::heal(s.knowledge, &r.item, s.level, &s.skills).is_some()) {
        return Some((r.item.clone(), r.qty));
    }
    food::cook_request(s.knowledge, s.inventory, s.bank_all, s.level, &s.skills, s.max_hp, |item, qty| {
        !b.cooldown.iter().any(|c| c == item) && b.producers.iter()
            .filter(|(n, _)| !b.skipped.iter().any(|(i, p)| i == item && p == n))
            .any(|(_, sk)| producer_effort(s.knowledge, sk, s.bank_all, item, qty, FULFILL_MAX_EFFORT_ACTIONS).is_some())
    })
}

pub fn next_step(c: &Candidate, s: &WorldState) -> Step {
    match c {
        Candidate::Gather { tile, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Rest => meal_step(s).unwrap_or(Step::Rest),
        Candidate::FoodRestock { items } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(FoodRestock) sem banco: food_restock não deveria ter emitido");
            if s.pos == bank { Step::Withdraw { items: items.clone() } } else { Step::Move { x: bank.0, y: bank.1 } }
        }
        Candidate::Deposit => {
            // Só chega aqui se candidates() viu um banco → nearest_bank é Some.
            // expect documenta a invariante: se quebrar, é bug de chamada (não input),
            // e queremos o panic barulhento em dev, não um Deposit virando Rest (que
            // livelockaria — descansar não baixa o inventário).
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(Deposit) sem banco: candidates() não deveria ter emitido Deposit");
            if s.pos == bank { deposit_step(s) } else { Step::Move { x: bank.0, y: bank.1 } }
        }
        Candidate::Fight { tile, .. } | Candidate::GearHunt { tile, .. } => {
            if s.pos == *tile { Step::Fight } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Craft { code, tile } => {
            if s.pos == *tile { Step::Craft { code: code.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::EquipLoadout { plan, .. } => equip_loadout_step(plan, s),
        Candidate::TaskGather { tile, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::TaskCraft { code, tile } => {
            if s.pos == *tile { Step::Craft { code: code.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::TradeTask { code, quantity, tile } => {
            if s.pos == *tile { Step::TradeTask { code: code.clone(), quantity: *quantity } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::CancelTask { tile } => {
            if s.pos == *tile { Step::CancelTask } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::GearCraft { code, tile } => {
            if s.pos == *tile { Step::Craft { code: code.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::GearGather { tile, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Train { action: TrainAction::Gather { tile, .. }, .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Train { action: TrainAction::Craft { item, tile }, .. } => {
            if s.pos == *tile { Step::Craft { code: item.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::GearWithdraw { items } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(GearWithdraw) sem banco: gear_withdraw não deveria ter emitido");
            if s.pos == bank { Step::Withdraw { items: items.clone() } } else { Step::Move { x: bank.0, y: bank.1 } }
        }
        Candidate::GearStage { keep } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(GearStage) sem banco: gear_withdraw não deveria ter emitido");
            if s.pos != bank { return Step::Move { x: bank.0, y: bank.1 }; }
            if keep.is_empty() { Step::Deposit } else { Step::DepositExcept { keep: keep.clone() } }
        }
        Candidate::AcceptTask { tile, .. } => {
            if s.pos == *tile { Step::AcceptTask } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::CompleteTask { tile, .. } => {
            if s.pos == *tile { Step::CompleteTask } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::Withdraw { items } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(Withdraw) sem banco: candidates() não deveria ter emitido Withdraw");
            if s.pos == bank { Step::Withdraw { items: items.clone() } } else { Step::Move { x: bank.0, y: bank.1 } }
        }
        Candidate::BuyItem { item, qty, offer } => buy_step(s, item, *qty, offer),
        Candidate::SellSurplus { plan, tile } => {
            if s.pos != *tile { return Step::Move { x: tile.0, y: tile.1 }; }
            match &plan.quote.route {
                SellRoute::Npc { .. } => Step::NpcSell { code: plan.item.clone(), quantity: plan.qty },
                SellRoute::Ge { price } => Step::GeCreateSell { code: plan.item.clone(), quantity: plan.qty, price: *price },
            }
        }
        Candidate::CancelStaleOrder { id, tile } => {
            if s.pos == *tile { Step::GeCancel { id: id.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        // Mesmo fluxo do Train da slice 3 (Move, depois Gather/Craft) e do GearWithdraw/GearStage.
        Candidate::RoleTrain { step: RoleTrainStep::Act(TrainAction::Gather { tile, .. }), .. } => {
            if s.pos == *tile { Step::Gather } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::RoleTrain { step: RoleTrainStep::Act(TrainAction::Craft { item, tile }), .. } => {
            if s.pos == *tile { Step::Craft { code: item.clone() } } else { Step::Move { x: tile.0, y: tile.1 } }
        }
        Candidate::RoleTrain { step: RoleTrainStep::Withdraw(items), .. } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(RoleTrain/Withdraw) sem banco: role_train_candidate não deveria ter emitido");
            if s.pos == bank { Step::Withdraw { items: items.clone() } } else { Step::Move { x: bank.0, y: bank.1 } }
        }
        Candidate::RoleTrain { step: RoleTrainStep::Stage(keep), .. } => {
            let bank = s.knowledge.nearest_bank(s.pos)
                .expect("next_step(RoleTrain/Stage) sem banco: role_train_candidate não deveria ter emitido");
            if s.pos != bank { return Step::Move { x: bank.0, y: bank.1 }; }
            if keep.is_empty() { Step::Deposit } else { Step::DepositExcept { keep: keep.clone() } }
        }
        Candidate::FulfillRequest { step, item, .. } => fulfill_step(s, step, item),
        Candidate::Achieve { step } => achieve_step(s, step),
    }
}

// Passo concreto de uma compra (gear ou meta de conquista). Ouro na mão curto: primeiro o banco,
// sacar EXATAMENTE a falta (as vendas do GE caem no banco). Nunca mais que o banco tem (gold −
// hand_gold = banco conhecido).
fn buy_step(s: &WorldState, item: &str, qty: i32, offer: &BuyOffer) -> Step {
    let need = withdraw_needed(s.hand_gold, offer.unit_price.saturating_mul(qty)).min((s.gold - s.hand_gold).max(0));
    if need > 0 && let Some(bank) = s.knowledge.nearest_bank(s.pos) {
        return if s.pos == bank { Step::WithdrawGold { quantity: need } } else { Step::Move { x: bank.0, y: bank.1 } };
    }
    if s.pos != offer.tile { return Step::Move { x: offer.tile.0, y: offer.tile.1 }; }
    match &offer.source {
        OfferSource::Ge { order_id, .. } => Step::GeBuy { id: order_id.clone(), quantity: qty },
        OfferSource::Npc { .. } => Step::NpcBuy { code: item.to_string(), quantity: qty },
    }
}

// Passo concreto da meta de conquista: ir ao tile e agir (banco para saque/staging; o uso é onde
// estiver).
fn achieve_step(s: &WorldState, step: &crate::brain::achieve::AchieveStep) -> Step {
    use crate::brain::achieve::AchieveStep as A;
    let at = |tile: &(i32, i32), then: Step| if s.pos == *tile { then } else { Step::Move { x: tile.0, y: tile.1 } };
    let bank = || s.knowledge.nearest_bank(s.pos)
        .expect("next_step(Achieve) com saque/staging sem banco: achieve não deveria ter emitido");
    match step {
        A::Fight { tile, .. } => at(tile, Step::Fight),
        A::Gather { tile, .. } | A::Train { action: TrainAction::Gather { tile, .. }, .. } => at(tile, Step::Gather),
        A::Craft { item, tile } | A::Train { action: TrainAction::Craft { item, tile }, .. } => at(tile, Step::Craft { code: item.clone() }),
        A::Withdraw(items) => at(&bank(), Step::Withdraw { items: items.clone() }),
        A::Stage(keep) => at(&bank(), if keep.is_empty() { Step::Deposit } else { Step::DepositExcept { keep: keep.clone() } }),
        A::Use { item, qty } => Step::Use { code: item.clone(), quantity: *qty },
        A::Recycle { item, qty, tile } => at(tile, Step::Recycle { code: item.clone(), quantity: *qty }),
        A::Buy { item, qty, offer } => buy_step(s, item, *qty, offer),
        A::Sell { item, qty, tile } => at(tile, Step::NpcSell { code: item.clone(), quantity: *qty }),
    }
}

// Passo concreto do atendimento: igual ao gear; o depósito leva SÓ o produto (DepositExcept com
// todo o resto do inventário no keep) — o keep-set do Deposit normal nunca o segura.
fn fulfill_step(s: &WorldState, step: &FulfillStep, product: &str) -> Step {
    let at = |tile: &(i32, i32), then: Step| if s.pos == *tile { then } else { Step::Move { x: tile.0, y: tile.1 } };
    let bank = || s.knowledge.nearest_bank(s.pos)
        .expect("next_step(FulfillRequest) sem banco: fulfill_candidate não deveria ter emitido");
    match step {
        FulfillStep::Gather { tile, .. } => at(tile, Step::Gather),
        FulfillStep::Craft { item, tile } => at(tile, Step::Craft { code: item.clone() }),
        FulfillStep::Withdraw(items) => at(&bank(), Step::Withdraw { items: items.clone() }),
        FulfillStep::Stage(keep) => at(&bank(), if keep.is_empty() { Step::Deposit } else { Step::DepositExcept { keep: keep.clone() } }),
        FulfillStep::Deposit => {
            let mut keep: std::collections::BTreeMap<String, i32> = std::collections::BTreeMap::new();
            for x in s.inventory.iter().filter(|x| x.quantity > 0 && x.code != product) {
                *keep.entry(x.code.clone()).or_default() += x.quantity;
            }
            at(&bank(), if keep.is_empty() { Step::Deposit } else { Step::DepositExcept { keep: keep.into_iter().collect() } })
        }
    }
}

// Código idiomático: Utilização do Match ao invés de múltiplos 'if let'.
pub fn score(c: &Candidate, s: &WorldState) -> f64 {
    // Só o candidato de gear precisa da meta (cara); os outros não pagam por ela.
    // PERF: TickCache::new extra só para candidatos de gear; decide() não passa por aqui (usa o
    // cache do tick via score_with).
    let goal = match c {
        Candidate::GearCraft { .. } | Candidate::GearGather { .. } | Candidate::GearWithdraw { .. }
        | Candidate::Train { .. } | Candidate::GearStage { .. } | Candidate::BuyItem { .. } | Candidate::GearHunt { .. } => TickCache::new(s).goal,
        _ => None,
    };
    score_with(c, s, goal.as_ref())
}

// `gear` = meta de gear do tick (None = sem meta); só lida pelos candidatos de gear.
fn score_with(c: &Candidate, s: &WorldState, gear: Option<&GearGoal>) -> f64 {
    match c {
        Candidate::Gather { code, .. } => if is_role_resource(s, code) { ROLE_GATHER_SCORE } else { GATHER_SCORE },
        Candidate::Rest => {
            let urgency = ramp_below(hp_frac(s), REST_HP);
            // A caça também descansa para lutar. PERF: o cache é refeito só quando o HP está
            // incompleto (único caso em que o descanso-para-lutar pode valer).
            let hunting = (s.hp < s.max_hp).then(|| TickCache::new(s).hunting).flatten();
            if fight_blocked_by_hp(s, hunting.as_deref()) { urgency.max(REST_TO_FIGHT_SCORE) } else { urgency }
        }
        Candidate::Deposit => if deposit_can_progress(s) { ramp_above(fullness(s), DEPOSIT_FULL) } else { 0.0 },
        Candidate::Fight { code, .. } => {
            // Luta que avança a task ativa vale mais que uma luta comum.
            if active_task_monster(s) == Some(code.as_str()) { TASK_FIGHT_SCORE } else { FIGHT_SCORE }
        }
        Candidate::Craft { .. } => CRAFT_SCORE,
        Candidate::FoodRestock { .. } => FOOD_RESTOCK_SCORE,
        Candidate::Withdraw { .. } => WITHDRAW_SCORE,
        Candidate::AcceptTask { kind, .. } => accept_task_score(*kind, s),
        Candidate::CompleteTask { .. } => COMPLETE_TASK_SCORE,
        Candidate::EquipLoadout { .. } => EQUIP_LOADOUT_SCORE,
        Candidate::TaskGather { .. } => TASK_GATHER_SCORE,
        Candidate::TaskCraft { .. } => TASK_CRAFT_SCORE,
        Candidate::TradeTask { .. } => TRADE_TASK_SCORE,
        Candidate::CancelTask { .. } => CANCEL_TASK_SCORE,
        Candidate::GearCraft { .. } => gear_score(GEAR_CRAFT_SCORE, PREEMPT_CRAFT, gear),
        Candidate::GearGather { .. } | Candidate::GearHunt { .. } => gear_score(GEAR_GATHER_SCORE, PREEMPT_GATHER, gear),
        // GearStage é o pré-requisito do saque: mesmo peso.
        Candidate::GearWithdraw { .. } | Candidate::GearStage { .. } => gear_score(GEAR_WITHDRAW_SCORE, PREEMPT_WITHDRAW, gear),
        // Train sempre serve a meta de gear do tick (só nasce de gear_candidate).
        Candidate::Train { .. } => gear_score(TRAIN_SCORE, PREEMPT_TRAIN, gear),
        // A compra serve a meta de gear do tick (só nasce de gear_candidate): mesmo regime dela.
        Candidate::BuyItem { .. } => gear_score(GEAR_BUY_SCORE, PREEMPT_BUY, gear),
        Candidate::SellSurplus { plan, .. } => {
            let value = plan.unit_price() as i64 * plan.qty as i64;
            if fullness(s) >= SELL_ACTIVE_FULL || value >= SELL_VALUE_URGENT as i64 { SELL_SCORE_ACTIVE } else { SELL_SCORE }
        }
        Candidate::CancelStaleOrder { .. } => CANCEL_ORDER_SCORE,
        // Constante: a meta de papel não depende de ganho (só nasce dentro do teto de esforço).
        Candidate::RoleTrain { .. } => ROLE_TRAIN_SCORE,
        Candidate::FulfillRequest { request_id, .. } => {
            let for_fighter = s.board.is_some_and(|b| b.claim.iter().chain(&b.open).any(|r| r.id == *request_id && r.for_fighter));
            if for_fighter { FULFILL_FIGHTER_SCORE } else { FULFILL_SCORE }
        }
        Candidate::Achieve { .. } => {
            if s.achievement.is_some_and(|g| g.pinned) {
                PINNED_ACHIEVEMENT_SCORE
            } else {
                ACHIEVEMENT_SCORE
            }
        }
    }
}

// Código idiomático: Remoção de laços manuais e controle de estado mutável (for mut...).
pub fn decide(s: &WorldState) -> Option<Candidate> {
    // Cache do tick: potencial + meta de gear calculados UMA vez (ver TickCache).
    let cache = TickCache::new(s);
    pick(candidates_with(s, &cache).map(|c| (score_with(&c, s, cache.goal.as_ref()), c)))
}

// A escolha: maior score > 0; empate → prioridade de desempate (entre iguais, o último).
fn pick(scored: impl Iterator<Item = (f64, Candidate)>) -> Option<Candidate> {
    scored
        .filter(|(s_score, _)| *s_score > 0.0) // descarta scores nulos ou negativos
        .max_by(by_preference)
        .map(|(_, candidate)| candidate)
}

fn by_preference((score_a, cand_a): &(f64, Candidate), (score_b, cand_b): &(f64, Candidate)) -> std::cmp::Ordering {
    // total_cmp compara f64 perfeitamente sem risco de quebrar com NaN
    score_a.total_cmp(score_b)
        // then_with aplica o desempate automático se os scores forem exatamente iguais
        .then_with(|| cand_a.tiebreak_priority().cmp(&cand_b.tiebreak_priority()))
}

/// A decisão com tudo o que foi pontuado (para a tela de Decisões).
pub struct Traced {
    pub chosen: Option<Candidate>,
    /// Da melhor para a pior; a escolhida é a primeira.
    pub scored: Vec<(f64, Candidate)>,
}

/// Como `decide` (mesma lista, mesma escolha), guardando os scores usados.
// PERF: um Vec de ~15 candidatos e um clone de cada um para a escolha; só com a telemetria ligada.
pub fn decide_traced(s: &WorldState) -> Traced {
    let cache = TickCache::new(s);
    let mut scored: Vec<(f64, Candidate)> =
        candidates_with(s, &cache).map(|c| (score_with(&c, s, cache.goal.as_ref()), c)).collect();
    let chosen = pick(scored.iter().cloned());
    scored.sort_by(|a, b| by_preference(b, a));
    // Entre empates completos `pick` fica com o último: põe a escolhida na frente.
    if let Some(at) = chosen.as_ref().and_then(|c| scored.iter().position(|(_, x)| x == c)) {
        let winner = scored.remove(at);
        scored.insert(0, winner);
    }
    Traced { chosen, scored }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CombatStats;
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};
    use crate::brain::loadout::Source;

    #[test]
    fn describe_gear_goal_explains_goal_or_absence() {
        assert_eq!(describe_gear_goal(None), "meta de gear: nenhuma");
        let g = GearGoal { item: "copper_helmet".to_string(), gain: 1.0, effort: 35.0,
            blocked_by: Some(("gearcrafting".to_string(), 2)), train: None };
        assert_eq!(describe_gear_goal(Some(&g)),
            "meta de gear: copper_helmet (ganho 1.000, esforço 35.0 ações, bloqueio gearcrafting 2, score até 0.590)");
        // 0.2 / 100 < 1/200: sem preempção, escalado (0.545 × 0.2).
        let g = GearGoal { gain: 0.2, effort: 100.0, blocked_by: None, ..g };
        assert_eq!(describe_gear_goal(Some(&g)),
            "meta de gear: copper_helmet (ganho 0.200, esforço 100.0 ações, bloqueio nenhum, score até 0.109)");
    }

    fn world() -> Knowledge {
        Knowledge::build(
            vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] }],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) }, ..Default::default() },
                MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }) }, ..Default::default() },
                MapTile { x: 3, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "chicken".to_string() }) }, ..Default::default() },
            ],
            vec![crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
                code: "chicken".to_string(), name: "Chicken".to_string(), level: 1, hp: 30,
                attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
                res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
                min_gold: 0, max_gold: 5, drops: vec![],
            }],
            vec![],
        )
    }

    // Perfil padrão (monsters) com vida 'static: vaza 1 alocação por chamada — só em teste.
    fn prof() -> &'static CharacterProfile { Box::leak(Box::new(CharacterProfile::default())) }
    // Sem gear vestido / pool vazio, com vida 'static (mesmo truque do prof()).
    fn no_gear() -> &'static Loadout { Box::leak(Box::new(Loadout::default())) }
    fn no_pool() -> &'static GearPool { Box::leak(Box::new(GearPool::default())) }

    fn state<'a>(k: &'a Knowledge, hp: i32, inv_count: u32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState { hp, max_hp: 100, level: 1, pos, inv_count, inv_max: 100, stats: CombatStats::default(), knowledge: k, inventory: &[], bank_items: &[], bank_all: &[], task: None, profile: prof(), loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(), skills: Default::default(), market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false }
    }

    // Helper que arma o personagem com stats vencedores (50 fogo, 100 HP).
    fn armed_state<'a>(k: &'a Knowledge, hp: i32, pos: (i32, i32)) -> WorldState<'a> {
        WorldState {
            hp, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: crate::models::CombatStats { attack: [50, 0, 0, 0], res: [0; 4], hp, ..Default::default() },
            knowledge: k, inventory: &[], bank_items: &[], bank_all: &[], task: None, profile: prof(), loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(), skills: Default::default(),
            market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false,
        }
    }

    fn craft_world() -> Knowledge {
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

    fn inv(slots: &[(&str, i32)]) -> Vec<crate::models::InventorySlot> {
        slots.iter().enumerate().map(|(i, (code, qty))| crate::models::InventorySlot {
            slot: i as i32, code: code.to_string(), quantity: *qty,
        }).collect()
    }

    fn state_with_inv<'a>(
        k: &'a Knowledge, pos: (i32, i32),
        inventory: &'a [crate::models::InventorySlot], bank_items: &'a [crate::models::ItemStack],
    ) -> WorldState<'a> {
        WorldState {
            hp: 100, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: CombatStats::default(), knowledge: k, inventory, bank_items, bank_all: &[], task: None, profile: prof(), loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(), skills: Default::default(),
            market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false,
        }
    }

    // ---------------- Comida: comer no lugar de descansar, restoque e cozimento ----------------
    fn food_world() -> Knowledge {
        let apple = crate::world::models::Item { code: "apple".into(), name: "Apple".into(), level: 1,
            type_: "consumable".into(), subtype: "food".into(), craft: None,
            effects: vec![crate::world::models::Effect { code: "heal".into(), value: 50 }], conditions: vec![] };
        Knowledge::build(vec![], vec![MapTile { x: 5, y: 5, interactions: MapInteractions { content: Some(MapContent { type_: "bank".into(), code: "bank".into() }) }, ..Default::default() }],
            vec![], vec![apple])
    }
    fn fighter() -> &'static CharacterProfile {
        static P: std::sync::OnceLock<CharacterProfile> = std::sync::OnceLock::new();
        P.get_or_init(|| CharacterProfile::for_role(crate::brain::profile::Role::Fighter))
    }

    #[test]
    fn rest_eats_carried_food_instead() {
        let k = food_world();
        let apples = inv(&[("apple", 10)]);
        let mut s = state(&k, 20, 10, (0, 0));
        assert_eq!(next_step(&Candidate::Rest, &s), Step::Rest, "sem comida: descansa");
        s.inventory = &apples;
        assert_eq!(next_step(&Candidate::Rest, &s), Step::Use { code: "apple".into(), quantity: 2 });
        // O item da task é para entregar, não para comer.
        s.task = Some(ActiveTask { kind: Some(TaskKind::Items), code: "apple", progress: 0, total: 10 });
        assert_eq!(next_step(&Candidate::Rest, &s), Step::Rest);
    }

    #[test]
    fn hurt_fighter_without_food_fetches_it_from_the_bank() {
        let k = food_world();
        let bank = vec![ItemStack { code: "apple".into(), quantity: 400 }];
        let mut s = state(&k, 60, 0, (0, 0));
        s.profile = fighter();
        s.bank_all = &bank;
        let c = Candidate::FoodRestock { items: vec![("apple".into(), 30)] };
        assert_eq!(decide(&s), Some(c.clone()));
        assert_eq!(next_step(&c, &s), Step::Move { x: 5, y: 5 });
        s.pos = (5, 5);
        assert_eq!(next_step(&c, &s), Step::Withdraw { items: vec![("apple".into(), 30)] });
        s.hp = 100;
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::FoodRestock { .. })), "HP cheio: não está lutando");
        s.hp = 60;
        s.profile = prof();
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::FoodRestock { .. })), "só o lutador");
    }

    #[test]
    fn fighter_deposit_keeps_its_food() {
        let k = food_world();
        let bag = inv(&[("apple", 20), ("feather", 60)]);
        let mut s = state(&k, 100, 80, (5, 5));
        s.inventory = &bag;
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::Deposit);
        s.profile = fighter();
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::DepositExcept { keep: vec![("apple".into(), 20)] });
    }

    #[test]
    fn fighter_asks_a_producer_to_cook_when_food_runs_low() {
        let cooked = crate::world::models::Item { code: "cooked_chicken".into(), name: "c".into(), level: 1,
            type_: "consumable".into(), subtype: "food".into(),
            craft: Some(crate::world::models::CraftInfo { skill: "cooking".into(), level: 1, quantity: 1,
                items: vec![crate::world::models::RecipeItem { code: "raw_chicken".into(), quantity: 1 }] }),
            effects: vec![crate::world::models::Effect { code: "heal".into(), value: 80 }], conditions: vec![] };
        let k = Knowledge::build(vec![], vec![MapTile { x: 1, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "workshop".into(), code: "cooking".into() }) }, ..Default::default() }],
            vec![], vec![cooked]);
        let raws = vec![ItemStack { code: "raw_chicken".into(), quantity: 200 }];
        let board = BoardView { producers: vec![("cook".into(), Skills { cooking: 1, ..Default::default() })], ..Default::default() };
        let mut s = state(&k, 100, 0, (0, 0));
        s.profile = fighter();
        s.bank_all = &raws;
        assert_eq!(food_request(&s), None, "sem quadro");
        s.board = Some(&board);
        assert_eq!(food_request(&s), Some(("cooked_chicken".into(), 50)));
        s.profile = prof();
        assert_eq!(food_request(&s), None, "só o lutador pede");
    }

    #[test]
    fn recipe_deficit_empty_when_inventory_covers_recipe() {
        let k = craft_world();
        let recipe = k.recipe("copper_dagger").unwrap();
        let inventory = inv(&[("copper_bar", 6)]);
        assert_eq!(recipe_deficit(recipe, &inventory), vec![]);
    }

    #[test]
    fn recipe_deficit_lists_missing_quantity_when_partially_covered() {
        let k = craft_world();
        let recipe = k.recipe("copper_dagger").unwrap();
        let inventory = inv(&[("copper_bar", 2)]);
        assert_eq!(recipe_deficit(recipe, &inventory), vec![("copper_bar".to_string(), 4)]);
    }

    #[test]
    fn recipe_deficit_is_full_recipe_when_inventory_empty() {
        let k = craft_world();
        let recipe = k.recipe("copper_dagger").unwrap();
        assert_eq!(recipe_deficit(recipe, &[]), vec![("copper_bar".to_string(), 6)]);
    }

    #[test]
    fn score_gather_is_constant_baseline() {
        let k = world();
        let s = state(&k, 100, 0, (0, 0));
        let g = Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) };
        assert!((score(&g, &s) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn score_rest_crosses_baseline_at_35_percent_hp() {
        let k = world();
        assert!((score(&Candidate::Rest, &state(&k, 35, 0, (0, 0))) - 0.5).abs() < 1e-9);
        assert!(score(&Candidate::Rest, &state(&k, 20, 0, (0, 0))) > 0.5);
        assert!(score(&Candidate::Rest, &state(&k, 90, 0, (0, 0))) < 0.5);
    }

    #[test]
    fn score_deposit_crosses_baseline_at_80_percent_full() {
        let k = world();
        assert!((score(&Candidate::Deposit, &state(&k, 100, 80, (0, 0))) - 0.5).abs() < 1e-9);
        assert!(score(&Candidate::Deposit, &state(&k, 100, 95, (0, 0))) > 0.5);
        assert!(score(&Candidate::Deposit, &state(&k, 100, 10, (0, 0))) < 0.5);
    }

    #[test]
    fn decide_gathers_when_healthy_and_empty() {
        let k = world();
        let s = state(&k, 90, 10, (0, 0)); 
        assert_eq!(decide(&s), Some(Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) }));
    }

    #[test]
    fn decide_rests_when_hp_below_threshold() {
        let k = world();
        let s = state(&k, 20, 10, (0, 0)); 
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_deposits_when_full() {
        let k = world();
        let s = state(&k, 90, 90, (0, 0)); 
        assert_eq!(decide(&s), Some(Candidate::Deposit));
    }

    #[test]
    fn decide_picks_more_extreme_when_both_urgent() {
        let k = world();
        let s = state(&k, 20, 95, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Deposit));
    }

    #[test]
    fn decide_tiebreak_prefers_rest_over_deposit_over_gather() {
        let k = world();
        let s = state(&k, 35, 80, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_none_when_idle() {
        let k = world();
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, stats: CombatStats::default(), knowledge: &k, inventory: &[], bank_items: &[], bank_all: &[], task: None, profile: prof(), loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(), skills: Default::default(), market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false };
        assert_eq!(decide(&s), None);
    }

    #[test]
    fn candidates_includes_gather_when_reachable() {
        let k = world();
        let s = state(&k, 100, 0, (0, 0));
        let cs: Vec<_> = candidates(&s).collect(); // Coleta necessária agora pois usamos Iterators
        assert!(cs.iter().any(|c| matches!(c, Candidate::Gather { .. })));
        assert!(cs.contains(&Candidate::Rest));
        assert!(cs.contains(&Candidate::Deposit)); 
    }

    #[test]
    fn candidates_omits_gather_when_level_too_low() {
        let k = world();
        let s = WorldState { hp: 100, max_hp: 100, level: 0, pos: (0, 0), inv_count: 0, inv_max: 100, stats: CombatStats::default(), knowledge: &k, inventory: &[], bank_items: &[], bank_all: &[], task: None, profile: prof(), loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(), skills: Default::default(), market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false };
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Gather { .. })));
    }

    #[test]
    fn next_step_gather_moves_then_gathers() {
        let k = world();
        let g = Candidate::Gather { code: "copper_rocks".to_string(), tile: (2, 0) };
        assert_eq!(next_step(&g, &state(&k, 100, 0, (0, 0))), Step::Move { x: 2, y: 0 });
        assert_eq!(next_step(&g, &state(&k, 100, 0, (2, 0))), Step::Gather);
    }

    #[test]
    fn next_step_rest_is_rest() {
        let k = world();
        assert_eq!(next_step(&Candidate::Rest, &state(&k, 50, 0, (0, 0))), Step::Rest);
    }

    #[test]
    fn next_step_deposit_moves_to_bank_then_deposits() {
        let k = world();
        assert_eq!(next_step(&Candidate::Deposit, &state(&k, 100, 90, (0, 0))), Step::Move { x: 5, y: 5 });
        assert_eq!(next_step(&Candidate::Deposit, &state(&k, 100, 90, (5, 5))), Step::Deposit);
    }

    #[test]
    fn candidates_includes_fight_when_armed_and_healthy() {
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn candidates_omits_fight_when_hp_below_floor() {
        // HP 40% < FIGHT_HP_FLOOR (50%): o gate de segurança remove Fight do pool,
        // mesmo com stats vencedores e monstro conhecido.
        let k = world();
        let s = armed_state(&k, 40, (0, 0));
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn decide_rests_to_fight_when_fight_is_blocked_only_by_hp() {
        // HP 40% (acima de REST_HP=35%, abaixo do piso de luta): antes coletava; agora descansa.
        let k = world();
        let s = armed_state(&k, 40, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn no_rest_to_fight_when_there_is_nothing_to_fight() {
        // Sem stats vencedores a luta nunca é viável: HP 40% não força Rest, coleta como antes.
        let k = world();
        let s = state(&k, 40, 10, (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Gather { .. })));
    }

    #[test]
    fn no_rest_to_fight_at_full_hp() {
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Fight { .. })));
    }

    #[test]
    fn candidates_omits_fight_without_winning_stats() {
        // stats default (0) → best_fightable é None → sem Fight, mesmo com HP cheio.
        let k = world();
        let s = state(&k, 100, 0, (0, 0)); // state() usa CombatStats::default()
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn score_fight_is_baseline() {
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        let f = Candidate::Fight { code: "chicken".to_string(), tile: (3, 0) };
        assert!((score(&f, &s) - FIGHT_SCORE).abs() < 1e-9);
    }

    #[test]
    fn next_step_fight_moves_then_fights() {
        let k = world();
        let f = Candidate::Fight { code: "chicken".to_string(), tile: (3, 0) };
        assert_eq!(next_step(&f, &armed_state(&k, 100, (0, 0))), Step::Move { x: 3, y: 0 });
        assert_eq!(next_step(&f, &armed_state(&k, 100, (3, 0))), Step::Fight);
    }

    #[test]
    fn decide_rests_below_rest_threshold_even_with_fight_available() {
        // HP 20% < REST_HP (35%): Rest pontua > baseline e vence Fight/Gather.
        // Prova o "life-first": a recuperação emerge da própria argmax.
        let k = world();
        let s = armed_state(&k, 20, (0, 0));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn decide_prefers_fight_over_gather_on_exact_tie() {
        // FIGHT_SCORE == GATHER_SCORE == 0.5; o desempate (Fight=2 > Gather=1) escolhe Fight.
        let k = world();
        let s = armed_state(&k, 100, (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Fight { .. })));
    }

    #[test]
    fn candidates_includes_craft_when_materials_in_hand_and_workshop_known() {
        let k = craft_world();
        let inventory = inv(&[("copper_bar", 6)]);
        let s = state_with_inv(&k, (0, 0), &inventory, &[]);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.iter().any(|c| matches!(c, Candidate::Craft { code, .. } if code == "copper_dagger")));
    }

    #[test]
    fn candidates_omits_craft_when_materials_missing() {
        let k = craft_world();
        let s = state_with_inv(&k, (0, 0), &[], &[]);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Craft { .. })));
    }

    #[test]
    fn candidates_omits_craft_when_workshop_unknown() {
        let item = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "weaponcrafting".to_string(), level: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_bar".to_string(), quantity: 6 }],
                quantity: 1,
            }),
        };
        let k = Knowledge::build(vec![], vec![], vec![], vec![item]); // sem tile de workshop
        let inventory = inv(&[("copper_bar", 6)]);
        let s = state_with_inv(&k, (0, 0), &inventory, &[]);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Craft { .. })));
    }

    #[test]
    fn candidates_includes_withdraw_when_bank_covers_deficit() {
        let k = craft_world();
        let bank_items = vec![crate::models::ItemStack { code: "copper_bar".to_string(), quantity: 10 }];
        let s = state_with_inv(&k, (0, 0), &[], &bank_items);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.iter().any(|c| matches!(c, Candidate::Withdraw { items } if items == &vec![("copper_bar".to_string(), 6)])));
    }

    #[test]
    fn candidates_omits_withdraw_when_bank_insufficient() {
        let k = craft_world();
        let bank_items = vec![crate::models::ItemStack { code: "copper_bar".to_string(), quantity: 2 }];
        let s = state_with_inv(&k, (0, 0), &[], &bank_items);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Withdraw { .. })));
    }

    #[test]
    fn next_step_craft_moves_then_crafts() {
        let k = craft_world();
        let c = Candidate::Craft { code: "copper_dagger".to_string(), tile: (7, 7) };
        let inventory = inv(&[("copper_bar", 6)]);
        assert_eq!(next_step(&c, &state_with_inv(&k, (0, 0), &inventory, &[])), Step::Move { x: 7, y: 7 });
        assert_eq!(next_step(&c, &state_with_inv(&k, (7, 7), &inventory, &[])), Step::Craft { code: "copper_dagger".to_string() });
    }

    #[test]
    fn next_step_withdraw_moves_then_withdraws() {
        let k = craft_world();
        let items = vec![("copper_bar".to_string(), 6)];
        let c = Candidate::Withdraw { items: items.clone() };
        assert_eq!(next_step(&c, &state_with_inv(&k, (0, 0), &[], &[])), Step::Move { x: 5, y: 5 });
        assert_eq!(next_step(&c, &state_with_inv(&k, (5, 5), &[], &[])), Step::Withdraw { items });
    }

    #[test]
    fn score_craft_and_withdraw_are_fixed_baseline() {
        let k = craft_world();
        let s = state_with_inv(&k, (0, 0), &[], &[]);
        let craft = Candidate::Craft { code: "copper_dagger".to_string(), tile: (7, 7) };
        let withdraw = Candidate::Withdraw { items: vec![("copper_bar".to_string(), 6)] };
        assert!((score(&craft, &s) - CRAFT_SCORE).abs() < 1e-9);
        assert!((score(&withdraw, &s) - WITHDRAW_SCORE).abs() < 1e-9);
    }

    #[test]
    fn decide_prefers_craft_over_gather_rest_deposit_fight() {
        // CRAFT_SCORE (0.6) > GATHER_SCORE/FIGHT_SCORE (0.5) e > Rest/Deposit
        // filtrados a 0 neste estado — craft_world() não tem recurso/monstro
        // indexado, então só Craft sobra com score > 0.
        let k = craft_world();
        let inventory = inv(&[("copper_bar", 6)]);
        let s = state_with_inv(&k, (7, 7), &inventory, &[]);
        assert_eq!(decide(&s), Some(Candidate::Craft { code: "copper_dagger".to_string(), tile: (7, 7) }));
    }

    // --- Tasks (spec 2026-11-15) ---
    fn task_world() -> Knowledge {
        let mut k_tiles = vec![
            MapTile { x: 1, y: 2, interactions: MapInteractions { content: Some(MapContent { type_: "tasks_master".to_string(), code: "monsters".to_string() }) }, ..Default::default() },
            MapTile { x: 0, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "chicken".to_string() }) }, ..Default::default() },
            MapTile { x: 7, y: 7, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "wolf".to_string() }) }, ..Default::default() },
        ];
        k_tiles.push(MapTile { x: 4, y: 13, interactions: MapInteractions { content: Some(MapContent { type_: "tasks_master".to_string(), code: "items".to_string() }) }, ..Default::default() });
        let mon = |code: &str, level: i32| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: code.to_string(), name: code.to_string(), level, hp: 30,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        };
        Knowledge::build(vec![], k_tiles, vec![mon("chicken", 1), mon("wolf", 5)], vec![])
    }

    fn task_state<'a>(k: &'a Knowledge, hp: i32, pos: (i32, i32), task: Option<ActiveTask<'a>>, profile: &'a CharacterProfile) -> WorldState<'a> {
        WorldState {
            hp, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: crate::models::CombatStats { attack: [50, 0, 0, 0], res: [0; 4], hp, ..Default::default() },
            knowledge: k, inventory: &[], bank_items: &[], bank_all: &[], task, profile, loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(), skills: Default::default(),
            market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false,
        }
    }

    fn at<'a>(code: &'a str, progress: i32, total: i32) -> Option<ActiveTask<'a>> {
        Some(ActiveTask { code, kind: Some(TaskKind::Monsters), progress, total })
    }

    // --- Loadouts (spec 2026-11-15-equipment, Task 6) ---
    // Mundo de gear: chicken (nv 1, 30 HP) perto, wolf (nv 5, 100 HP) longe, banco em (5,5).
    // Ambos batem 5 earth. Base sem gear: 100 HP, 0 de ataque, iniciativa empatada (ajo antes).
    fn gi(code: &str, ty: &str, effects: &[(&str, i32)]) -> crate::world::models::Item {
        crate::world::models::Item { conditions: vec![],
            effects: effects.iter().map(|(c, v)| crate::world::models::Effect { code: (*c).into(), value: *v }).collect(),
            code: code.into(), name: code.into(), level: 1, type_: ty.into(), subtype: String::new(), craft: None,
        }
    }

    fn gear_world() -> Knowledge {
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        };
        Knowledge::build(vec![],
            vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(5, 5, "bank", "bank")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            vec![gi("wooden_stick", "weapon", &[("attack_earth", 4)]), gi("copper_dagger", "weapon", &[("attack_earth", 6)]),
                 gi("sword", "weapon", &[("attack_earth", 20)]), gi("sword_b", "weapon", &[("attack_earth", 21)]),
                 gi("helm", "helmet", &[("hp", 30)]), gi("cursed_helm", "helmet", &[("hp", -50)]),
                 gi("pot", "utility", &[("hp", 20)])])
    }

    fn worn(pairs: &[(Slot, &str)]) -> &'static Loadout {
        let mut l = Loadout::default();
        for (s, c) in pairs { l.set(*s, c.to_string()); }
        Box::leak(Box::new(l))
    }

    fn gpool(entries: &[(&str, i32, Source)]) -> &'static GearPool {
        Box::leak(Box::new(GearPool { items: entries.iter().map(|(c, q, s)| (c.to_string(), *q, *s)).collect() }))
    }

    // Estado com HP cheio e stats de combate = base + gear vestido (o que a API reportaria).
    fn gear_state<'a>(k: &'a Knowledge, loadout: &'a Loadout, pool: &'a GearPool, pos: (i32, i32)) -> WorldState<'a> {
        let g = Slot::ALL.iter().filter_map(|s| k.item(loadout.get(*s)))
            .fold(GearStats::default(), |acc, it| acc + it.gear_stats());
        let max_hp = 100 + g.hp;
        WorldState {
            hp: max_hp, max_hp, level: 1, pos, inv_count: 0, inv_max: 100,
            stats: CombatStats { attack: g.attack, res: g.res, hp: max_hp, max_hp, ..Default::default() },
            knowledge: k, inventory: &[], bank_items: &[], bank_all: &[], task: None, profile: prof(),
            loadout, gear_pool: pool, base: GearStats { hp: 100, ..Default::default() }, skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(),
            skills: Default::default(),
            market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false,
        }
    }

    fn equip_loadout(s: &WorldState) -> Option<Candidate> {
        candidates(s).find(|c| matches!(c, Candidate::EquipLoadout { .. }))
    }

    #[test]
    fn old_weapon_swap_behavior_preserved() {
        // Comportamento antigo (Candidate::Equip): adaga melhor no inventário é equipada.
        let k = gear_world();
        let s = gear_state(&k, worn(&[(Slot::Weapon, "wooden_stick")]),
            gpool(&[("wooden_stick", 1, Source::Worn), ("copper_dagger", 1, Source::Inventory)]), (0, 0));
        let c = decide(&s).unwrap();
        assert_eq!(c, Candidate::EquipLoadout {
            plan: LoadoutPlan { unequip: vec![], equip: vec![(Slot::Weapon, "copper_dagger".into(), 1)], withdraw: vec![] },
            // Com a margem de 15% a adaga já torna o wolf seguro: ele passa a ser o alvo.
            target: "wolf".into(),
        });
        assert!((score(&c, &s) - EQUIP_LOADOUT_SCORE).abs() < 1e-9);
        assert_eq!(next_step(&c, &s), Step::Equip { code: "copper_dagger".into(), slot: "weapon".into(), quantity: 1 });
        // Já equipada (a velha volta ao inventário) → nada a fazer.
        let s = gear_state(&k, worn(&[(Slot::Weapon, "copper_dagger")]),
            gpool(&[("copper_dagger", 1, Source::Worn), ("wooden_stick", 1, Source::Inventory)]), (0, 0));
        assert_eq!(equip_loadout(&s), None);
    }

    #[test]
    fn fight_target_uses_potential_gear_to_pick_harder_monster() {
        // Com o graveto só o chicken é seguro; com a espada do inventário, o wolf (nível maior).
        let k = gear_world();
        let s = gear_state(&k, worn(&[(Slot::Weapon, "wooden_stick")]),
            gpool(&[("wooden_stick", 1, Source::Worn), ("sword", 1, Source::Inventory)]), (0, 0));
        let cs: Vec<_> = candidates(&s).collect();
        assert!(cs.contains(&Candidate::Fight { code: "chicken".into(), tile: (3, 0) }), "Fight usa o gear ATUAL");
        assert!(cs.iter().any(|c| matches!(c, Candidate::EquipLoadout { target, .. } if target == "wolf")));
        assert!(matches!(decide(&s), Some(Candidate::EquipLoadout { .. })), "equipa antes de lutar");
        // Depois de vestir a espada: luta o wolf, sem nova troca.
        let s = gear_state(&k, worn(&[(Slot::Weapon, "sword")]),
            gpool(&[("sword", 1, Source::Worn), ("wooden_stick", 1, Source::Inventory)]), (0, 0));
        assert_eq!(equip_loadout(&s), None);
        assert_eq!(decide(&s), Some(Candidate::Fight { code: "wolf".into(), tile: (7, 7) }));
    }

    #[test]
    fn equip_loadout_emitted_when_better_gear_in_inventory() {
        let k = gear_world();
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("sword", 1, Source::Inventory), ("helm", 1, Source::Inventory)]);
        let s = gear_state(&k, worn(&[(Slot::Weapon, "wooden_stick")]), pool, (0, 0));
        let Some(Candidate::EquipLoadout { plan, target }) = equip_loadout(&s) else { panic!("sem EquipLoadout") };
        assert_eq!(target, "wolf");
        assert_eq!(plan.equip, vec![(Slot::Weapon, "sword".to_string(), 1), (Slot::Helmet, "helm".to_string(), 1)]);
        assert!(plan.withdraw.is_empty() && plan.unequip.is_empty());
        let c = equip_loadout(&s).unwrap();
        assert_eq!(next_step(&c, &s), Step::Equip { code: "sword".into(), slot: "weapon".into(), quantity: 1 });
        // Sem estado: no tick seguinte (espada já vestida) o plano recalculado pede só o elmo.
        let s = gear_state(&k, worn(&[(Slot::Weapon, "sword")]),
            gpool(&[("sword", 1, Source::Worn), ("wooden_stick", 1, Source::Inventory), ("helm", 1, Source::Inventory)]), (0, 0));
        let c = equip_loadout(&s).expect("ainda falta o elmo");
        assert_eq!(next_step(&c, &s), Step::Equip { code: "helm".into(), slot: "helmet".into(), quantity: 1 });
    }

    #[test]
    fn equip_loadout_withdraws_from_bank_first() {
        let k = gear_world();
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("sword", 1, Source::Bank)]);
        let l = worn(&[(Slot::Weapon, "wooden_stick")]);
        let c = equip_loadout(&gear_state(&k, l, pool, (0, 0))).expect("EquipLoadout com saque");
        let Candidate::EquipLoadout { plan, .. } = &c else { unreachable!() };
        assert_eq!(plan.withdraw, vec![("sword".to_string(), 1)]);
        assert_eq!(next_step(&c, &gear_state(&k, l, pool, (0, 0))), Step::Move { x: 5, y: 5 });
        assert_eq!(next_step(&c, &gear_state(&k, l, pool, (5, 5))), Step::Withdraw { items: vec![("sword".to_string(), 1)] });
    }

    #[test]
    fn equip_loadout_not_emitted_when_no_gain() {
        // sword_b (21) mata o wolf nos mesmos 5 golpes que sword (20): histerese segura a troca.
        let k = gear_world();
        let s = gear_state(&k, worn(&[(Slot::Weapon, "sword")]),
            gpool(&[("sword", 1, Source::Worn), ("sword_b", 1, Source::Inventory)]), (0, 0));
        assert_eq!(equip_loadout(&s), None);
    }

    #[test]
    fn unequip_only_when_inventory_has_room() {
        // Elmo amaldiçoado (-50 HP): o melhor loadout esvazia o slot → Unequip, mas só com espaço.
        let k = gear_world();
        let l = worn(&[(Slot::Weapon, "wooden_stick"), (Slot::Helmet, "cursed_helm")]);
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("cursed_helm", 1, Source::Worn)]);
        let s = gear_state(&k, l, pool, (0, 0));
        let c = equip_loadout(&s).expect("deveria tirar o elmo");
        assert_eq!(next_step(&c, &s), Step::Unequip { slot: "helmet".into(), quantity: 1 });
        let mut full = gear_state(&k, l, pool, (0, 0));
        full.inv_count = full.inv_max;
        assert_eq!(equip_loadout(&full), None, "inventário cheio: unequip não cabe");
    }

    #[test]
    fn swap_equip_waits_for_room_for_the_old_item() {
        // Ao vivo (Task 9): com o inventário cheio (108/108), `equip apprentice_gloves weapon`
        // com wooden_staff vestido → 497 "inventory is full", mesmo a troca sendo neutra em
        // quantidade. Trocar exige espaço para o item que sai do slot.
        let k = gear_world();
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("sword", 1, Source::Inventory)]);
        let l = worn(&[(Slot::Weapon, "wooden_stick")]);
        let mut full = gear_state(&k, l, pool, (0, 0));
        full.inv_count = full.inv_max;
        assert_eq!(equip_loadout(&full), None, "troca sem espaço para o item antigo daria 497");
        let mut room = gear_state(&k, l, pool, (0, 0));
        room.inv_count = room.inv_max - 1;
        let c = equip_loadout(&room).expect("com 1 vaga a troca cabe");
        assert_eq!(next_step(&c, &room), Step::Equip { code: "sword".into(), slot: "weapon".into(), quantity: 1 });
    }

    #[test]
    fn full_inventory_equips_nothing() {
        // Plano com troca de arma + elmo em slot vazio. Com o inventário 100% cheio a API
        // devolveu 497 a todo equip tentado ao vivo (inclusive de item que nem estava no
        // inventário: a checagem de espaço vem antes). Conservador: cheio → nenhum equip.
        let k = gear_world();
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("sword", 1, Source::Inventory), ("helm", 1, Source::Inventory)]);
        let l = worn(&[(Slot::Weapon, "wooden_stick")]);
        let mut full = gear_state(&k, l, pool, (0, 0));
        full.inv_count = full.inv_max;
        assert_eq!(equip_loadout(&full), None);
        // 1 vaga: a troca cabe e vem primeiro (ordem do plano).
        let mut one = gear_state(&k, l, pool, (0, 0));
        one.inv_count = one.inv_max - 1;
        assert_eq!(next_step(&equip_loadout(&one).unwrap(), &one), Step::Equip { code: "sword".into(), slot: "weapon".into(), quantity: 1 });
    }

    #[test]
    fn withdraw_utility_stack_is_capped_to_free_space() {
        // 100 poções no banco, inventário 60/100: só cabem 15 (teto 75% < DEPOSIT_FULL).
        let k = gear_world();
        let l = worn(&[(Slot::Weapon, "wooden_stick")]);
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("pot", 100, Source::Bank)]);
        let mut s = gear_state(&k, l, pool, (5, 5));
        s.inv_count = 60;
        let Some(Candidate::EquipLoadout { plan, .. }) = equip_loadout(&s) else { panic!("sem EquipLoadout") };
        assert_eq!(plan.withdraw, vec![("pot".to_string(), 15)]);
        assert_eq!(plan.equip, vec![(Slot::Utility1, "pot".to_string(), 15)], "equip casa com o que foi sacado");
        assert_eq!(next_step(&equip_loadout(&s).unwrap(), &s), Step::Withdraw { items: vec![("pot".to_string(), 15)] });
    }

    #[test]
    fn no_withdraw_when_nothing_fits() {
        let k = gear_world();
        let mut s = gear_state(&k, worn(&[(Slot::Weapon, "wooden_stick")]),
            gpool(&[("wooden_stick", 1, Source::Worn), ("sword", 1, Source::Bank)]), (5, 5));
        s.inv_count = 75; // 75% = teto: nem 1 unidade cabe
        assert_eq!(equip_loadout(&s), None);
    }

    #[test]
    fn deposit_does_not_undo_gear_withdraw_next_tick() {
        // Tick seguinte ao saque capado (60 + 15 = 75/100): Deposit pontua abaixo do
        // EquipLoadout, que agora equipa as 15 poções (sem novo saque: nada mais cabe).
        let k = gear_world();
        let l = worn(&[(Slot::Weapon, "wooden_stick")]);
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("pot", 15, Source::Inventory), ("pot", 85, Source::Bank)]);
        let mut s = gear_state(&k, l, pool, (5, 5));
        s.inv_count = 75;
        assert!(score(&Candidate::Deposit, &s) < EQUIP_LOADOUT_SCORE);
        let c = decide(&s).unwrap();
        assert!(matches!(c, Candidate::EquipLoadout { .. }));
        assert_eq!(next_step(&c, &s), Step::Equip { code: "pot".into(), slot: "utility1".into(), quantity: 15 });
    }

    #[test]
    fn skipped_equip_is_not_offered_and_urgent_rest_still_wins() {
        let k = gear_world();
        let skip = vec![("copper_dagger".to_string(), Slot::Weapon)];
        let mut s = gear_state(&k, worn(&[(Slot::Weapon, "wooden_stick")]),
            gpool(&[("wooden_stick", 1, Source::Worn), ("copper_dagger", 1, Source::Inventory)]), (0, 0));
        s.skip_equip = &skip;
        assert_eq!(equip_loadout(&s), None);
        s.skip_equip = &[];
        s.hp = 5; // vida crítica: Rest vence o equip
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    // --- AcquireGear (Task 7) ---
    // gear_world + mina de cobre (2,0), workshop de armas (1,1) e espada(s) craftável(is)
    // com 10 copper_ore. Graveto vence só o chicken; a espada (20 earth) destrava o wolf.
    fn acquire_world(swords: &[&str]) -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        };
        let mut items = vec![gi("wooden_stick", "weapon", &[("attack_earth", 4)]), gi("copper_ore", "resource", &[])];
        for code in swords {
            let mut s = gi(code, "weapon", &[("attack_earth", 20)]);
            s.craft = Some(CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1,
                items: vec![RecipeItem { code: "copper_ore".into(), quantity: 10 }] });
            items.push(s);
        }
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(5, 5, "bank", "bank"),
                 tile(2, 0, "resource", "copper_rocks"), tile(1, 1, "workshop", "weaponcrafting")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            items,
        )
    }

    fn acquire_state<'a>(k: &'a Knowledge, inventory: &'a [InventorySlot], pool: &'a GearPool, pos: (i32, i32)) -> WorldState<'a> {
        let mut s = gear_state(k, worn(&[(Slot::Weapon, "wooden_stick")]), pool, pos);
        s.inventory = inventory;
        s.skills = Skills { mining: 1, weaponcrafting: 1, ..Default::default() };
        s
    }

    fn stick_pool() -> &'static GearPool { gpool(&[("wooden_stick", 1, Source::Worn)]) }

    fn gear_cand(s: &WorldState) -> Option<Candidate> {
        candidates(s).find(|c| matches!(c, Candidate::GearCraft { .. } | Candidate::GearGather { .. }))
    }

    #[test]
    fn gear_gather_emitted_for_missing_raw_ingredient() {
        let k = acquire_world(&["copper_sword"]);
        let few = inv(&[("copper_ore", 4)]);
        for inventory in [&[][..], &few[..]] {
            let s = acquire_state(&k, inventory, stick_pool(), (0, 0));
            let want = Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) };
            assert_eq!(gear_cand(&s), Some(want.clone()));
            // Destravar o wolf vale mais que lutar o chicken (0.5) com o graveto.
            assert_eq!(decide(&s), Some(want.clone()));
            assert_eq!(next_step(&want, &s), Step::Move { x: 2, y: 0 });
            assert_eq!(next_step(&want, &acquire_state(&k, inventory, stick_pool(), (2, 0))), Step::Gather);
        }
    }

    // ---- caça de materiais ----

    // chicken dropa pena; a espada de 3 penas destrava o wolf. "rod" é uma "arma" sem dano.
    fn hunting_world() -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32, drop: Option<&str>| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0,
            drops: drop.map(|c| DropRate { code: c.into(), rate: 1, min_quantity: 1, max_quantity: 1 }).into_iter().collect(),
        };
        let mut sword = gi("feather_sword", "weapon", &[("attack_earth", 20)]);
        sword.craft = Some(CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "feather".into(), quantity: 3 }] });
        Knowledge::build(vec![],
            vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(5, 5, "bank", "bank"),
                 tile(1, 1, "workshop", "weaponcrafting")],
            vec![mon("chicken", 1, 30, Some("feather")), mon("wolf", 5, 100, None)],
            vec![gi("wooden_stick", "weapon", &[("attack_earth", 4)]), gi("rod", "weapon", &[]), gi("feather", "resource", &[]), sword],
        )
    }

    fn hunt() -> Candidate { Candidate::GearHunt { monster: "chicken".into(), item: "feather".into(), tile: (3, 0) } }

    #[test]
    fn a_gear_goal_hunts_then_crafts_then_dresses() {
        let k = hunting_world();
        let s = acquire_state(&k, &[], stick_pool(), (0, 0));
        assert_eq!(decide(&s), Some(hunt()));
        assert_eq!(next_step(&hunt(), &s), Step::Move { x: 3, y: 0 });
        assert_eq!(next_step(&hunt(), &acquire_state(&k, &[], stick_pool(), (3, 0))), Step::Fight);
        assert!(is_gear_candidate(&hunt()));
        // Com as penas na mão: fabrica. Com a espada: veste.
        let feathers = inv(&[("feather", 3)]);
        let s = acquire_state(&k, &feathers, stick_pool(), (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::GearCraft { ref code, .. }) if code == "feather_sword"), "{:?}", decide(&s));
        let made = inv(&[("feather_sword", 1)]);
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("feather_sword", 1, Source::Inventory)]);
        assert!(matches!(decide(&acquire_state(&k, &made, pool, (0, 0))), Some(Candidate::EquipLoadout { .. })));
    }

    #[test]
    fn hunting_waits_for_hp_and_rests() {
        let k = hunting_world();
        let mut s = acquire_state(&k, &[], stick_pool(), (0, 0));
        s.hp = 40;
        s.stats.hp = 40;
        assert!(!candidates(&s).any(|c| c == hunt()));
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn dresses_for_the_hunt_first_and_does_not_flip_back() {
        let k = hunting_world();
        let pool = gpool(&[("rod", 1, Source::Worn), ("wooden_stick", 1, Source::Inventory)]);
        let held = inv(&[("wooden_stick", 1)]);
        let mut s = gear_state(&k, worn(&[(Slot::Weapon, "rod")]), pool, (0, 0));
        s.inventory = &held;
        s.skills = Skills { mining: 1, weaponcrafting: 1, ..Default::default() };
        assert!(!candidates(&s).any(|c| c == hunt()), "sem dano não se caça");
        assert!(matches!(decide(&s), Some(Candidate::EquipLoadout { ref target, .. }) if target == "chicken"), "{:?}", decide(&s));
        // Vestido o graveto: caça, sem querer trocar de volta.
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("rod", 1, Source::Inventory)]);
        let spare = inv(&[("rod", 1)]);
        let s = acquire_state(&k, &spare, pool, (0, 0));
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::EquipLoadout { .. })), "{:?}", candidates(&s).collect::<Vec<_>>());
        assert_eq!(decide(&s), Some(hunt()));
    }

    // Duas espadas, uma por elemento: o chicken (que dá a pena) resiste a fogo; o wolf e o bear
    // resistem a terra. `piece` é a peça de 3 penas.
    fn two_sword_world(piece: crate::world::models::Item) -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32, atk: i32, res_fire: i32, res_earth: i32| crate::world::models::Monster {
            critical_strike: 0, initiative: 0, effects: vec![], code: code.into(), name: code.into(), level, hp,
            attack_fire: 0, attack_earth: atk, attack_water: 0, attack_air: 0,
            res_fire, res_earth, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![],
        };
        let mut chicken = mon("chicken", 1, 30, 5, 100, 0);
        chicken.drops = vec![DropRate { code: "feather".into(), rate: 10, min_quantity: 1, max_quantity: 1 }];
        let mut piece = piece;
        piece.craft = Some(CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "feather".into(), quantity: 3 }] });
        Knowledge::build(vec![],
            vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(8, 8, "monster", "bear"),
                 tile(5, 5, "bank", "bank"), tile(1, 1, "workshop", "weaponcrafting")],
            vec![chicken, mon("wolf", 5, 60, 20, 0, 100), mon("bear", 8, 100, 30, 0, 100)],
            vec![gi("fire_sword", "weapon", &[("attack_fire", 20)]), gi("earth_sword", "weapon", &[("attack_earth", 20)]),
                 gi("feather", "resource", &[]), piece],
        )
    }

    fn two_sword_state(k: &Knowledge) -> WorldState<'_> {
        let pool = gpool(&[("fire_sword", 1, Source::Worn), ("earth_sword", 1, Source::Inventory)]);
        let mut s = gear_state(k, worn(&[(Slot::Weapon, "fire_sword")]), pool, (0, 0));
        s.inventory = Box::leak(inv(&[("earth_sword", 1)]).into_boxed_slice());
        s.skills = Skills { mining: 1, weaponcrafting: 1, ..Default::default() };
        s
    }

    // Ganho pequeno (sem preferência) não troca o equipamento para caçar; então a meta não pode
    // ficar presa numa caça que o que está vestido não faz.
    #[test]
    fn a_minor_upgrade_never_waits_on_a_hunt_it_will_not_dress_for() {
        let k = two_sword_world(gi("pad_hat", "helmet", &[("res_earth", 15)]));
        let s = two_sword_state(&k);
        let goal = current_gear_goal(&s);
        assert!(!goal.as_ref().is_some_and(gear_preempts), "pré-condição: melhoria sem preferência: {goal:?}");
        assert!(goal.is_none() || candidates(&s).any(|c| is_gear_candidate(&c)), "meta sem passo: {goal:?}");
    }

    // O operador fixou "matar wolf": uma caça de gear comum não pode tirar o equipamento da meta.
    #[test]
    fn an_ordinary_hunt_does_not_take_the_gear_from_a_pinned_fight() {
        use crate::planner::cost::WorkKind;
        let k = two_sword_world(gi("big_blade", "weapon", &[("attack_fire", 40)]));
        let goal = Box::leak(Box::new(crate::planner::rank::Goal { achievement: "a".into(), objective: 0,
            kind: WorkKind::Kill { monster: "wolf".into() }, prerequisite: None, value: 1.0, since: 0 }));
        let mut s = two_sword_state(&k);
        s.achievement = Some(crate::brain::achieve::GoalView { goal, remaining: 10, pinned: true });
        assert!(current_gear_goal(&s).is_some_and(|g| gear_preempts(&g)), "pré-condição: a lâmina destrava o bear");
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::EquipLoadout { ref target, .. } if target == "chicken")));
        assert!(matches!(decide(&s), Some(Candidate::Achieve { .. })), "{:?}", decide(&s));
    }

    // ---- rastro de decisão (tela Decisões) ----

    #[test]
    fn traced_choice_equals_decide_and_the_scored_list_is_ordered() {
        use crate::brain::trace::options;
        let hunting = hunting_world();
        let acquire = acquire_world(&["copper_sword"]);
        let empty: &[InventorySlot] = &[];
        let held = inv(&[("copper_ore", 10)]);
        let mut hurt = acquire_state(&hunting, empty, stick_pool(), (0, 0));
        (hurt.hp, hurt.stats.hp) = (20, 20);
        let states = [
            acquire_state(&hunting, empty, stick_pool(), (0, 0)),
            acquire_state(&acquire, empty, stick_pool(), (0, 0)),
            acquire_state(&acquire, &held, stick_pool(), (2, 0)),
            hurt,
        ];
        for s in &states {
            let t = decide_traced(s);
            assert_eq!(t.chosen, decide(s));
            assert!(t.scored.windows(2).all(|w| w[0].0 >= w[1].0), "{:?}", t.scored);
            assert_eq!(t.scored.len(), candidates(s).count(), "tudo o que foi pontuado, inclusive zeros");
            let o = options(&t);
            assert_eq!(o.iter().filter(|o| o.chosen).count(), usize::from(t.chosen.is_some()));
            assert!(o.first().is_none_or(|first| first.chosen || t.chosen.is_none()), "a vencedora vem primeiro");
        }
    }

    #[test]
    fn chain_of_a_hunt_goes_goal_then_ingredient_with_the_active_leaf() {
        use crate::brain::trace::chain;
        let k = hunting_world();
        let s = acquire_state(&k, &[], stick_pool(), (0, 0));
        let c = chain(&s, &decide(&s).unwrap());
        let got: Vec<_> = c.iter().map(|n| (n.depth, n.kind.as_str(), n.label.as_str(), n.have, n.need, n.active)).collect();
        assert_eq!(got, vec![
            (0, "gear", "feather_sword", Some(0), Some(1), false),
            (1, "hunt", "feather (chicken)", Some(0), Some(3), true),
        ]);
        // Rest não serve meta nenhuma.
        assert!(chain(&s, &Candidate::Rest).is_empty());
    }

    #[test]
    fn chain_marks_a_purchase_as_a_purchase() {
        use crate::brain::trace::chain;
        let k = hunting_world();
        let s = acquire_state(&k, &[], stick_pool(), (0, 0));
        let offer = BuyOffer { source: crate::world::market::OfferSource::Npc { npc: "x".into(), tile: (0, 0) }, unit_price: 1, tile: (0, 0) };
        let c = chain(&s, &Candidate::BuyItem { item: "feather".into(), qty: 3, offer });
        assert_eq!((c[1].kind.as_str(), c[1].label.as_str(), c[1].active), ("buy", "feather", true), "{c:?}");
    }

    #[test]
    fn a_full_bag_deposits_and_keeps_the_hunted_material() {
        let k = hunting_world();
        let held = inv(&[("feather", 2), ("junk", 98)]);
        let mut s = acquire_state(&k, &held, stick_pool(), (5, 5));
        s.inv_count = 100;
        assert!(!candidates(&s).any(|c| c == hunt()), "sem vaga não se luta");
        assert_eq!(decide(&s), Some(Candidate::Deposit));
        let step = next_step(&Candidate::Deposit, &s);
        assert!(matches!(&step, Step::DepositExcept { keep } if keep.iter().any(|(c, _)| c == "feather")), "{step:?}");
    }

    #[test]
    fn a_monster_lost_to_with_that_gear_is_not_hunted() {
        let k = hunting_world();
        let sig = crate::gear::gear_signature(worn(&[(Slot::Weapon, "wooden_stick")]));
        let lost: &[(String, u64)] = Box::leak(vec![("chicken".to_string(), sig)].into_boxed_slice());
        let mut s = acquire_state(&k, &[], stick_pool(), (0, 0));
        s.lost_fights = lost;
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::GearHunt { .. })));
    }

    #[test]
    fn gear_craft_emitted_when_ingredients_in_inventory() {
        let k = acquire_world(&["copper_sword"]);
        let ore = inv(&[("copper_ore", 10)]);
        let s = acquire_state(&k, &ore, stick_pool(), (0, 0));
        let want = Candidate::GearCraft { code: "copper_sword".into(), tile: (1, 1) };
        assert_eq!(gear_cand(&s), Some(want.clone()));
        assert_eq!(decide(&s), Some(want.clone()));
        assert_eq!(next_step(&want, &s), Step::Move { x: 1, y: 1 });
        assert_eq!(next_step(&want, &acquire_state(&k, &ore, stick_pool(), (1, 1))), Step::Craft { code: "copper_sword".into() });
        // Depois do craft a espada está no pool: o objetivo some e o EquipLoadout assume.
        let crafted = gpool(&[("wooden_stick", 1, Source::Worn), ("copper_sword", 1, Source::Inventory)]);
        let s = acquire_state(&k, &[], crafted, (1, 1));
        assert_eq!(gear_cand(&s), None);
        assert!(matches!(decide(&s), Some(Candidate::EquipLoadout { .. })));
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // a ordem das constantes É o que se testa
    fn gear_scores_stay_below_survival_and_claim_candidates() {
        // Ordem documentada junto às constantes.
        assert!(GEAR_CRAFT_SCORE <= 0.55 && GEAR_GATHER_SCORE <= 0.55);
        assert!(GEAR_GATHER_SCORE <= GEAR_CRAFT_SCORE);
        for above in [REST_TO_FIGHT_SCORE, EQUIP_LOADOUT_SCORE, COMPLETE_TASK_SCORE, ACCEPT_TASK_SCORE,
                      TASK_FIGHT_SCORE, TASK_GATHER_SCORE, TASK_CRAFT_SCORE, CRAFT_SCORE, WITHDRAW_SCORE] {
            assert!(GEAR_CRAFT_SCORE < above, "{GEAR_CRAFT_SCORE} deveria ficar abaixo de {above}");
        }
        // Com ganho ≥ 1 (destrava monstro) supera luta/coleta comuns; escala por min(1, gain).
        assert!(GEAR_GATHER_SCORE > GATHER_SCORE && GEAR_GATHER_SCORE > FIGHT_SCORE);
        let k = acquire_world(&["copper_sword"]);
        let s = acquire_state(&k, &[], stick_pool(), (0, 0));
        let c = gear_cand(&s).unwrap();
        // Destravar (ganho ≥ 1) por poucas ações → regime de preempção.
        assert!((score(&c, &s) - PREEMPT_GATHER).abs() < 1e-9, "destravar → preempção");
        // Rest urgente e Deposit cheio vencem o gear.
        let mut hurt = acquire_state(&k, &[], stick_pool(), (0, 0));
        hurt.hp = 10;
        assert_eq!(decide(&hurt), Some(Candidate::Rest));
        let mut full = acquire_state(&k, &[], stick_pool(), (0, 0));
        full.inv_count = 95;
        assert_eq!(decide(&full), Some(Candidate::Deposit));
        // Score efetivo (mesmo na preempção) fica abaixo de entregar/aceitar task e de equipar.
        for above in [COMPLETE_TASK_SCORE, ACCEPT_TASK_SCORE, EQUIP_LOADOUT_SCORE] {
            assert!(score(&c, &s) < above);
        }
    }

    #[test]
    fn decide_matches_public_candidates_and_score() {
        // Guarda do cache por tick (potencial/meta de gear calculados 1x em decide): o resultado
        // tem de ser idêntico a pontuar candidates() com score() públicos, um por um.
        let reference = |s: &WorldState| candidates(s)
            .map(|c| (score(&c, s), c))
            .filter(|(sc, _)| *sc > 0.0)
            .max_by(|(a, ca), (b, cb)| a.total_cmp(b).then_with(|| ca.tiebreak_priority().cmp(&cb.tiebreak_priority())))
            .map(|(_, c)| c);
        let k = acquire_world(&["copper_sword"]);
        let ore = inv(&[("copper_ore", 10)]);
        let crafted = gpool(&[("wooden_stick", 1, Source::Worn), ("copper_sword", 1, Source::Inventory)]);
        let mut hurt = acquire_state(&k, &[], stick_pool(), (0, 0));
        hurt.hp = 10;
        let states = [
            acquire_state(&k, &[], stick_pool(), (0, 0)),
            acquire_state(&k, &ore, stick_pool(), (1, 1)),
            acquire_state(&k, &[], crafted, (1, 1)),
            hurt,
        ];
        for s in &states {
            let got = decide(s);
            assert!(got.is_some());
            assert_eq!(got, reference(s));
        }
    }

    #[test]
    fn no_gear_goal_flip_flop() {
        // Duas espadas idênticas (mesmo ganho, mesmo custo): desempate pelo código, estável.
        let k = acquire_world(&["sword_b", "sword_a"]);
        let s = acquire_state(&k, &[], stick_pool(), (0, 0));
        let ore = inv(&[("copper_ore", 10)]);
        let first = gear_cand(&s);
        assert_eq!(first, Some(Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) }));
        for _ in 0..3 {
            assert_eq!(gear_cand(&s), first);
            assert_eq!(decide(&s), first);
        }
        // Com o minério na mão, o craft mira sempre a mesma espada (a de menor código).
        let s = acquire_state(&k, &ore, stick_pool(), (0, 0));
        for _ in 0..3 {
            assert_eq!(gear_cand(&s), Some(Candidate::GearCraft { code: "sword_a".into(), tile: (1, 1) }));
        }
    }

    // --- Slice 3 (Task 5): cadeias profundas, treino e staging ---
    // Cadeia: copper_rocks (2,0) → copper_ore → copper_bar (mining, workshop (1,0), `ore` ore)
    // → copper_sword (weaponcrafting `sword_lvl`, workshop (1,1), `bars` barras). wc_kit
    // (weaponcrafting 1, 1 ore, SEM slot) existe só para treinar weaponcrafting. Banco em (5,5).
    fn deep_world(sword_lvl: i32, bars: i32, ore: i32) -> Knowledge {
        deep_world_with(sword_lvl, &[("copper_bar", bars)], ore)
    }
    // Igual, com a receita da espada dada (ex.: barras de cobre + 1 iron_bar, que só existe no
    // banco: sem receita nem fonte).
    fn deep_world_with(sword_lvl: i32, sword_ings: &[(&str, i32)], ore: i32) -> Knowledge {
        deep_world_extra(sword_lvl, sword_ings, ore, vec![])
    }
    // deep_world_with + tiles extras (ex.: GE e NPC mercador da economia).
    fn deep_world_extra(sword_lvl: i32, sword_ings: &[(&str, i32)], ore: i32, extra: Vec<MapTile>) -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mon = |code: &str, level: i32, hp: i32| crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        };
        let craft = |skill: &str, level: i32, ing: &str, q: i32| Some(CraftInfo { skill: skill.into(), level, quantity: 1,
            items: vec![RecipeItem { code: ing.into(), quantity: q }] });
        let mut sword = gi("copper_sword", "weapon", &[("attack_earth", 20)]);
        sword.craft = Some(CraftInfo { skill: "weaponcrafting".into(), level: sword_lvl, quantity: 1,
            items: sword_ings.iter().map(|(c, q)| RecipeItem { code: c.to_string(), quantity: *q }).collect() });
        let mut bar = gi("copper_bar", "resource", &[]);
        bar.craft = craft("mining", 1, "copper_ore", ore);
        let mut kit = gi("wc_kit", "resource", &[]);
        kit.craft = craft("weaponcrafting", 1, "copper_ore", 1);
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            [vec![tile(3, 0, "monster", "chicken"), tile(7, 7, "monster", "wolf"), tile(5, 5, "bank", "bank"),
                 tile(2, 0, "resource", "copper_rocks"), tile(1, 0, "workshop", "mining"), tile(1, 1, "workshop", "weaponcrafting")], extra].concat(),
            vec![mon("chicken", 1, 30), mon("wolf", 5, 100)],
            vec![gi("wooden_stick", "weapon", &[("attack_earth", 4)]), gi("copper_ore", "resource", &[]), gi("feather", "resource", &[]), gi("iron_bar", "resource", &[]), bar, sword, kit],
        )
    }

    fn slots(m: &std::collections::BTreeMap<String, i32>) -> Vec<InventorySlot> {
        m.iter().filter(|(_, q)| **q > 0).enumerate()
            .map(|(i, (c, q))| InventorySlot { slot: i as i32 + 1, code: c.clone(), quantity: *q }).collect()
    }
    fn stacks(m: &std::collections::BTreeMap<String, i32>) -> Vec<ItemStack> {
        m.iter().filter(|(_, q)| **q > 0).map(|(c, q)| ItemStack { code: c.clone(), quantity: *q }).collect()
    }
    fn bmap(items: &[(&str, i32)]) -> std::collections::BTreeMap<String, i32> {
        items.iter().map(|(c, q)| (c.to_string(), *q)).collect()
    }

    // Estado da cadeia profunda (graveto vestido, skills dadas) com inventário/banco/capacidade.
    fn deep_state<'a>(k: &'a Knowledge, inventory: &'a [InventorySlot], bank: &'a [ItemStack], pos: (i32, i32), inv_max: u32, skills: Skills) -> WorldState<'a> {
        let mut s = gear_state(k, worn(&[(Slot::Weapon, "wooden_stick")]), stick_pool(), pos);
        s.inventory = inventory;
        s.bank_all = bank;
        s.inv_max = inv_max;
        s.inv_count = inventory.iter().map(|x| x.quantity.max(0) as u32).sum();
        s.skills = skills;
        s
    }
    fn crafter(wc: i32) -> Skills { Skills { mining: 1, weaponcrafting: wc, ..Default::default() } }

    // Simulador mínimo do jogo para a L1: aplica cada Step (como a API faria) até a espada
    // existir. Panica em qualquer passo que a API recusaria (coleta com inventário cheio,
    // craft sem ingrediente ou fora do workshop, saque maior que o banco). Devolve os passos
    // executados (sem os Move) e o banco final. Luta = atividade que SUJA a mochila: cada uma
    // dropa 3 feather + 1 tasks_coin (o que couber), como o farm real entre passos de gear.
    fn simulate(k: &Knowledge, inv_max: u32, inv0: &[(&str, i32)], bank0: &[(&str, i32)], wc: i32, max_ticks: usize)
        -> (Vec<Step>, std::collections::BTreeMap<String, i32>) {
        let mut inv = bmap(inv0);
        let mut bank = bmap(bank0);
        let mut pos = (0, 0);
        let mut done = vec![];
        for _ in 0..max_ticks {
            if inv.get("copper_sword").copied().unwrap_or(0) > 0 { return (done, bank); }
            let (i, b) = (slots(&inv), stacks(&bank));
            let s = deep_state(k, &i, &b, pos, inv_max, crafter(wc));
            let c = decide(&s).expect("a L1 ficou sem ação");
            let step = next_step(&c, &s);
            let count: i32 = inv.values().sum();
            match &step {
                Step::Move { x, y } => { pos = (*x, *y); continue; }
                Step::Gather => {
                    assert_eq!(pos, (2, 0), "coleta fora do recurso");
                    assert!(count < inv_max as i32, "coleta com inventário cheio (497): {inv:?}");
                    *inv.entry("copper_ore".into()).or_default() += 1;
                }
                Step::Craft { code } => {
                    let r = k.recipe(code).unwrap();
                    assert!(k.workshop_tiles(&r.skill).contains(&pos), "craft fora do workshop");
                    for ing in &r.items {
                        let e = inv.entry(ing.code.clone()).or_default();
                        *e -= ing.quantity;
                        assert!(*e >= 0, "craft de {code} sem {} (478): {inv:?}", ing.code);
                    }
                    *inv.entry(code.clone()).or_default() += r.quantity;
                }
                Step::Withdraw { items } => {
                    assert_eq!(Some(pos), k.nearest_bank(pos));
                    for (code, q) in items {
                        let e = bank.entry(code.clone()).or_default();
                        *e -= q;
                        assert!(*e >= 0, "saque maior que o banco");
                        *inv.entry(code.clone()).or_default() += q;
                    }
                    assert!(inv.values().sum::<i32>() <= inv_max as i32, "saque estourou o inventário");
                }
                Step::Fight => {
                    assert!(k.monster_tiles("chicken").contains(&pos) || k.monster_tiles("wolf").contains(&pos), "luta fora do monstro");
                    let room = (inv_max as i32 - count).max(0);
                    *inv.entry("feather".into()).or_default() += room.min(3);
                    *inv.entry(TASKS_COIN.into()).or_default() += (room - 3).clamp(0, 1);
                }
                Step::Deposit | Step::DepositExcept { .. } => {
                    assert_eq!(Some(pos), k.nearest_bank(pos), "depósito fora do banco");
                    let keep = match &step { Step::DepositExcept { keep } => keep.clone(), _ => vec![] };
                    for (code, q) in inv.iter_mut() {
                        // Reserva de tasks_coin (game::deposit_keeping) + o keep pedido.
                        let reserve = if code == TASKS_COIN { crate::models::TASKS_COIN_RESERVE } else { 0 };
                        let spare = (reserve + keep.iter().find(|(c, _)| c == code).map_or(0, |(_, k)| *k)).min(*q);
                        *bank.entry(code.clone()).or_default() += *q - spare;
                        *q = spare;
                    }
                }
                other => panic!("passo inesperado na cadeia: {other:?} (candidato {c:?})"),
            }
            done.push(step);
        }
        panic!("cadeia não terminou em {max_ticks} ticks (livelock?): {done:?}");
    }

    #[test]
    fn deep_goal_emits_gather_then_craft_intermediate_then_craft_target_over_ticks() {
        // Espada = 2 barras, barra = 3 ore: em lote por craft — 3 coletas, barra, 3, barra, espada.
        let k = deep_world(1, 2, 3);
        let s0 = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        assert_eq!(gear_cand(&s0), Some(Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) }));
        let (steps, _) = simulate(&k, 100, &[], &[], 1, 200);
        let craft = |c: &str| Step::Craft { code: c.into() };
        assert_eq!(steps, vec![Step::Gather, Step::Gather, Step::Gather, craft("copper_bar"),
                               Step::Gather, Step::Gather, Step::Gather, craft("copper_bar"), craft("copper_sword")]);
        // Intermediário na mão: o GearCraft mira a BARRA no workshop de mining (tile pelo pos real).
        let i = inv(&[("copper_ore", 3)]);
        let s = deep_state(&k, &i, &[], (9, 9), 100, crafter(1));
        assert_eq!(gear_cand(&s), Some(Candidate::GearCraft { code: "copper_bar".into(), tile: (1, 0) }));
    }

    #[test]
    fn blocked_skill_emits_train_candidate() {
        // Espada pede weaponcrafting 3; o personagem tem 1 → Train(weaponcrafting) via wc_kit
        // (craft de weaponcrafting 1). Sem ore: o treino começa coletando o insumo do kit.
        let k = deep_world(3, 2, 3);
        let s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        let goal = TickCache::new(&s).goal.expect("meta de gear (treino cabe no teto de esforço)");
        assert_eq!(goal.blocked_by, Some(("weaponcrafting".to_string(), 3)));
        let want = Candidate::Train { skill: "weaponcrafting".into(),
            action: crate::brain::training::TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) } };
        let got = candidates(&s).find(|c| matches!(c, Candidate::Train { .. }));
        assert_eq!(got, Some(want.clone()));
        assert_eq!(decide(&s), Some(want.clone()));
        assert_eq!(next_step(&want, &s), Step::Move { x: 2, y: 0 });
        // Com o insumo na mão: craft do kit no workshop de weaponcrafting mais perto do pos REAL.
        let ore = inv(&[("copper_ore", 1)]);
        let s = deep_state(&k, &ore, &[], (1, 1), 100, crafter(1));
        let want = Candidate::Train { skill: "weaponcrafting".into(),
            action: crate::brain::training::TrainAction::Craft { item: "wc_kit".into(), tile: (1, 1) } };
        assert_eq!(decide(&s), Some(want.clone()));
        assert_eq!(next_step(&want, &s), Step::Craft { code: "wc_kit".into() });
    }

    #[test]
    fn train_stops_when_target_level_reached() {
        let k = deep_world(3, 2, 3);
        let is_train = |s: &WorldState| candidates(s).any(|c| matches!(c, Candidate::Train { .. }));
        // Nível 2 (< 3): ainda treina.
        assert!(is_train(&deep_state(&k, &[], &[], (0, 0), 100, crafter(2))));
        // Nível 3: o resolvedor deixa de responder Blocked → nada de Train, segue a cadeia.
        let s = deep_state(&k, &[], &[], (0, 0), 100, crafter(3));
        assert!(!is_train(&s));
        assert_eq!(gear_cand(&s), Some(Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) }));
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // a ordem das constantes É o que se testa
    fn train_preempts_task_fight_but_stays_below_equip_loadout() {
        // Ordem documentada: EquipLoadout 0.65 > Accept 0.6 > [preempção 0.5902..0.5895]
        //   > TaskFight 0.58 > RestToFight 0.55
        //   > [escalado] GearWithdraw 0.545 > GearCraft 0.54 > GearGather 0.53 > Train 0.52 > Fight/Gather 0.5.
        assert!(EQUIP_LOADOUT_SCORE > ACCEPT_TASK_SCORE && ACCEPT_TASK_SCORE > TASK_FIGHT_SCORE);
        assert!(TASK_FIGHT_SCORE > REST_TO_FIGHT_SCORE && REST_TO_FIGHT_SCORE > GEAR_WITHDRAW_SCORE);
        assert!(GEAR_WITHDRAW_SCORE > GEAR_CRAFT_SCORE && GEAR_CRAFT_SCORE > GEAR_GATHER_SCORE);
        assert!(GEAR_GATHER_SCORE > TRAIN_SCORE && TRAIN_SCORE > GATHER_SCORE && TRAIN_SCORE > FIGHT_SCORE);
        assert!(GEAR_WITHDRAW_SCORE <= 0.55 && TRAIN_SCORE <= 0.55);
        // Train de uma meta de destravar: preempção (acima de TaskFight, abaixo de EquipLoadout).
        let k = deep_world(3, 2, 3);
        let s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        let t = candidates(&s).find(|c| matches!(c, Candidate::Train { .. })).unwrap();
        assert!((score(&t, &s) - PREEMPT_TRAIN).abs() < 1e-9);
        assert!(score(&t, &s) > TASK_FIGHT_SCORE && score(&t, &s) < EQUIP_LOADOUT_SCORE);
        let w = Candidate::GearWithdraw { items: vec![("copper_bar".into(), 1)] };
        assert!((score(&w, &s) - PREEMPT_WITHDRAW).abs() < 1e-9);
    }

    #[test]
    fn deposit_keeps_needed_chain_ingredients() {
        // Regressão M1 da slice 2: inventário cheio de lixo + 5 ore da cadeia, no banco. O
        // Deposit leva o lixo e POUPA o ore (senão a L1 o recoletaria logo em seguida).
        let k = deep_world(1, 2, 10);
        let i = inv(&[("copper_ore", 5), ("copper_bar", 1), ("feather", 80)]);
        let s = deep_state(&k, &i, &[], (5, 5), 100, crafter(1));
        assert_eq!(decide(&s), Some(Candidate::Deposit));
        assert_eq!(next_step(&Candidate::Deposit, &s),
            Step::DepositExcept { keep: vec![("copper_bar".to_string(), 1), ("copper_ore".to_string(), 5)] });
        // Sem meta de gear (espada já possuída): o Deposit de sempre.
        let owned = gpool(&[("wooden_stick", 1, Source::Worn), ("copper_sword", 1, Source::Bank)]);
        let mut s = deep_state(&k, &i, &[], (5, 5), 100, crafter(1));
        s.gear_pool = owned;
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::Deposit);
    }

    fn item_task<'a>(code: &'a str, progress: i32, total: i32) -> Option<ActiveTask<'a>> {
        Some(ActiveTask { code, kind: Some(TaskKind::Items), progress, total })
    }

    #[test]
    fn deposit_except_keeps_item_task_materials() {
        // G2: sem meta de gear (espada possuída), task de ITEM copper_bar (receita: ore). O Deposit
        // leva o lixo e poupa o produto da task e o insumo da receita (senão: banco → recoleta).
        let k = deep_world(1, 2, 3);
        let i = inv(&[("copper_ore", 5), ("copper_bar", 1), ("feather", 80)]);
        let mut s = deep_state(&k, &i, &[], (5, 5), 100, crafter(1));
        s.gear_pool = gpool(&[("wooden_stick", 1, Source::Worn), ("copper_sword", 1, Source::Bank)]);
        s.task = item_task("copper_bar", 0, 10);
        assert_eq!(next_step(&Candidate::Deposit, &s),
            Step::DepositExcept { keep: vec![("copper_bar".to_string(), 1), ("copper_ore".to_string(), 5)] });
        // Task de item concluída (só falta entregar no mestre: TradeTask cuida) ou task de monstro:
        // nada a poupar → o Deposit de sempre.
        s.task = item_task("copper_bar", 10, 10);
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::Deposit);
        s.task = Some(ActiveTask { code: "chicken", kind: Some(TaskKind::Monsters), progress: 0, total: 10 });
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::Deposit);
    }

    #[test]
    fn deposit_except_keeps_both_gear_chain_and_task_materials() {
        // G2: meta de gear (espada: bar ← ore) E task de item wc_kit. O keep une as duas listas:
        // antes só a cadeia ficava e os wc_kit da task iam ao banco.
        let k = deep_world(1, 2, 3);
        let i = inv(&[("copper_ore", 5), ("copper_bar", 1), ("wc_kit", 2), ("feather", 75)]);
        let mut s = deep_state(&k, &i, &[], (5, 5), 100, crafter(1));
        s.task = item_task("wc_kit", 0, 10);
        assert!(TickCache::new(&s).goal.is_some(), "a espada é a meta de gear");
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::DepositExcept { keep: vec![
            ("copper_bar".to_string(), 1), ("copper_ore".to_string(), 5), ("wc_kit".to_string(), 2),
        ] });
    }

    #[test]
    fn bank_intermediate_is_withdrawn_not_regathered() {
        // As 2 barras estão no banco: saca (não coleta ore) e depois fabrica a espada.
        let k = deep_world(1, 2, 3);
        let b = vec![ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let s = deep_state(&k, &[], &b, (0, 0), 100, crafter(1));
        let want = Candidate::GearWithdraw { items: vec![("copper_bar".into(), 2)] };
        assert_eq!(decide(&s), Some(want.clone()));
        assert_eq!(next_step(&want, &s), Step::Move { x: 5, y: 5 });
        let at_bank = deep_state(&k, &[], &b, (5, 5), 100, crafter(1));
        assert_eq!(next_step(&want, &at_bank), Step::Withdraw { items: vec![("copper_bar".into(), 2)] });
        let (steps, _) = simulate(&k, 100, &[], &[("copper_bar", 2)], 1, 50);
        assert!(!steps.contains(&Step::Gather), "barra do banco não pode ser recoletada: {steps:?}");
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_sword".into() }));
    }

    #[test]
    fn no_livelock_when_chain_exceeds_capacity() {
        // 3 barras × 10 ore = 30 ore numa mochila de 20 (12 já ocupados por lixo): termina, sem
        // nenhum passo que a API recusaria (o simulador panica nesses).
        let k = deep_world(1, 3, 10);
        let (steps, bank) = simulate(&k, 20, &[("feather", 12)], &[], 1, 400);
        assert_eq!(steps.iter().filter(|s| **s == Step::Gather).count(), 30);
        assert_eq!(bank.get("feather"), Some(&12), "o lixo foi ao banco");
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_sword".into() }));
    }

    #[test]
    fn deposit_makes_progress_when_only_chain_items_fill_inventory() {
        // 18 ore (todos da cadeia, que pede 30) numa mochila de 20: poupar "tudo da cadeia" não
        // deposita nada e o Deposit (score máximo) repetiria para sempre. Poupa só o próximo craft.
        let k = deep_world(1, 3, 10);
        let i = inv(&[("copper_ore", 18)]);
        let s = deep_state(&k, &i, &[], (5, 5), 20, crafter(1));
        assert_eq!(decide(&s), Some(Candidate::Deposit));
        assert_eq!(next_step(&Candidate::Deposit, &s), Step::DepositExcept { keep: vec![("copper_ore".to_string(), 10)] });
        // E a partir daí a cadeia termina.
        let (steps, _) = simulate(&k, 20, &[("copper_ore", 18)], &[], 1, 400);
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_sword".into() }));
    }

    // --- Review da Task 5: saque que não cabe não pode travar a meta ---
    // Espada = 6 copper_bar + 1 iron_bar; iron_bar só no banco; 78 ore (da cadeia) na mochila.
    fn iron_world() -> Knowledge { deep_world_with(1, &[("copper_bar", 6), ("iron_bar", 1)], 10) }

    #[test]
    fn withdraw_that_does_not_fit_with_ready_craft_does_not_stall() {
        // Antes: Withdraw{iron_bar} não cabia (75 − 78 < 0) → sem candidato de gear → Fight;
        // drops levavam a 85 → DepositExcept poupava os 78 ore (< 80) → volta a 78, para sempre.
        let k = iron_world();
        let i = inv(&[("copper_ore", 78)]);
        let b = vec![ItemStack { code: "iron_bar".into(), quantity: 1 }];
        let s = deep_state(&k, &i, &b, (0, 0), 100, crafter(1));
        let c = decide(&s).unwrap();
        assert!(!matches!(c, Candidate::Fight { .. } | Candidate::Gather { .. }), "a meta não pode ceder ao farm: {c:?}");
        let (steps, _) = simulate(&k, 100, &[("copper_ore", 78)], &[("iron_bar", 1)], 1, 300);
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_sword".into() }));
        assert!(!steps.contains(&Step::Fight), "{steps:?}");
    }

    #[test]
    fn pending_withdraw_that_does_not_fit_stages_room_then_fits() {
        // Invariante: um Withdraw pendente que não cabe vira GearStage (deposita tudo que não é
        // o próximo craft de cada receita da cadeia); no tick seguinte o saque cabe.
        let k = iron_world();
        let i = inv(&[("copper_ore", 78)]);
        let b = vec![ItemStack { code: "iron_bar".into(), quantity: 1 }];
        let s = deep_state(&k, &i, &b, (5, 5), 100, crafter(1));
        let stage = Candidate::GearStage { keep: vec![("copper_ore".into(), 10)] };
        assert_eq!(decide(&s), Some(stage.clone()));
        assert!((score(&stage, &s) - PREEMPT_WITHDRAW).abs() < 1e-9, "staging pesa como o saque");
        assert_eq!(next_step(&stage, &s), Step::DepositExcept { keep: vec![("copper_ore".into(), 10)] });
        assert_eq!(next_step(&stage, &deep_state(&k, &i, &b, (0, 0), 100, crafter(1))), Step::Move { x: 5, y: 5 });
        // Depois do staging: 10 ore na mão, o saque do iron_bar cabe.
        let i = inv(&[("copper_ore", 10)]);
        let b = vec![ItemStack { code: "iron_bar".into(), quantity: 1 }, ItemStack { code: "copper_ore".into(), quantity: 68 }];
        let s = deep_state(&k, &i, &b, (5, 5), 100, crafter(1));
        assert_eq!(decide(&s), Some(Candidate::GearWithdraw { items: vec![("iron_bar".into(), 1)] }));
    }

    #[test]
    fn two_ingredient_root_with_junk_adding_fights_terminates() {
        // Mochila a 0.76 com itens da cadeia, iron_bar no banco, e luta (que suja a mochila)
        // disponível o tempo todo: a espada sai em tempo limitado.
        let k = iron_world();
        let (steps, bank) = simulate(&k, 100, &[("copper_ore", 70), ("copper_bar", 6)], &[("iron_bar", 1)], 1, 300);
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_sword".into() }));
        assert_eq!(bank.get("iron_bar"), Some(&0));
        // Variante com lixo de luta já na mochila (76 = 70 ore + 6 feather) e moedas.
        let (steps, _) = simulate(&k, 100, &[("copper_ore", 66), ("feather", 6), (TASKS_COIN, 4)], &[("iron_bar", 1)], 1, 400);
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_sword".into() }));
    }

    // --- Review final da slice 3 (F1): preempção de task fight por meta de gear de alto valor ---
    // Estado da cadeia profunda com task de monstro (chicken) ativa.
    fn task_deep_state<'a>(k: &'a Knowledge, inventory: &'a [InventorySlot], pos: (i32, i32), skills: Skills) -> WorldState<'a> {
        let mut s = deep_state(k, inventory, &[], pos, 100, skills);
        s.task = at("chicken", 1, 100);
        s
    }

    #[test]
    fn unlock_goal_preempts_task_fight() {
        // copper_sword destrava o wolf (ganho 1) por 9 ações: 1/9 ≥ 1/200 → preempta a luta da task.
        let k = deep_world(1, 2, 3);
        let s = task_deep_state(&k, &[], (0, 0), crafter(1));
        assert!(candidates(&s).any(|c| c == Candidate::Fight { code: "chicken".into(), tile: (3, 0) }),
            "controle: a luta da task existe");
        let c = decide(&s).unwrap();
        assert_eq!(c, Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) });
        assert!(score(&c, &s) > TASK_FIGHT_SCORE);
        // Treino (bloqueio de skill) também preempta.
        let k = deep_world(3, 2, 3);
        let s = task_deep_state(&k, &[], (0, 0), crafter(1));
        assert!(matches!(decide(&s), Some(Candidate::Train { .. })), "{:?}", decide(&s));
    }

    #[test]
    fn margin_only_goal_does_not_preempt_task_fight() {
        // Melhora de margem (ganho 0.3) por 100 ações: 0.003 < 1/200 → escalado, abaixo da task.
        let k = deep_world(1, 2, 3);
        let s = task_deep_state(&k, &[], (0, 0), crafter(1));
        let margin = GearGoal { item: "copper_sword".into(), gain: 0.3, effort: 100.0, blocked_by: None, train: None };
        assert!(!gear_preempts(&margin));
        let fight = Candidate::Fight { code: "chicken".into(), tile: (3, 0) };
        for c in [Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) },
                  Candidate::GearCraft { code: "copper_bar".into(), tile: (1, 0) },
                  Candidate::GearWithdraw { items: vec![("copper_bar".into(), 1)] },
                  Candidate::GearStage { keep: vec![] },
                  Candidate::Train { skill: "mining".into(),
                      action: crate::brain::training::TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) } }] {
            let sc = score_with(&c, &s, Some(&margin));
            assert!(sc < score_with(&fight, &s, Some(&margin)), "{c:?} = {sc}");
            assert!(sc < TASK_FIGHT_SCORE);
        }
        // Fronteira: exatamente 1/200 preempta; logo abaixo, não.
        let edge = GearGoal { gain: 0.75, effort: 150.0, ..margin.clone() };
        assert!(gear_preempts(&edge));
        assert!(!gear_preempts(&GearGoal { effort: 151.0, ..edge }));
        // Toda meta de destravar dentro do teto de esforço preempta.
        assert!(gear_preempts(&GearGoal { gain: 1.0, effort: crate::brain::loadout::GEAR_MAX_EFFORT_ACTIONS, ..margin }));
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // a ordem das constantes É o que se testa
    fn preempt_stays_below_accept_task_and_equip_loadout() {
        let tier = [PREEMPT_WITHDRAW, PREEMPT_CRAFT, PREEMPT_GATHER, PREEMPT_TRAIN];
        // Ordem interna determinística: saque/staging > craft > coleta > treino.
        assert!(tier.windows(2).all(|w| w[0] > w[1]), "{tier:?}");
        // Todo o bloco estritamente entre TaskFight/TaskGather (0.58) e o menor Accept do perfil.
        let k = task_world();
        let both = CharacterProfile::new(vec![TaskKind::Monsters, TaskKind::Items]);
        let s = task_state(&k, 100, (0, 0), None, &both);
        let min_accept = [TaskKind::Monsters, TaskKind::Items].iter()
            .map(|k| accept_task_score(*k, &s)).fold(f64::INFINITY, f64::min);
        for t in tier {
            for below in [TASK_FIGHT_SCORE, TASK_GATHER_SCORE, REST_TO_FIGHT_SCORE] {
                assert!(t > below, "{t} deveria passar de {below}");
            }
            for above in [min_accept, ACCEPT_TASK_SCORE, CRAFT_SCORE, WITHDRAW_SCORE, EQUIP_LOADOUT_SCORE,
                          COMPLETE_TASK_SCORE, CANCEL_TASK_SCORE, TASK_CRAFT_SCORE, TRADE_TASK_SCORE] {
                assert!(t < above, "{t} deveria ficar abaixo de {above}");
            }
        }
    }

    #[test]
    fn preempt_stable_as_effort_falls() {
        // À medida que o minério é coletado o esforço cai e o ganho fica: a razão sobe monotonicamente
        // e o score do candidato de gear não oscila (nunca devolve o tick para a task no meio da cadeia).
        let k = deep_world(1, 2, 3);
        let mut last_ratio = 0.0;
        for ore in 0..3 {
            let i = inv(&[("copper_ore", ore)]);
            let s = task_deep_state(&k, &i, (0, 0), crafter(1));
            let g = TickCache::new(&s).goal.expect("meta viva");
            let ratio = g.gain / g.effort.max(1.0);
            assert!(ratio > last_ratio, "razão tem de subir: {ratio} vs {last_ratio}");
            last_ratio = ratio;
            let c = decide(&s).unwrap();
            assert!(matches!(c, Candidate::GearGather { .. } | Candidate::GearCraft { .. }), "{c:?}");
            assert!(score(&c, &s) > TASK_FIGHT_SCORE && score(&c, &s) < ACCEPT_TASK_SCORE);
        }
    }

    #[test]
    fn rest_and_urgent_deposit_still_beat_preempt() {
        let k = deep_world(1, 2, 3);
        let mut hurt = task_deep_state(&k, &[], (0, 0), crafter(1));
        hurt.hp = 10;
        assert_eq!(decide(&hurt), Some(Candidate::Rest));
        let mut full = task_deep_state(&k, &[], (0, 0), crafter(1));
        full.inv_count = 95;
        assert_eq!(decide(&full), Some(Candidate::Deposit));
    }

    // Simulação multi-tick com task de chicken ativa: aplica os passos (como a API) e conta as lutas
    // da task. Quando a espada sai, ela é vestida na hora (o equip em si é testado em outro lugar).
    // `fail_gear_at` = tick em que um passo de gear "falha" ao vivo → o item entra no skip-list.
    fn simulate_task(k: &Knowledge, ticks: usize, fail_gear_at: Option<usize>) -> Vec<Step> {
        let mut inv = bmap(&[]);
        let mut pos = (0, 0);
        let mut done = vec![];
        let mut sworded = false;
        let mut skip: Vec<String> = vec![];
        for t in 0..ticks {
            if !sworded && inv.get("copper_sword").copied().unwrap_or(0) > 0 {
                sworded = true;
                *inv.get_mut("copper_sword").unwrap() -= 1;
            }
            let i = slots(&inv);
            let mut s = task_deep_state(k, &i, pos, crafter(1));
            if sworded {
                s = gear_state(k, worn(&[(Slot::Weapon, "copper_sword")]), gpool(&[("copper_sword", 1, Source::Worn)]), pos);
                s.inventory = &i;
                s.task = at("chicken", 1, 100);
                s.skills = crafter(1);
            }
            s.skip_gear = &skip;
            let c = decide(&s).expect("a L1 ficou sem ação");
            let step = next_step(&c, &s);
            let is_gear = matches!(c, Candidate::GearGather { .. } | Candidate::GearCraft { .. }
                | Candidate::GearWithdraw { .. } | Candidate::GearStage { .. } | Candidate::Train { .. });
            if is_gear && fail_gear_at.is_some_and(|f| t >= f) {
                // Passo de gear recusado ao vivo: live_loop põe a meta no skip-list; nada muda no jogo.
                skip.push("copper_sword".into());
                done.push(step);
                continue;
            }
            match &step {
                Step::Move { x, y } => { pos = (*x, *y); continue; }
                Step::Gather => { *inv.entry("copper_ore".into()).or_default() += 1; }
                Step::Craft { code } => {
                    let r = k.recipe(code).unwrap();
                    for ing in &r.items { *inv.entry(ing.code.clone()).or_default() -= ing.quantity; }
                    *inv.entry(code.clone()).or_default() += r.quantity;
                }
                Step::Fight => assert!(k.monster_tiles("chicken").contains(&pos), "só a luta da task: {pos:?}"),
                other => panic!("passo inesperado: {other:?} ({c:?})"),
            }
            done.push(step);
        }
        done
    }

    #[test]
    fn task_fights_resume_after_gear_goal_completes_or_is_skipped() {
        let k = deep_world(1, 2, 3);
        // Meta completa: primeiro a cadeia inteira (preempção), depois só lutas da task.
        let steps = simulate_task(&k, 30, None);
        let craft = |c: &str| Step::Craft { code: c.into() };
        let sword_at = steps.iter().position(|s| *s == craft("copper_sword")).expect("a espada sai");
        assert!(!steps[..sword_at].contains(&Step::Fight), "gear preempta a task: {steps:?}");
        let after = &steps[sword_at + 1..];
        assert!(after.len() >= 5 && after.iter().all(|s| *s == Step::Fight), "lutas da task voltam: {steps:?}");
        // Passo de gear falhando: a meta vai ao skip-list e o bot volta às lutas da task.
        let steps = simulate_task(&k, 20, Some(0));
        assert!(!steps.contains(&craft("copper_sword")));
        assert!(steps[1..].iter().all(|s| *s == Step::Fight), "skip devolve à task: {steps:?}");
        assert!(steps.len() >= 10);
    }

    #[test]
    fn accepts_task_only_when_none_active() {
        let k = task_world();
        let p = CharacterProfile::default();
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), None, &p)).collect();
        assert!(cs.contains(&Candidate::AcceptTask { kind: TaskKind::Monsters, tile: (1, 2) }));
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), at("chicken", 3, 10), &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::AcceptTask { .. })));
    }

    #[test]
    fn completes_task_only_when_done() {
        let k = task_world();
        let p = CharacterProfile::default();
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), at("chicken", 10, 10), &p)).collect();
        assert!(cs.contains(&Candidate::CompleteTask { kind: TaskKind::Monsters, tile: (1, 2) }));
        let cs: Vec<_> = candidates(&task_state(&k, 100, (0, 0), at("chicken", 9, 10), &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::CompleteTask { .. })));
    }

    #[test]
    fn items_only_profile_yields_no_task_candidates_and_bot_still_fights() {
        let k = task_world();
        let p = CharacterProfile::new(vec![TaskKind::Items]);
        let s = task_state(&k, 100, (0, 0), None, &p);
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::AcceptTask { .. } | Candidate::CompleteTask { .. })));
        assert!(matches!(decide(&s), Some(Candidate::Fight { .. })));
    }

    #[test]
    fn decide_accepts_task_before_fighting_and_completes_before_accepting() {
        let k = task_world();
        let p = CharacterProfile::default();
        assert!(matches!(decide(&task_state(&k, 100, (0, 0), None, &p)), Some(Candidate::AcceptTask { .. })));
        assert!(matches!(decide(&task_state(&k, 100, (0, 0), at("chicken", 10, 10), &p)), Some(Candidate::CompleteTask { .. })));
    }

    #[test]
    fn fight_targets_task_monster_with_task_score() {
        let k = task_world();
        let p = CharacterProfile::default();
        let s = task_state(&k, 100, (0, 0), at("chicken", 1, 10), &p);
        // sem task o melhor seria o wolf (nível 5); com task, mira o chicken e vale 0.58.
        let c = decide(&s).unwrap();
        assert_eq!(c, Candidate::Fight { code: "chicken".to_string(), tile: (0, 1) });
        assert!((score(&c, &s) - TASK_FIGHT_SCORE).abs() < 1e-9);
    }

    #[test]
    fn unwinnable_task_monster_is_not_forced() {
        let k = task_world();
        let p = CharacterProfile::default();
        let mut s = task_state(&k, 100, (0, 0), at("chicken", 1, 10), &p);
        s.stats = crate::models::CombatStats::default(); // não vence nada
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::Fight { .. })));
    }

    #[test]
    fn urgent_rest_beats_complete_task() {
        let k = task_world();
        let p = CharacterProfile::default();
        let s = task_state(&k, 5, (0, 0), at("chicken", 10, 10), &p);
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn next_step_moves_to_master_then_accepts_and_completes() {
        let k = task_world();
        let p = CharacterProfile::default();
        let a = Candidate::AcceptTask { kind: TaskKind::Monsters, tile: (1, 2) };
        assert_eq!(next_step(&a, &task_state(&k, 100, (0, 0), None, &p)), Step::Move { x: 1, y: 2 });
        assert_eq!(next_step(&a, &task_state(&k, 100, (1, 2), None, &p)), Step::AcceptTask);
        let c = Candidate::CompleteTask { kind: TaskKind::Monsters, tile: (1, 2) };
        assert_eq!(next_step(&c, &task_state(&k, 100, (1, 2), at("chicken", 10, 10), &p)), Step::CompleteTask);
    }

    #[test]
    fn rests_to_fight_the_task_monster_when_hp_blocks_it() {
        let k = task_world();
        let p = CharacterProfile::default();
        let s = task_state(&k, 40, (0, 0), at("chicken", 1, 10), &p);
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    // --- Tasks de item (spec 2026-11-15-tasks-item) ---
    fn item_world() -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, Item, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let node = |code: &str, skill: &str, drop: &str| Resource { code: code.into(), skill: skill.into(), level: 1,
            drops: vec![DropRate { code: drop.into(), rate: 1, min_quantity: 1, max_quantity: 1 }] };
        let recipe = |code: &str, skill: &str, level: i32, ing: &str, q: i32| Item { conditions: vec![], 
            effects: vec![], code: code.into(), name: code.into(), level, type_: "resource".into(), subtype: String::new(),
            craft: Some(CraftInfo { skill: skill.into(), level, quantity: 1, items: vec![RecipeItem { code: ing.into(), quantity: q }] }),
        };
        Knowledge::build(
            vec![node("copper_rocks", "mining", "copper_ore"), node("sunflower_field", "alchemy", "sunflower")],
            vec![tile(2, 0, "resource", "copper_rocks"), tile(3, 3, "resource", "sunflower_field"), tile(7, 7, "workshop", "mining"),
                 tile(9, 9, "workshop", "alchemy"), tile(4, 13, "tasks_master", "items"), tile(5, 5, "bank", "bank")],
            vec![],
            vec![recipe("copper_bar", "mining", 1, "copper_ore", 10), recipe("potion", "alchemy", 5, "sunflower", 3)],
        )
    }

    fn items_state<'a>(k: &'a Knowledge, inv: &'a [crate::models::InventorySlot], pos: (i32, i32), task: Option<ActiveTask<'a>>, profile: &'a CharacterProfile) -> WorldState<'a> {
        WorldState {
            hp: 100, max_hp: 100, level: 1, pos, inv_count: 0, inv_max: 100, stats: CombatStats::default(),
            knowledge: k, inventory: inv, bank_items: &[], bank_all: &[], task, profile, loadout: no_gear(), gear_pool: no_pool(), base: GearStats::default(), skip_equip: &[], skip_gear: &[], lost_fights: &[], skill_xp: Default::default(),
            skills: Skills { mining: 1, alchemy: 1, ..Default::default() },
            market: None, gold: 0, spent_today: 0, own_orders: &[], stale_order: None, recently_bought: &[], buy_blocked: &[], hand_gold: 0, bought_cost: &[], role_junk: &[], board: None, bank_full_codes: &[], achievement: None, task_cancel_ok: false,
        }
    }
    fn items_task<'a>(code: &'a str, progress: i32, total: i32) -> Option<ActiveTask<'a>> {
        Some(ActiveTask { code, kind: Some(TaskKind::Items), progress, total })
    }
    fn items_profile() -> CharacterProfile { CharacterProfile::new(vec![TaskKind::Items, TaskKind::Monsters]) }

    #[test]
    fn accepts_item_task_only_with_a_coin_in_reserve() {
        let k = item_world();
        let p = items_profile();
        let none: Vec<crate::models::InventorySlot> = vec![];
        let with_coin = inv(&[("tasks_coin", 1)]);
        let no_coin = candidates(&items_state(&k, &none, (0, 0), None, &p)).any(|c| matches!(c, Candidate::AcceptTask { kind: TaskKind::Items, .. }));
        let coin = candidates(&items_state(&k, &with_coin, (0, 0), None, &p)).any(|c| matches!(c, Candidate::AcceptTask { kind: TaskKind::Items, .. }));
        assert!(!no_coin && coin);
    }

    #[test]
    fn cancels_infeasible_item_task_only_with_coin() {
        let k = item_world();
        let p = items_profile();
        let t = items_task("potion", 0, 10); // alchemy 5 > 1: inviável
        let with_coin = inv(&[("tasks_coin", 1)]);
        let none: Vec<crate::models::InventorySlot> = vec![];
        assert_eq!(decide(&items_state(&k, &with_coin, (4, 13), t, &p)), Some(Candidate::CancelTask { tile: (4, 13) }));
        assert_eq!(next_step(&Candidate::CancelTask { tile: (4, 13) }, &items_state(&k, &with_coin, (4, 13), t, &p)), Step::CancelTask);
        let cs: Vec<_> = candidates(&items_state(&k, &none, (4, 13), t, &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::CancelTask { .. } | Candidate::TaskGather { .. } | Candidate::TaskCraft { .. })));
    }

    #[test]
    fn raw_task_gathers_then_trades_when_complete_or_half_full() {
        let k = item_world();
        let p = items_profile();
        let none: Vec<crate::models::InventorySlot> = vec![];
        // sem o item: coleta o recurso que o dropa
        let s = items_state(&k, &none, (0, 0), items_task("copper_ore", 0, 100), &p);
        assert_eq!(decide(&s), Some(Candidate::TaskGather { code: "copper_rocks".into(), tile: (2, 0) }));
        // tem 20 de 100 e inventário vazio (inv_count 0): ainda coleta, não entrega
        let some = inv(&[("copper_ore", 20)]);
        assert!(matches!(decide(&items_state(&k, &some, (0, 0), items_task("copper_ore", 0, 100), &p)), Some(Candidate::TaskGather { .. })));
        // tem tudo o que falta: entrega exatamente `need`
        let all = inv(&[("copper_ore", 100)]);
        assert_eq!(decide(&items_state(&k, &all, (0, 0), items_task("copper_ore", 0, 100), &p)),
                   Some(Candidate::TradeTask { code: "copper_ore".into(), quantity: 100, tile: (4, 13) }));
        // sobra: nunca entrega mais que `need` (evita o 475)
        let extra = inv(&[("copper_ore", 120)]);
        assert!(matches!(decide(&items_state(&k, &extra, (0, 0), items_task("copper_ore", 90, 100), &p)),
                         Some(Candidate::TradeTask { quantity: 10, .. })));
    }

    #[test]
    fn trades_partially_when_inventory_is_half_full() {
        let k = item_world();
        let p = items_profile();
        let some = inv(&[("copper_ore", 20)]);
        let mut s = items_state(&k, &some, (0, 0), items_task("copper_ore", 0, 100), &p);
        s.inv_count = 60; // fullness 0.6 ≥ TRADE_FULLNESS
        assert!(matches!(decide(&s), Some(Candidate::TradeTask { quantity: 20, .. })));
    }

    #[test]
    fn crafted_task_gathers_ingredient_then_crafts_when_recipe_covered() {
        let k = item_world();
        let p = items_profile();
        let few = inv(&[("copper_ore", 4)]);
        assert_eq!(decide(&items_state(&k, &few, (0, 0), items_task("copper_bar", 0, 10), &p)),
                   Some(Candidate::TaskGather { code: "copper_rocks".into(), tile: (2, 0) }));
        let enough = inv(&[("copper_ore", 10)]);
        let s = items_state(&k, &enough, (0, 0), items_task("copper_bar", 0, 10), &p);
        assert_eq!(decide(&s), Some(Candidate::TaskCraft { code: "copper_bar".into(), tile: (7, 7) }));
        assert_eq!(next_step(&Candidate::TaskCraft { code: "copper_bar".into(), tile: (7, 7) }, &items_state(&k, &enough, (7, 7), items_task("copper_bar", 0, 10), &p)),
                   Step::Craft { code: "copper_bar".into() });
    }

    #[test]
    fn complete_task_works_for_items_and_urgent_rest_beats_trade() {
        let k = item_world();
        let p = items_profile();
        let none: Vec<crate::models::InventorySlot> = vec![];
        let done = items_state(&k, &none, (0, 0), items_task("copper_bar", 10, 10), &p);
        assert_eq!(decide(&done), Some(Candidate::CompleteTask { kind: TaskKind::Items, tile: (4, 13) }));
        let all = inv(&[("copper_ore", 100)]);
        let mut hurt = items_state(&k, &all, (0, 0), items_task("copper_ore", 0, 100), &p);
        hurt.hp = 3;
        assert_eq!(decide(&hurt), Some(Candidate::Rest));
    }

    #[test]
    fn monsters_only_profile_ignores_item_tasks_in_candidates_but_cancel_still_needs_items_master() {
        let k = item_world();
        let p = CharacterProfile::default();
        let none: Vec<crate::models::InventorySlot> = vec![];
        let cs: Vec<_> = candidates(&items_state(&k, &none, (0, 0), None, &p)).collect();
        assert!(!cs.iter().any(|c| matches!(c, Candidate::AcceptTask { kind: TaskKind::Items, .. })));
    }

    #[test]
    fn lost_fight_excludes_monster_until_gear_changes() {
        use crate::gear::gear_signature;
        let k = gear_world();
        let sword = worn(&[(Slot::Weapon, "sword")]);
        let stick = worn(&[(Slot::Weapon, "wooden_stick")]);
        let pool = gpool(&[("sword", 1, Source::Worn), ("wooden_stick", 1, Source::Inventory)]);
        let wolf = Candidate::Fight { code: "wolf".into(), tile: (7, 7) };
        // Perdeu para o wolf COM a espada: não repete com a mesma assinatura.
        let lost = vec![("wolf".to_string(), gear_signature(sword))];
        let mut s = gear_state(&k, sword, pool, (0, 0));
        assert_eq!(decide(&s), Some(wolf.clone()));
        s.lost_fights = &lost;
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.contains(&wolf), "wolf excluído para este equipamento");
        assert!(cs.contains(&Candidate::Fight { code: "chicken".into(), tile: (3, 0) }), "cai para o próximo alvo");
        assert!(!cs.iter().any(|c| matches!(c, Candidate::EquipLoadout { target, .. } if target == "wolf")),
            "EquipLoadout não persegue o monstro perdido com o mesmo loadout");
        // Equipamento diferente (assinatura nova): o wolf volta a ser elegível.
        let lost_other = vec![("wolf".to_string(), gear_signature(stick))];
        s.lost_fights = &lost_other;
        assert_eq!(decide(&s), Some(wolf));
    }

    #[test]
    fn lost_fight_ban_survives_potion_depletion() {
        // Perdeu para o wolf com espada + 5 poções. A luta CONSOME poções: o equipamento vestido
        // agora tem 4. Se a chave incluísse a quantidade, o ban sumiria e o bot perderia de novo.
        use crate::gear::gear_signature;
        let k = gear_world();
        let mk = |qty: i32| {
            let mut l = Loadout::default();
            l.set(Slot::Weapon, "sword".into());
            l.set(Slot::Utility1, "pot".into());
            l.utility1_qty = qty;
            &*Box::leak(Box::new(l))
        };
        let (before, after) = (mk(5), mk(4));
        let pool = gpool(&[("sword", 1, Source::Worn), ("pot", 4, Source::Worn)]);
        let wolf = Candidate::Fight { code: "wolf".into(), tile: (7, 7) };
        let lost = vec![("wolf".to_string(), gear_signature(before))];
        let mut s = gear_state(&k, after, pool, (0, 0));
        assert_eq!(decide(&s), Some(wolf.clone()), "controle: sem ban o wolf é o alvo");
        s.lost_fights = &lost;
        let cs: Vec<_> = candidates(&s).collect();
        assert!(!cs.contains(&wolf), "ban sobrevive ao consumo de poções");
        assert!(!cs.iter().any(|c| matches!(c, Candidate::EquipLoadout { target, .. } if target == "wolf")));
    }

    // --- Slice 4 (Task 5): economia na L1 (compra, venda, cancelamento) ---
    // Cadeia profunda: espada = 2 barras, barra = 3 minérios (fabricar 2 barras = 8 ações). GE em
    // (5,1) e NPC "merchant" em (2,3). Barras à venda no GE por OUTRAS contas: comprar 2 a 1 ouro
    // = 1 + 2 = 3 ações → comprar vence (Task 3).
    const GE_TILE: (i32, i32) = (5, 1);
    const SHOP: (i32, i32) = (2, 3);

    fn econ_tiles() -> Vec<MapTile> {
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        vec![tile(GE_TILE.0, GE_TILE.1, "grand_exchange", "grand_exchange"), tile(SHOP.0, SHOP.1, "npc", "merchant")]
    }
    fn econ_world() -> Knowledge { deep_world_extra(1, &[("copper_bar", 2)], 3, econ_tiles()) }

    fn ge_sell(id: &str, account: &str, code: &str, qty: i32, price: i32) -> GeOrder {
        GeOrder { id: id.into(), type_: "sell".into(), account: Some(account.into()), code: code.into(),
            quantity: qty, price, created_at: "t".into() }
    }
    fn npc_item(code: &str, buy: Option<i32>, sell: Option<i32>) -> crate::world::models::NpcItem {
        crate::world::models::NpcItem { code: code.into(), npc: "merchant".into(), currency: "gold".into(), buy_price: buy, sell_price: sell }
    }
    fn mk_market(orders: &[GeOrder], npcs: &[crate::world::models::NpcItem]) -> &'static Market {
        let tiles = std::collections::HashMap::from([("merchant".to_string(), SHOP)]);
        Box::leak(Box::new(Market::build(orders, npcs, &std::collections::HashMap::new(), "me", Some(GE_TILE), &tiles)))
    }
    // Barras no GE: "o1" a `price` (10 un.) e "o2" a price+1 (referência anti-outlier sem histórico).
    fn bar_market(price: i32, available: i32) -> &'static Market {
        mk_market(&[ge_sell("o1", "other", "copper_bar", available, price), ge_sell("o2", "other2", "copper_bar", 10, price + 1)], &[])
    }
    fn econ_state<'a>(k: &'a Knowledge, inventory: &'a [InventorySlot], m: &'a Market, gold: i32, spent: i32, pos: (i32, i32)) -> WorldState<'a> {
        let mut s = deep_state(k, inventory, &[], pos, 100, crafter(1));
        s.market = Some(m);
        s.gold = gold;
        s.hand_gold = gold;
        s.spent_today = spent;
        s
    }
    fn buy_of(s: &WorldState) -> Option<Candidate> {
        candidates(s).find(|c| matches!(c, Candidate::BuyItem { .. }))
    }
    fn econ_of(s: &WorldState) -> Vec<Candidate> {
        candidates(s).filter(|c| matches!(c, Candidate::BuyItem { .. } | Candidate::SellSurplus { .. } | Candidate::CancelStaleOrder { .. })).collect()
    }
    fn o1_offer(price: i32, available: i32) -> BuyOffer {
        BuyOffer { source: OfferSource::Ge { order_id: "o1".into(), available }, unit_price: price, tile: GE_TILE }
    }
    fn goal_of(s: &WorldState) -> GearGoal { current_gear_goal(s).expect("meta de gear") }

    #[test]
    fn buy_candidate_emitted_when_resolver_says_buy_and_affordable() {
        let k = econ_world();
        let s = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        let want = Candidate::BuyItem { item: "copper_bar".into(), qty: 2, offer: o1_offer(1, 10) };
        assert_eq!(buy_of(&s), Some(want.clone()));
        assert_eq!(decide(&s), Some(want.clone()), "comprar vence fabricar e a luta comum");
        // Controle: sem mercado é a slice 3 (coleta do minério).
        let mut off = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        off.market = None;
        assert_eq!(buy_of(&off), None);
        assert!(matches!(decide(&off), Some(Candidate::GearGather { .. })));
    }

    #[test]
    fn buy_not_emitted_below_gold_reserve() {
        let k = econ_world();
        // 2 barras a 1 ouro com 301 de ouro → sobrariam 299 < GOLD_RESERVE.
        let s = econ_state(&k, &[], bar_market(1, 10), GOLD_RESERVE + 1, 0, (0, 0));
        assert_eq!(buy_of(&s), None);
        assert!(matches!(decide(&s), Some(Candidate::GearGather { .. })), "sem ouro, fabrica");
        // Defesa em profundidade: mesmo que o resolvedor pedisse, a emissão re-checa may_spend.
        let rich = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        let goal = goal_of(&rich);
        let poor = econ_state(&k, &[], bar_market(1, 10), GOLD_RESERVE, 0, (0, 0));
        assert_eq!(buy_candidate(&poor, &goal, "copper_bar".into(), 2, o1_offer(1, 10)), None);
        // Com ouro para 1 só, compra 1 (parcial; o resolvedor re-planeja no tick seguinte).
        let one = econ_state(&k, &[], bar_market(1, 10), GOLD_RESERVE + 1, 0, (0, 0));
        assert_eq!(buy_candidate(&one, &goal, "copper_bar".into(), 2, o1_offer(1, 10)),
            Some(Candidate::BuyItem { item: "copper_bar".into(), qty: 1, offer: o1_offer(1, 10) }));
    }

    #[test]
    fn buy_not_emitted_when_daily_cap_reached() {
        let k = econ_world();
        let s = econ_state(&k, &[], bar_market(1, 10), 1_000, DAILY_SPEND_CAP, (0, 0));
        assert_eq!(buy_of(&s), None);
        let goal = goal_of(&econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0)));
        for spent in [DAILY_SPEND_CAP, DAILY_SPEND_CAP + 50] {
            let s = econ_state(&k, &[], bar_market(1, 10), 1_000, spent, (0, 0));
            assert_eq!(buy_candidate(&s, &goal, "copper_bar".into(), 2, o1_offer(1, 10)), None);
        }
        // Falta 1 ouro de teto → compra só 1.
        let s = econ_state(&k, &[], bar_market(1, 10), 1_000, DAILY_SPEND_CAP - 1, (0, 0));
        assert!(matches!(buy_candidate(&s, &goal, "copper_bar".into(), 2, o1_offer(1, 10)), Some(Candidate::BuyItem { qty: 1, .. })));
    }

    #[test]
    fn buy_qty_capped_by_free_inventory_and_order_availability() {
        let k = econ_world();
        let m = bar_market(1, 10);
        let goal = goal_of(&econ_state(&k, &[], m, 1_000, 0, (0, 0)));
        let qty_for = |inv_count: u32, need: i32, available: i32| {
            let mut s = econ_state(&k, &[], m, 1_000, 0, (0, 0));
            s.inv_max = 10;
            s.inv_count = inv_count;
            match buy_candidate(&s, &goal, "copper_bar".into(), need, o1_offer(1, available)) {
                Some(Candidate::BuyItem { qty, .. }) => Some(qty),
                _ => None,
            }
        };
        // Teto de 75% (GEAR_WITHDRAW_MAX_FULL) de 10 = 7: com 5 ocupados cabem 2.
        assert_eq!(qty_for(5, 5, 10), Some(2));
        // A ordem só tem 1.
        assert_eq!(qty_for(0, 5, 1), Some(1));
        // Nunca mais que o pedido.
        assert_eq!(qty_for(0, 3, 10), Some(3));
        // Sem espaço sob o teto: nenhuma compra (a compra nunca leva a mochila a DEPOSIT_FULL).
        assert_eq!(qty_for(7, 5, 10), None);
        assert_eq!(qty_for(9, 5, 10), None);
        // Oferta degenerada (preço 0) → nada.
        let s = econ_state(&k, &[], m, 1_000, 0, (0, 0));
        assert_eq!(buy_candidate(&s, &goal, "copper_bar".into(), 2, o1_offer(0, 10)), None);
    }

    #[test]
    fn move_to_ge_tile_then_buy() {
        let k = econ_world();
        let m = bar_market(1, 10);
        let c = Candidate::BuyItem { item: "copper_bar".into(), qty: 2, offer: o1_offer(1, 10) };
        assert_eq!(next_step(&c, &econ_state(&k, &[], m, 1_000, 0, (0, 0))), Step::Move { x: 5, y: 1 });
        assert_eq!(next_step(&c, &econ_state(&k, &[], m, 1_000, 0, GE_TILE)), Step::GeBuy { id: "o1".into(), quantity: 2 });
        // Oferta do NPC: vai ao tile do NPC e compra dele.
        let npc = BuyOffer { source: OfferSource::Npc { npc: "merchant".into(), tile: SHOP }, unit_price: 1, tile: SHOP };
        let c = Candidate::BuyItem { item: "copper_bar".into(), qty: 2, offer: npc };
        assert_eq!(next_step(&c, &econ_state(&k, &[], m, 1_000, 0, (0, 0))), Step::Move { x: 2, y: 3 });
        assert_eq!(next_step(&c, &econ_state(&k, &[], m, 1_000, 0, SHOP)), Step::NpcBuy { code: "copper_bar".into(), quantity: 2 });
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // a ordem das constantes É o que se testa
    fn buy_ranks_above_gather_in_gear_tier_and_below_equip_loadout() {
        // Preempção: Withdraw 0.5902 > Buy 0.5901 > Craft 0.5900 > Gather 0.5898.
        assert!(PREEMPT_WITHDRAW > PREEMPT_BUY && PREEMPT_BUY > PREEMPT_CRAFT && PREEMPT_CRAFT > PREEMPT_GATHER);
        assert!(PREEMPT_BUY > TASK_FIGHT_SCORE && PREEMPT_BUY < ACCEPT_TASK_SCORE - 0.001 * 2.0);
        // Escalado: Withdraw 0.545 > Buy 0.542 > Craft 0.54.
        assert!(GEAR_WITHDRAW_SCORE > GEAR_BUY_SCORE && GEAR_BUY_SCORE > GEAR_CRAFT_SCORE);
        // Venda/cancelamento: faxina abaixo de Fight/Gather; nunca acima de nada urgente.
        assert!(SELL_SCORE < GATHER_SCORE && SELL_SCORE < FIGHT_SCORE && CANCEL_ORDER_SCORE < SELL_SCORE);
        let k = econ_world();
        let s = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        let c = buy_of(&s).unwrap();
        assert!((score(&c, &s) - PREEMPT_BUY).abs() < 1e-9, "a compra herda o regime da meta (preempção)");
        for above in [EQUIP_LOADOUT_SCORE, COMPLETE_TASK_SCORE, ACCEPT_TASK_SCORE, TRADE_TASK_SCORE, CANCEL_TASK_SCORE, TASK_CRAFT_SCORE] {
            assert!(score(&c, &s) < above);
        }
        // Rest urgente e Deposit cheio vencem a compra.
        let mut full = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        full.inv_count = 95;
        assert_eq!(decide(&full), Some(Candidate::Deposit));
    }

    #[test]
    fn buy_never_when_item_or_final_gear_already_owned() {
        let k = econ_world();
        let m = bar_market(1, 10);
        // Barras na mão: o passo é fabricar a espada, não comprar.
        let bars = inv(&[("copper_bar", 2)]);
        let s = econ_state(&k, &bars, m, 1_000, 0, (0, 0));
        assert_eq!(buy_of(&s), None);
        assert!(matches!(decide(&s), Some(Candidate::GearCraft { .. })));
        // Barras no banco: saca, não compra.
        let bank = vec![ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let mut s = econ_state(&k, &[], m, 1_000, 0, (0, 0));
        s.bank_all = &bank;
        assert_eq!(buy_of(&s), None);
        // Espada possuída: sem meta, sem compra.
        let pool = gpool(&[("wooden_stick", 1, Source::Worn), ("copper_sword", 1, Source::Bank)]);
        let mut s = econ_state(&k, &[], m, 1_000, 0, (0, 0));
        s.gear_pool = pool;
        assert_eq!(buy_of(&s), None);
    }

    // Mundo só de mercado (sem recurso/monstro/banco): nada compete com a venda.
    fn shop_world() -> Knowledge {
        Knowledge::build(vec![], econ_tiles(), vec![], vec![gi("feather", "resource", &[]), gi("copper_ore", "resource", &[])])
    }
    fn shop_state<'a>(k: &'a Knowledge, inventory: &'a [InventorySlot], m: &'a Market, pos: (i32, i32)) -> WorldState<'a> {
        let mut s = state_with_inv(k, pos, inventory, &[]);
        s.inv_count = inventory.iter().map(|x| x.quantity.max(0) as u32).sum();
        s.market = Some(m);
        s.gold = 500;
        s.hand_gold = 500;
        s
    }

    #[test]
    fn sell_surplus_moves_to_npc_then_sells() {
        let k = shop_world();
        let m = mk_market(&[], &[npc_item("feather", None, Some(2))]);
        let feathers = inv(&[("feather", 30)]);
        let s = shop_state(&k, &feathers, m, (0, 0));
        let c = decide(&s).expect("vende o excedente");
        let Candidate::SellSurplus { plan, tile } = &c else { panic!("esperava venda: {c:?}") };
        assert_eq!((plan.item.as_str(), plan.qty, *tile), ("feather", 20, SHOP), "teto de 20 unidades por ciclo");
        assert!((score(&c, &s) - SELL_SCORE).abs() < 1e-9);
        assert_eq!(next_step(&c, &s), Step::Move { x: 2, y: 3 });
        assert_eq!(next_step(&c, &shop_state(&k, &feathers, m, SHOP)), Step::NpcSell { code: "feather".into(), quantity: 20 });
        // Rota GE: posta a ordem no tile do GE.
        let book = [ge_sell("a", "x", "feather", 5, 10), ge_sell("b", "y", "feather", 5, 11), ge_sell("c", "z", "feather", 5, 12)];
        let m = mk_market(&book, &[]);
        let s = shop_state(&k, &feathers, m, GE_TILE);
        let c = decide(&s).unwrap();
        assert!(matches!(&c, Candidate::SellSurplus { tile, .. } if *tile == GE_TILE), "{c:?}");
        assert!(matches!(next_step(&c, &s), Step::GeCreateSell { ref code, price: 9, .. } if code == "feather"));
    }

    #[test]
    fn sell_does_not_run_when_chain_needs_item() {
        // copper_ore é da cadeia da espada (meta ativa): nunca vendido, nem com NPC pagando bem.
        let k = econ_world();
        let m = mk_market(&[], &[npc_item("copper_ore", None, Some(30)), npc_item("feather", None, Some(30))]);
        let stuff = inv(&[("copper_ore", 2), ("feather", 2)]);
        let s = econ_state(&k, &stuff, m, 1_000, 0, (0, 0));
        assert!(current_gear_goal(&s).is_some());
        let sells: Vec<_> = econ_of(&s).into_iter().filter(|c| matches!(c, Candidate::SellSurplus { .. })).collect();
        assert_eq!(sells.len(), 1);
        assert!(matches!(&sells[0], Candidate::SellSurplus { plan, .. } if plan.item == "feather"), "{sells:?}");
        // Gear vestido/no pool nunca é vendido.
        let k = shop_world();
        let m = mk_market(&[], &[npc_item("feather", None, Some(30))]);
        let mut s = shop_state(&k, &stuff, m, (0, 0));
        s.gear_pool = gpool(&[("feather", 2, Source::Inventory)]);
        assert!(!econ_of(&s).iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "feather")));
    }

    #[test]
    fn bought_item_is_not_sold_next_tick() {
        let k = shop_world();
        let m = mk_market(&[], &[npc_item("feather", None, Some(2))]);
        let feathers = inv(&[("feather", 30)]);
        let recent = vec!["feather".to_string()];
        let mut s = shop_state(&k, &feathers, m, (0, 0));
        s.recently_bought = &recent;
        assert!(econ_of(&s).is_empty());
    }

    #[test]
    fn stale_order_cancel_candidate_and_step() {
        let k = shop_world();
        let m = mk_market(&[], &[]);
        let mine = vec![ge_sell("m1", "me", "feather", 5, 10)];
        let mut s = shop_state(&k, &[], m, (0, 0));
        s.own_orders = &mine;
        s.stale_order = Some("m1");
        let c = decide(&s).expect("cancela a ordem velha");
        assert_eq!(c, Candidate::CancelStaleOrder { id: "m1".into(), tile: GE_TILE });
        assert!((score(&c, &s) - CANCEL_ORDER_SCORE).abs() < 1e-9);
        assert_eq!(next_step(&c, &s), Step::Move { x: 5, y: 1 });
        let mut at = shop_state(&k, &[], m, GE_TILE);
        at.own_orders = &mine;
        at.stale_order = Some("m1");
        assert_eq!(next_step(&c, &at), Step::GeCancel { id: "m1".into() });
        // Os itens voltam ao inventário: sem espaço sob 75%, não cancela.
        let mut tight = shop_state(&k, &[], m, (0, 0));
        tight.own_orders = &mine;
        tight.stale_order = Some("m1");
        tight.inv_count = 71;
        assert!(econ_of(&tight).is_empty());
        // Sem ordem velha → nada.
        let mut none = shop_state(&k, &[], m, (0, 0));
        none.own_orders = &mine;
        assert!(econ_of(&none).is_empty());
    }

    #[test]
    fn no_economy_action_when_hp_urgent() {
        let k = econ_world();
        let m = mk_market(&[ge_sell("o1", "other", "copper_bar", 10, 1), ge_sell("o2", "other2", "copper_bar", 10, 2)],
            &[npc_item("feather", None, Some(30))]);
        let feathers = inv(&[("feather", 30)]);
        let mine = vec![ge_sell("m1", "me", "feather", 5, 10)];
        let mut s = econ_state(&k, &feathers, m, 1_000, 0, (0, 0));
        s.own_orders = &mine;
        s.stale_order = Some("m1");
        assert!(!econ_of(&s).is_empty(), "controle: com HP cheio há ações de economia");
        s.hp = (REST_HP * s.max_hp as f64) as i32 - 1;
        assert!(econ_of(&s).is_empty());
        assert_eq!(decide(&s), Some(Candidate::Rest));
    }

    #[test]
    fn no_sell_or_cancel_when_inventory_at_deposit_full() {
        let k = shop_world();
        let m = mk_market(&[], &[npc_item("feather", None, Some(2))]);
        let feathers = inv(&[("feather", 80)]);
        let s = shop_state(&k, &feathers, m, (0, 0));
        assert!(fullness(&s) >= DEPOSIT_FULL);
        assert!(econ_of(&s).is_empty(), "cheio: o Deposit cuida do espaço");
    }

    #[test]
    fn economy_off_when_market_none_identical_to_slice3() {
        // Mercado vazio (falha/refresh sem dados) decide EXATAMENTE como sem mercado.
        let empty = Market::default();
        let kd = econ_world();
        let ka = acquire_world(&["copper_sword"]);
        let kt = task_world();
        let ks = shop_world();
        let ore = inv(&[("copper_ore", 10)]);
        let bars = inv(&[("copper_bar", 2)]);
        let feathers = inv(&[("feather", 30)]);
        let prof_m = CharacterProfile::default();
        let mut hurt = acquire_state(&ka, &[], stick_pool(), (0, 0));
        hurt.hp = 10;
        let mut full = deep_state(&kd, &ore, &[], (0, 0), 100, crafter(1));
        full.inv_count = 95;
        let states = vec![
            deep_state(&kd, &[], &[], (0, 0), 100, crafter(1)),
            deep_state(&kd, &bars, &[], (1, 1), 100, crafter(1)),
            deep_state(&kd, &[], &[], (0, 0), 100, crafter(0)),
            full,
            acquire_state(&ka, &[], stick_pool(), (0, 0)),
            acquire_state(&ka, &ore, stick_pool(), (1, 1)),
            hurt,
            task_state(&kt, 100, (0, 0), at("chicken", 0, 10), &prof_m),
            task_state(&kt, 100, (0, 0), None, &prof_m),
            state_with_inv(&ks, (0, 0), &feathers, &[]),
        ];
        for mut s in states {
            s.gold = 1_000;
            let off = (decide(&s), decide(&s).map(|c| next_step(&c, &s)));
            s.market = Some(&empty);
            let on = (decide(&s), decide(&s).map(|c| next_step(&c, &s)));
            assert_eq!(on, off);
        }
    }

    #[test]
    fn buy_counts_as_gear_candidate_for_goal_budget() {
        let c = Candidate::BuyItem { item: "copper_bar".into(), qty: 2, offer: o1_offer(1, 10) };
        assert!(is_gear_candidate(&c));
        let sell = Candidate::CancelStaleOrder { id: "x".into(), tile: GE_TILE };
        assert!(!is_gear_candidate(&sell));
    }

    #[test]
    fn buy_then_craft_simulation_reaches_goal_without_selling_back() {
        // Multi-tick (puro): compra as 2 barras no GE, vai ao workshop, fabrica a espada. O ouro
        // gasto é exatamente o preço; nada comprado é vendido; a meta some com a espada possuída.
        let k = econ_world();
        let m = mk_market(&[ge_sell("o1", "other", "copper_bar", 10, 3), ge_sell("o2", "other2", "copper_bar", 10, 4)],
            &[npc_item("copper_bar", None, Some(50))]);
        let mut items: std::collections::BTreeMap<String, i32> = std::collections::BTreeMap::new();
        let (mut pos, mut gold, mut spent) = ((0, 0), 1_000, 0);
        let mut recent: Vec<String> = vec![];
        let mut steps = vec![];
        for _ in 0..20 {
            if items.get("copper_sword").copied().unwrap_or(0) > 0 { break; }
            let i = slots(&items);
            let mut s = econ_state(&k, &i, m, gold, spent, pos);
            s.recently_bought = &recent;
            let c = decide(&s).expect("ação");
            let step = next_step(&c, &s);
            match &step {
                Step::Move { x, y } => pos = (*x, *y),
                Step::GeBuy { id, quantity } => {
                    assert_eq!((id.as_str(), pos), ("o1", GE_TILE));
                    let cost = 3 * quantity;
                    assert!(may_spend(gold, 3, *quantity, spent));
                    gold -= cost; spent += cost;
                    *items.entry("copper_bar".into()).or_default() += quantity;
                    recent.push("copper_bar".into());
                }
                Step::Craft { code } => {
                    for ing in &k.recipe(code).unwrap().items {
                        *items.get_mut(&ing.code).unwrap() -= ing.quantity;
                    }
                    *items.entry(code.clone()).or_default() += 1;
                }
                Step::NpcSell { .. } | Step::GeCreateSell { .. } => panic!("vendeu na cadeia: {c:?}"),
                other => panic!("passo inesperado {other:?} ({c:?})"),
            }
            steps.push(step);
        }
        assert_eq!(items.get("copper_sword"), Some(&1), "{steps:?}");
        assert_eq!((gold, spent), (994, 6));
        assert!(steps.contains(&Step::GeBuy { id: "o1".into(), quantity: 2 }));
    }

    // --- Fix da review (Task 5): venda ativa, bloqueio de recompra ---
    // Mercado + um recurso coletável (Gather 0.5 sempre disponível), sem meta de gear.
    fn shop_farm_world() -> Knowledge {
        let mut tiles = econ_tiles();
        tiles.push(MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".into(), code: "copper_rocks".into() }) }, ..Default::default() });
        Knowledge::build(vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1, drops: vec![] }],
            tiles, vec![], vec![gi("feather", "resource", &[])])
    }
    fn feather_market(price: i32) -> &'static Market { mk_market(&[], &[npc_item("feather", None, Some(price))]) }

    #[test]
    fn sell_runs_when_inventory_above_60_percent() {
        let k = shop_farm_world();
        // 60 penas a 1 ouro: valor da venda 20 (< 100), mas mochila em 60% → venda ativa vence a coleta.
        let feathers = inv(&[("feather", 60)]);
        let s = shop_state(&k, &feathers, feather_market(1), (0, 0));
        let c = decide(&s).unwrap();
        assert!(matches!(c, Candidate::SellSurplus { .. }), "{c:?}");
        assert!((score(&c, &s) - SELL_SCORE_ACTIVE).abs() < 1e-9);
        // Abaixo de 60% e valor pequeno: fica na faxina (0.45) e a coleta vence.
        let few = inv(&[("feather", 10)]);
        let s = shop_state(&k, &few, feather_market(2), (0, 0));
        assert!(matches!(decide(&s), Some(Candidate::Gather { .. })));
        let sell = candidates(&s).find(|c| matches!(c, Candidate::SellSurplus { .. })).unwrap();
        assert!((score(&sell, &s) - SELL_SCORE).abs() < 1e-9);
    }

    #[test]
    fn sell_runs_when_value_at_least_100() {
        let k = shop_farm_world();
        // 20 penas a 5 = 100 de valor cotado com a mochila em 20%.
        let feathers = inv(&[("feather", 20)]);
        let s = shop_state(&k, &feathers, feather_market(5), (0, 0));
        let c = decide(&s).unwrap();
        assert!(matches!(&c, Candidate::SellSurplus { plan, .. } if plan.qty * plan.unit_price() >= SELL_VALUE_URGENT), "{c:?}");
        assert!((score(&c, &s) - SELL_SCORE_ACTIVE).abs() < 1e-9);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // a ordem das constantes É o que se testa
    fn sell_stays_below_gear_and_tasks() {
        assert!(SELL_SCORE_ACTIVE > GATHER_SCORE && SELL_SCORE_ACTIVE > FIGHT_SCORE);
        for above in [TRAIN_SCORE, GEAR_GATHER_SCORE, GEAR_CRAFT_SCORE, GEAR_BUY_SCORE, GEAR_WITHDRAW_SCORE, REST_TO_FIGHT_SCORE,
                      TASK_FIGHT_SCORE, TASK_GATHER_SCORE, ACCEPT_TASK_SCORE - 0.01, COMPLETE_TASK_SCORE, CANCEL_TASK_SCORE,
                      TASK_CRAFT_SCORE, TRADE_TASK_SCORE, EQUIP_LOADOUT_SCORE, CRAFT_SCORE, WITHDRAW_SCORE, PREEMPT_TRAIN] {
            assert!(SELL_SCORE_ACTIVE < above, "{SELL_SCORE_ACTIVE} deveria ficar abaixo de {above}");
        }
        // Meta de gear ativa + venda valiosa com mochila a 70%: o gear vence.
        let k = econ_world();
        let m = mk_market(&[ge_sell("o1", "other", "copper_bar", 10, 1), ge_sell("o2", "other2", "copper_bar", 10, 2)],
            &[npc_item("feather", None, Some(30))]);
        let feathers = inv(&[("feather", 70)]);
        let s = econ_state(&k, &feathers, m, 1_000, 0, (0, 0));
        assert!(econ_of(&s).iter().any(|c| matches!(c, Candidate::SellSurplus { .. })));
        assert!(matches!(decide(&s), Some(Candidate::BuyItem { .. })));
        // Rest urgente vence a venda ativa.
        let kf = shop_farm_world();
        let mut hurt = shop_state(&kf, &feathers, feather_market(30), (0, 0));
        hurt.hp = 10;
        assert_eq!(decide(&hurt), Some(Candidate::Rest));
    }

    #[test]
    fn sell_does_not_starve_fights_when_nothing_to_sell() {
        let k = shop_farm_world();
        let s = shop_state(&k, &[], feather_market(5), (0, 0));
        assert!(econ_of(&s).is_empty());
        assert!(matches!(decide(&s), Some(Candidate::Gather { .. })));
        // Itens sem comprador: idem.
        let junk = inv(&[("copper_ore", 70)]);
        let s = shop_state(&k, &junk, feather_market(5), (0, 0));
        assert!(econ_of(&s).is_empty());
        assert!(matches!(decide(&s), Some(Candidate::Gather { .. })));
    }

    #[test]
    fn blocked_buy_code_emits_no_buy_item() {
        // Compra anterior não chegou ao inventário (pending?): nada de BuyItem para o código.
        let k = econ_world();
        let blocked = vec!["copper_bar".to_string()];
        let mut s = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        assert!(buy_of(&s).is_some(), "controle");
        s.buy_blocked = &blocked;
        assert_eq!(buy_of(&s), None);
    }

    // --- Fix final (F1–F3): ouro do banco, teto de 100, não vender abaixo do custo ---

    #[test]
    fn withdraw_needed_is_zero_when_hand_covers_cost() {
        assert_eq!(withdraw_needed(100, 40), 0);
        assert_eq!(withdraw_needed(40, 40), 0);
    }

    #[test]
    fn withdraw_needed_is_exact_shortfall_never_above_cost() {
        assert_eq!(withdraw_needed(10, 40), 30);
        assert_eq!(withdraw_needed(0, 40), 40);
        assert_eq!(withdraw_needed(-5, 40), 40, "nunca acima do custo");
        assert_eq!(withdraw_needed(0, 0), 0);
    }

    #[test]
    fn may_spend_uses_hand_plus_bank_total_wealth_for_reserve() {
        let k = econ_world();
        // 0 na mão + 1000 no banco = 1000 de riqueza: a compra existe (reserva sobre o TOTAL).
        let mut s = econ_state(&k, &[], bar_market(1, 10), 1_000, 0, (0, 0));
        s.hand_gold = 0;
        assert!(matches!(buy_of(&s), Some(Candidate::BuyItem { qty: 2, .. })));
        // Riqueza total 301 (mão 301, banco 0): 2 a 1 deixaria 299 → sem compra.
        let mut s = econ_state(&k, &[], bar_market(1, 10), GOLD_RESERVE + 1, 0, (0, 0));
        s.hand_gold = GOLD_RESERVE + 1;
        assert_eq!(buy_of(&s), None);
        // Mão com 1000 mas riqueza total contada como 301 (gold = total): sem compra.
        let mut s = econ_state(&k, &[], bar_market(1, 10), GOLD_RESERVE + 1, 0, (0, 0));
        s.hand_gold = 1_000;
        assert_eq!(buy_of(&s), None);
    }

    #[test]
    fn buy_with_short_hand_gold_goes_to_bank_and_withdraws_exact_shortfall() {
        let k = econ_world();
        let c = Candidate::BuyItem { item: "copper_bar".into(), qty: 2, offer: o1_offer(3, 10) };
        let mut s = econ_state(&k, &[], bar_market(3, 10), 1_000, 0, (0, 0));
        s.hand_gold = 1;
        assert_eq!(next_step(&c, &s), Step::Move { x: 5, y: 5 }, "banco primeiro");
        s.pos = (5, 5);
        assert_eq!(next_step(&c, &s), Step::WithdrawGold { quantity: 5 }, "custo 6 − 1 na mão");
        s.hand_gold = 6;
        assert_eq!(next_step(&c, &s), Step::Move { x: 5, y: 1 }, "com o ouro na mão, vai ao GE");
        s.pos = GE_TILE;
        assert_eq!(next_step(&c, &s), Step::GeBuy { id: "o1".into(), quantity: 2 });
    }

    #[test]
    fn buy_qty_never_exceeds_100() {
        let k = econ_world();
        let m = bar_market(1, 500);
        let goal = goal_of(&econ_state(&k, &[], m, 5_000, 0, (0, 0)));
        let mut s = econ_state(&k, &[], m, 100_000, 0, (0, 0));
        s.inv_max = 10_000;
        assert!(matches!(buy_candidate(&s, &goal, "copper_bar".into(), 300, o1_offer(1, 500)), Some(Candidate::BuyItem { qty: 100, .. })));
    }

    #[test]
    fn item_bought_this_session_not_sold_below_cost() {
        let k = shop_world();
        let m = mk_market(&[], &[npc_item("feather", None, Some(2))]);
        let feathers = inv(&[("feather", 30)]);
        let paid = vec![("feather".to_string(), 5)];
        let mut s = shop_state(&k, &feathers, m, (0, 0));
        s.bought_cost = &paid;
        assert!(econ_of(&s).is_empty(), "NPC paga 2 < 5 pagos");
        let paid = vec![("feather".to_string(), 2)];
        s.bought_cost = &paid;
        assert!(econ_of(&s).iter().any(|c| matches!(c, Candidate::SellSurplus { .. })), "a preço de custo pode");
    }

    // --- Slice 5 (Task 3): papéis e viés de pontuação por papel ---
    // Mundo dos papéis: mining (copper 1 em (2,0), iron 4 em (9,0)), woodcutting (ash 1 em (0,2),
    // spruce 5 em (0,9)); kits de treino de 1 minério para as 3 skills de craft (workshops em
    // (1,1)/(1,2)/(1,3)); banco (5,5); GE e NPC da economia; chicken em (3,0).
    fn role_world() -> Knowledge { role_world_with(&[("wc_kit", "weaponcrafting", 1), ("gc_kit", "gearcrafting", 1), ("jc_kit", "jewelrycrafting", 1)]) }
    // Kits dados: (código, skill, minérios por craft).
    fn role_world_with(kits: &[(&str, &str, i32)]) -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let res = |code: &str, skill: &str, level: i32, drop: &str| Resource { code: code.into(), skill: skill.into(), level,
            drops: vec![DropRate { code: drop.into(), rate: 1, min_quantity: 1, max_quantity: 1 }] };
        let mon = crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![],
            code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
            attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0, min_gold: 0, max_gold: 0, drops: vec![] };
        let mut items = vec![gi("copper_ore", "resource", &[]), gi("iron_ore", "resource", &[]), gi("ash_wood", "resource", &[]),
            gi("spruce_wood", "resource", &[]), gi("feather", "resource", &[])];
        for (code, skill, q) in kits {
            let mut it = gi(code, "resource", &[]);
            it.craft = Some(CraftInfo { skill: skill.to_string(), level: 1, quantity: 1, items: vec![RecipeItem { code: "copper_ore".into(), quantity: *q }] });
            items.push(it);
        }
        Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore"), res("iron_rocks", "mining", 4, "iron_ore"),
                 res("ash_tree", "woodcutting", 1, "ash_wood"), res("spruce_tree", "woodcutting", 5, "spruce_wood")],
            [vec![tile(2, 0, "resource", "copper_rocks"), tile(9, 0, "resource", "iron_rocks"), tile(0, 2, "resource", "ash_tree"),
                  tile(0, 9, "resource", "spruce_tree"), tile(1, 1, "workshop", "weaponcrafting"), tile(1, 2, "workshop", "gearcrafting"),
                  tile(1, 3, "workshop", "jewelrycrafting"), tile(5, 5, "bank", "bank"), tile(3, 0, "monster", "chicken")], econ_tiles()].concat(),
            vec![mon],
            items,
        )
    }
    fn role_prof(r: crate::brain::profile::Role) -> &'static CharacterProfile { Box::leak(Box::new(CharacterProfile::for_role(r))) }
    fn skills_of(f: impl FnOnce(&mut Skills)) -> Skills {
        let mut s = Skills { mining: 1, woodcutting: 1, fishing: 1, cooking: 1, alchemy: 1, weaponcrafting: 1, gearcrafting: 1, jewelrycrafting: 1 };
        f(&mut s);
        s
    }
    // Personagem nível 5 (a coleta genérica, que filtra pelo nível do PERSONAGEM, mira spruce_tree),
    // sem stats de combate (nenhuma luta vencível), HP cheio.
    fn role_state<'a>(k: &'a Knowledge, role: crate::brain::profile::Role, skills: Skills, inventory: &'a [InventorySlot], pos: (i32, i32)) -> WorldState<'a> {
        let mut s = state_with_inv(k, pos, inventory, &[]);
        s.level = 5;
        s.inv_count = inventory.iter().map(|x| x.quantity.max(0) as u32).sum();
        s.profile = role_prof(role);
        s.skills = skills;
        s
    }
    fn role_train_of(s: &WorldState) -> Option<Candidate> { candidates(s).find(|c| matches!(c, Candidate::RoleTrain { .. })) }

    #[test]
    fn miner_prefers_mining_resource_over_generic_gather() {
        use crate::brain::profile::Role;
        let k = role_world();
        // Generalista: a coleta genérica (maior nível ≤ nível do personagem) é a spruce_tree.
        let g = role_state(&k, Role::Generalist, skills_of(|_| {}), &[], (0, 0));
        assert_eq!(decide(&g), Some(Candidate::Gather { code: "spruce_tree".into(), tile: (0, 9) }));
        // Minerador SEM treino de papel (skill no skip-list, para isolar a coleta do papel): o
        // recurso de mining de MAIOR nível que a skill alcança (copper com mining 1).
        let skip = vec![role_train_key("mining")];
        let mut m = role_state(&k, Role::Miner, skills_of(|_| {}), &[], (0, 0));
        m.skip_gear = &skip;
        let want = Candidate::Gather { code: "copper_rocks".into(), tile: (2, 0) };
        assert_eq!(decide(&m), Some(want.clone()));
        assert!((score(&want, &m) - ROLE_GATHER_SCORE).abs() < 1e-9);
        // A coleta genérica (não-mining) continua no baseline para o minerador.
        assert!((score(&Candidate::Gather { code: "spruce_tree".into(), tile: (0, 9) }, &m) - GATHER_SCORE).abs() < 1e-9);
        // mining 4 → iron_rocks.
        let mut m = role_state(&k, Role::Miner, skills_of(|s| s.mining = 4), &[], (0, 0));
        m.skip_gear = &skip;
        assert_eq!(decide(&m), Some(Candidate::Gather { code: "iron_rocks".into(), tile: (9, 0) }));
        assert_eq!(next_step(&decide(&m).unwrap(), &m), Step::Move { x: 9, y: 0 });
        // Com o treino de papel (alvo +1): ele vence a coleta do papel e também minera.
        m.skip_gear = &[];
        assert_eq!(decide(&m), Some(Candidate::RoleTrain { skill: "mining".into(),
            step: RoleTrainStep::Act(crate::brain::training::TrainAction::Gather { resource: "iron_rocks".into(), tile: (9, 0) }) }));
    }

    #[test]
    fn miner_with_step_one_has_role_train_goal_at_level_one() {
        use crate::brain::profile::Role;
        use crate::brain::training::TrainAction;
        let k = role_world();
        let m = role_state(&k, Role::Miner, skills_of(|_| {}), &[], (0, 0));
        let g = current_role_train(&m).expect("mining 1→2 cabe no teto do papel");
        assert_eq!((g.skill.as_str(), g.target_level, g.product()), ("mining", 2, None));
        assert!(g.effort() <= ROLE_MAX_EFFORT_ACTIONS, "{}", g.effort());
        assert_eq!(decide(&m), Some(Candidate::RoleTrain { skill: "mining".into(),
            step: RoleTrainStep::Act(TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) }) }));
        let w = role_state(&k, Role::Woodcutter, skills_of(|_| {}), &[], (0, 0));
        assert_eq!(current_role_train(&w).map(|g| g.skill).as_deref(), Some("woodcutting"));
    }

    // Barras de cobre: smelt exige mining 5 (o artesão de mining 1 não fabrica); adaga de
    // weaponcrafting 1 com 6 barras. gc/jc sem receitas.
    fn bars_world() -> Knowledge {
        use crate::world::models::{CraftInfo, DropRate, RecipeItem};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mut bar = gi("copper_bar", "resource", &[]);
        bar.craft = Some(CraftInfo { skill: "mining".into(), level: 5, quantity: 1, items: vec![RecipeItem { code: "copper_ore".into(), quantity: 10 }] });
        let mut dagger = gi("bar_dagger", "resource", &[]);
        dagger.craft = Some(CraftInfo { skill: "weaponcrafting".into(), level: 1, quantity: 1, items: vec![RecipeItem { code: "copper_bar".into(), quantity: 6 }] });
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(2, 0, "resource", "copper_rocks"), tile(1, 0, "workshop", "mining"), tile(1, 1, "workshop", "weaponcrafting"), tile(5, 5, "bank", "bank")],
            vec![],
            vec![gi("copper_ore", "resource", &[]), bar, dagger],
        )
    }

    #[test]
    fn crafter_with_bank_bars_has_role_train_goal() {
        use crate::brain::profile::Role;
        let k = bars_world();
        let sk = skills_of(|s| { s.gearcrafting = 5; s.jewelrycrafting = 5 });
        // Sem barras: a cadeia exige mining 5 → nenhuma atividade de weaponcrafting.
        let s = role_state(&k, Role::Crafter, sk, &[], (0, 0));
        assert_eq!(current_role_train(&s), None);
        // Barras no BANCO: o esforço por craft conta o estoque (saque não é coleta) → há meta, e o
        // passo é sacar as 6 barras de 1 craft.
        let bank = vec![ItemStack { code: "copper_bar".into(), quantity: 60 }];
        let mut s = role_state(&k, Role::Crafter, sk, &[], (0, 0));
        s.bank_all = &bank;
        let g = current_role_train(&s).expect("meta com as barras do banco");
        assert_eq!((g.skill.as_str(), g.product()), ("weaponcrafting", Some("bar_dagger")));
        assert_eq!(role_train_of(&s), Some(Candidate::RoleTrain { skill: "weaponcrafting".into(),
            step: RoleTrainStep::Withdraw(vec![("copper_bar".into(), 6)]) }));
    }

    #[test]
    fn role_gather_bonus_requires_skill_level() {
        use crate::brain::profile::Role;
        let k = role_world();
        let iron = Candidate::Gather { code: "iron_rocks".into(), tile: (9, 0) };
        // iron_rocks é nível 4: com mining 1 é uma coleta comum (o jogo a recusaria), sem viés.
        let m = role_state(&k, Role::Miner, skills_of(|_| {}), &[], (0, 0));
        assert!((score(&iron, &m) - GATHER_SCORE).abs() < 1e-9);
        let m = role_state(&k, Role::Miner, skills_of(|s| s.mining = 4), &[], (0, 0));
        assert!((score(&iron, &m) - ROLE_GATHER_SCORE).abs() < 1e-9);
    }

    #[test]
    fn woodcutter_prefers_woodcutting_resource() {
        use crate::brain::profile::Role;
        let k = role_world();
        let mut w = role_state(&k, Role::Woodcutter, skills_of(|_| {}), &[], (0, 0));
        w.level = 4; // coleta genérica = iron_rocks (nível 4)
        let mut g = role_state(&k, Role::Generalist, skills_of(|_| {}), &[], (0, 0));
        g.level = 4;
        assert_eq!(decide(&g), Some(Candidate::Gather { code: "iron_rocks".into(), tile: (9, 0) }));
        let skip = vec![role_train_key("woodcutting")];
        w.skip_gear = &skip;
        let want = Candidate::Gather { code: "ash_tree".into(), tile: (0, 2) };
        assert_eq!(decide(&w), Some(want.clone()));
        assert!((score(&want, &w) - ROLE_GATHER_SCORE).abs() < 1e-9);
        let mut w = role_state(&k, Role::Woodcutter, skills_of(|s| s.woodcutting = 5), &[], (0, 0));
        w.skip_gear = &skip;
        assert_eq!(decide(&w), Some(Candidate::Gather { code: "spruce_tree".into(), tile: (0, 9) }));
    }

    #[test]
    fn fighter_and_generalist_decisions_identical_to_slice4() {
        use crate::brain::profile::Role;
        use crate::brain::training::TrainAction;
        let (kw, kd, ke, ka, kr) = (world(), deep_world(3, 2, 3), econ_world(), acquire_world(&["sword_b", "sword_a"]), role_world());
        let ore1 = inv(&[("copper_ore", 1)]);
        let ore10 = inv(&[("copper_ore", 10)]);
        // Tabela CONGELADA: as decisões esperadas são literais tirados dos testes da slice 4
        // (decide_*, blocked_skill_emits_train_candidate, buy_candidate_emitted_*, no_gear_goal_flip_flop),
        // não recalculadas pelo código novo.
        let table: Vec<(WorldState, Candidate)> = vec![
            (armed_state(&kw, 100, (0, 0)), Candidate::Fight { code: "chicken".into(), tile: (3, 0) }),
            (state(&kw, 100, 0, (0, 0)), Candidate::Gather { code: "copper_rocks".into(), tile: (2, 0) }),
            (state(&kw, 20, 0, (0, 0)), Candidate::Rest),
            (state(&kw, 100, 95, (0, 0)), Candidate::Deposit),
            (deep_state(&kd, &[], &[], (0, 0), 100, crafter(1)), Candidate::Train { skill: "weaponcrafting".into(),
                action: TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) } }),
            (deep_state(&kd, &ore1, &[], (1, 1), 100, crafter(1)), Candidate::Train { skill: "weaponcrafting".into(),
                action: TrainAction::Craft { item: "wc_kit".into(), tile: (1, 1) } }),
            (econ_state(&ke, &[], bar_market(1, 10), 1_000, 0, (0, 0)), Candidate::BuyItem { item: "copper_bar".into(), qty: 2, offer: o1_offer(1, 10) }),
            (acquire_state(&ka, &[], stick_pool(), (0, 0)), Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) }),
            (acquire_state(&ka, &ore10, stick_pool(), (0, 0)), Candidate::GearCraft { code: "sword_a".into(), tile: (1, 1) }),
            (role_state(&kr, Role::Generalist, skills_of(|_| {}), &[], (0, 0)), Candidate::Gather { code: "spruce_tree".into(), tile: (0, 9) }),
        ];
        for (mut s, want) in table {
            for p in [prof(), role_prof(Role::Fighter), role_prof(Role::Generalist)] {
                s.profile = p;
                assert_eq!(decide(&s), Some(want.clone()), "{:?} mudou a decisão da slice 4", p.role());
                assert!(candidates(&s).all(|c| !matches!(c, Candidate::RoleTrain { .. })));
            }
        }
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // a ordem das constantes É o que se testa
    fn role_scores_stay_below_gear_task_equip_sell_and_urgent_tiers() {
        // Faixa do papel: acima de Fight/Gather (0.5), abaixo de tudo que precisa de prioridade.
        assert!(ROLE_GATHER_SCORE > GATHER_SCORE && ROLE_GATHER_SCORE > FIGHT_SCORE);
        assert!(ROLE_TRAIN_SCORE > ROLE_GATHER_SCORE);
        for above in [SELL_SCORE_ACTIVE, TRAIN_SCORE, GEAR_GATHER_SCORE, GEAR_CRAFT_SCORE, GEAR_BUY_SCORE, GEAR_WITHDRAW_SCORE,
                      REST_TO_FIGHT_SCORE, TASK_FIGHT_SCORE, TASK_GATHER_SCORE, ACCEPT_TASK_SCORE - 0.001 * 4.0, CRAFT_SCORE,
                      WITHDRAW_SCORE, EQUIP_LOADOUT_SCORE, COMPLETE_TASK_SCORE, CANCEL_TASK_SCORE, TASK_CRAFT_SCORE, TRADE_TASK_SCORE,
                      PREEMPT_TRAIN, PREEMPT_GATHER, PREEMPT_CRAFT, PREEMPT_BUY, PREEMPT_WITHDRAW] {
            // ROLE_GATHER_SCORE < ROLE_TRAIN_SCORE (acima): basta o topo da faixa.
            assert!(ROLE_TRAIN_SCORE < above, "faixa do papel deveria ficar abaixo de {above}");
        }
        // Urgências (rampas) vencem o papel: Rest com HP baixo, Deposit com a mochila cheia.
        use crate::brain::profile::Role;
        let k = role_world();
        let ore = inv(&[("copper_ore", 1)]);
        let mut hurt = role_state(&k, Role::Crafter, skills_of(|_| {}), &ore, (1, 2));
        assert!(matches!(decide(&hurt), Some(Candidate::RoleTrain { .. })));
        hurt.hp = 10;
        assert_eq!(decide(&hurt), Some(Candidate::Rest));
        let mut full = role_state(&k, Role::Miner, skills_of(|_| {}), &[], (0, 0));
        full.inv_count = 90;
        assert_eq!(decide(&full), Some(Candidate::Deposit));
        // Treino de papel concreto pontua exatamente a constante.
        let c = role_train_of(&role_state(&k, Role::Crafter, skills_of(|_| {}), &ore, (1, 2))).unwrap();
        assert!((score(&c, &hurt) - ROLE_TRAIN_SCORE).abs() < 1e-9);
    }

    #[test]
    fn role_training_picks_lowest_primary_skill_ties_by_name() {
        use crate::brain::profile::Role;
        use crate::brain::training::TrainAction;
        let k = role_world();
        let ore = inv(&[("copper_ore", 1)]);
        let skill_of = |sk: Skills| current_role_train(&role_state(&k, Role::Crafter, sk, &ore, (0, 0))).map(|g| g.skill);
        // Tudo em 1: empate → menor nome (gearcrafting).
        assert_eq!(skill_of(skills_of(|_| {})).as_deref(), Some("gearcrafting"));
        assert_eq!(skill_of(skills_of(|s| s.gearcrafting = 2)).as_deref(), Some("jewelrycrafting"));
        assert_eq!(skill_of(skills_of(|s| { s.gearcrafting = 3; s.jewelrycrafting = 2 })).as_deref(), Some("weaponcrafting"));
        // Alvo = atual + 5; o passo com o insumo na mão é o craft do kit no workshop da skill.
        let s = role_state(&k, Role::Crafter, skills_of(|_| {}), &ore, (0, 0));
        let g = current_role_train(&s).unwrap();
        assert_eq!(g.target_level, 1 + ROLE_TRAIN_STEP);
        assert_eq!(g.key(), "role-train:gearcrafting");
        let want = Candidate::RoleTrain { skill: "gearcrafting".into(), step: RoleTrainStep::Act(TrainAction::Craft { item: "gc_kit".into(), tile: (1, 2) }) };
        assert_eq!(decide(&s), Some(want.clone()));
        assert_eq!(next_step(&want, &s), Step::Move { x: 1, y: 2 });
        let at = role_state(&k, Role::Crafter, skills_of(|_| {}), &ore, (1, 2));
        assert_eq!(next_step(&want, &at), Step::Craft { code: "gc_kit".into() });
        // Sem o insumo: coleta o minério (mesmo fluxo do Train da slice 3).
        let s = role_state(&k, Role::Crafter, skills_of(|_| {}), &[], (0, 0));
        assert_eq!(role_train_of(&s), Some(Candidate::RoleTrain { skill: "gearcrafting".into(),
            step: RoleTrainStep::Act(TrainAction::Gather { resource: "copper_rocks".into(), tile: (2, 0) }) }));
        // Insumo no banco: saque (capado) dos insumos.
        let bank = vec![ItemStack { code: "copper_ore".into(), quantity: 5 }];
        let mut s = role_state(&k, Role::Crafter, skills_of(|_| {}), &[], (0, 0));
        s.bank_all = &bank;
        assert_eq!(role_train_of(&s), Some(Candidate::RoleTrain { skill: "gearcrafting".into(),
            step: RoleTrainStep::Withdraw(vec![("copper_ore".into(), 1)]) }));
        assert_eq!(next_step(&role_train_of(&s).unwrap(), &s), Step::Move { x: 5, y: 5 });
    }

    #[test]
    fn role_training_stops_when_effort_exceeds_cap() {
        use crate::brain::profile::Role;
        // Kit de 400 minérios por craft: até o próximo nível custa > 500 ações → sem treino de papel.
        let k = role_world_with(&[("wc_kit", "weaponcrafting", 400), ("gc_kit", "gearcrafting", 400), ("jc_kit", "jewelrycrafting", 400)]);
        let s = role_state(&k, Role::Crafter, skills_of(|_| {}), &[], (0, 0));
        let plan = best_training(&k, &s.skills, &s.skill_xp, "gearcrafting", 1 + ROLE_TRAIN_STEP, s.inventory, s.bank_all, s.pos).expect("existe atividade");
        assert!(plan.actions_to_target > ROLE_MAX_EFFORT_ACTIONS, "{}", plan.actions_to_target);
        assert_eq!(current_role_train(&s), None);
        assert_eq!(role_train_of(&s), None);
        // Controle: o kit barato fica dentro do teto.
        let k = role_world();
        let s = role_state(&k, Role::Crafter, skills_of(|_| {}), &[], (0, 0));
        let g = current_role_train(&s).expect("treino barato");
        assert!(g.effort() <= ROLE_MAX_EFFORT_ACTIONS, "{}", g.effort());
        // Sem nenhuma atividade (skill sem receitas) → sem treino; o papel coleta/luta normalmente.
        let k = role_world_with(&[]);
        let s = role_state(&k, Role::Crafter, skills_of(|_| {}), &[], (0, 0));
        assert_eq!(current_role_train(&s), None);
        assert_eq!(decide(&s), Some(Candidate::Gather { code: "spruce_tree".into(), tile: (0, 9) }));
    }

    #[test]
    fn role_training_skips_skill_in_skip_list() {
        use crate::brain::profile::Role;
        let k = role_world();
        let ore = inv(&[("copper_ore", 1)]);
        // A chave da meta no skip-list (falha ao vivo / orçamento estourado) tira AQUELA skill: a
        // próxima de menor nível assume.
        let skip = vec![role_train_key("gearcrafting")];
        let mut s = role_state(&k, Role::Crafter, skills_of(|_| {}), &ore, (0, 0));
        s.skip_gear = &skip;
        assert_eq!(current_role_train(&s).map(|g| g.skill).as_deref(), Some("jewelrycrafting"));
        let skip = vec![role_train_key("gearcrafting"), role_train_key("jewelrycrafting"), role_train_key("weaponcrafting")];
        s.skip_gear = &skip;
        assert_eq!(current_role_train(&s), None);
        assert_eq!(role_train_of(&s), None);
        // A meta de papel não é candidato de GEAR (não gasta o orçamento da meta de gear).
        assert!(!is_gear_candidate(&Candidate::RoleTrain { skill: "x".into(), step: RoleTrainStep::Withdraw(vec![]) }));
    }

    #[test]
    fn role_choice_independent_of_position() {
        use crate::brain::profile::Role;
        let k = role_world();
        // Minerador com mining 4: iron_rocks (longe de (2,0)) vence de qualquer posição.
        for pos in [(0, 0), (2, 0), (9, 9), (-5, 3)] {
            let s = role_state(&k, Role::Miner, skills_of(|s| s.mining = 4), &[], pos);
            assert_eq!(decide(&s), Some(Candidate::RoleTrain { skill: "mining".into(),
                step: RoleTrainStep::Act(crate::brain::training::TrainAction::Gather { resource: "iron_rocks".into(), tile: (9, 0) }) }), "pos {pos:?}");
            assert_eq!(role_gather(&s), Some(Candidate::Gather { code: "iron_rocks".into(), tile: (9, 0) }), "pos {pos:?}");
            let c = role_state(&k, Role::Crafter, skills_of(|_| {}), &[], pos);
            let g = current_role_train(&c).unwrap();
            assert_eq!((g.skill.as_str(), g.product()), ("gearcrafting", Some("gc_kit")), "pos {pos:?}");
        }
    }

    #[test]
    fn crafter_trains_only_crafting_skills() {
        use crate::brain::profile::Role;
        let k = role_world();
        // mining em 1 é a MENOR skill do personagem, mas não é do papel: o treino é de craft.
        let sk = skills_of(|s| { s.weaponcrafting = 3; s.gearcrafting = 3; s.mining = 1; s.jewelrycrafting = 1 });
        let s = role_state(&k, Role::Crafter, sk, &[], (0, 0));
        let g = current_role_train(&s).unwrap();
        assert_eq!(g.skill, "jewelrycrafting");
        assert!(Role::Crafter.primary_skills().contains(&g.skill.as_str()));
        // Sem viés de coleta: coletar copper vale o baseline para o artesão.
        assert!((score(&Candidate::Gather { code: "copper_rocks".into(), tile: (2, 0) }, &s) - GATHER_SCORE).abs() < 1e-9);
        // O minerador treina mining (a sua), nunca craft.
        let m = role_state(&k, Role::Miner, sk, &[], (0, 0));
        assert_eq!(current_role_train(&m).map(|g| g.skill).as_deref(), Some("mining"));
    }

    #[test]
    fn training_products_are_sellable_surplus() {
        use crate::brain::profile::Role;
        let k = role_world();
        let m = mk_market(&[], &[npc_item("gc_kit", None, Some(10)), npc_item("copper_ore", None, Some(10))]);
        // 5 gc_kit (produto do treino; equipável → no pool, como build_pool faria) + 1 minério (insumo).
        let stuff = inv(&[("gc_kit", 5), ("copper_ore", 1)]);
        let mut s = role_state(&k, Role::Crafter, skills_of(|_| {}), &stuff, (0, 0));
        s.market = Some(m);
        s.gold = 500;
        s.hand_gold = 500;
        s.gear_pool = gpool(&[("gc_kit", 5, Source::Inventory)]);
        assert_eq!(current_role_train(&s).and_then(|g| g.product().map(str::to_string)).as_deref(), Some("gc_kit"));
        let sells: Vec<_> = econ_of(&s).into_iter().filter(|c| matches!(c, Candidate::SellSurplus { .. })).collect();
        assert_eq!(sells.len(), 1, "{sells:?}");
        assert!(matches!(&sells[0], Candidate::SellSurplus { plan, .. } if plan.item == "gc_kit" && plan.qty == 5), "{sells:?}");
        // Depósito: poupa o INSUMO do treino, não o produto.
        let mut at_bank = role_state(&k, Role::Crafter, skills_of(|_| {}), &stuff, (5, 5));
        at_bank.inv_count = 90; // força o Deposit
        assert_eq!(decide(&at_bank), Some(Candidate::Deposit));
        assert_eq!(next_step(&Candidate::Deposit, &at_bank), Step::DepositExcept { keep: vec![("copper_ore".into(), 1)] });
        // Vestido continua protegido.
        let mut worn_s = role_state(&k, Role::Crafter, skills_of(|_| {}), &stuff, (0, 0));
        worn_s.market = Some(m);
        worn_s.gold = 500;
        worn_s.loadout = worn(&[(Slot::Ring1, "gc_kit")]);
        assert!(!econ_of(&worn_s).iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "gc_kit")));
    }

    #[test]
    fn role_products_from_earlier_rounds_are_sellable_surplus() {
        use crate::brain::profile::Role;
        // copper_dagger (= CRAFT_TARGET, cadeia legada protegida) foi o produto de uma rodada
        // ANTERIOR (weaponcrafting); a meta de agora é gearcrafting (gc_kit).
        let k = role_world_with(&[("copper_dagger", "weaponcrafting", 1), ("gc_kit", "gearcrafting", 1), ("jc_kit", "jewelrycrafting", 1)]);
        let m = mk_market(&[], &[npc_item("copper_dagger", None, Some(10))]);
        let daggers = inv(&[("copper_dagger", 5)]);
        let sk = skills_of(|s| s.weaponcrafting = 3);
        let mut s = role_state(&k, Role::Crafter, sk, &daggers, (0, 0));
        s.market = Some(m);
        s.gold = 500;
        s.hand_gold = 500;
        assert_eq!(current_role_train(&s).and_then(|g| g.product().map(str::to_string)).as_deref(), Some("gc_kit"));
        let sells_dagger = |s: &WorldState| econ_of(s).iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "copper_dagger"));
        // Controle: sem o registro da sessão a cadeia legada protege a adaga.
        assert!(!sells_dagger(&s));
        let seen = vec!["copper_dagger".to_string()];
        s.role_junk = &seen;
        assert!(sells_dagger(&s), "produto de rodada anterior é lixo");
        // No pool de gear continua protegido (só o produto ATUAL sai do pool).
        s.gear_pool = gpool(&[("copper_dagger", 5, Source::Inventory)]);
        assert!(!sells_dagger(&s));
    }

    // ---------------- Quadro de pedidos (slice 5, Task 4) ----------------

    fn view(v: BoardView) -> &'static BoardView { Box::leak(Box::new(v)) }
    fn smith_sk() -> Skills { Skills { mining: 1, weaponcrafting: 3, ..Default::default() } }
    fn with_producer(extra: impl FnOnce(&mut BoardView)) -> &'static BoardView {
        let mut v = BoardView { producers: vec![("smith".into(), smith_sk())], ..Default::default() };
        extra(&mut v);
        view(v)
    }
    fn req(id: u64, item: &str, qty: i32, requester: &str, state: crate::brain::account::RequestState) -> Request {
        Request { id, item: item.into(), qty, requester: requester.into(), posted_tick: 0, state, touched_tick: 0, delivered: 0, for_fighter: false }
    }
    fn is_train(c: &Option<Candidate>) -> bool { matches!(c, Some(Candidate::Train { .. })) }

    #[test]
    fn requester_posts_when_craft_skill_missing_and_producer_exists() {
        // Espada exige weaponcrafting 3; o lutador tem 1. Sem quadro: treina (slice 3).
        let k = deep_world(3, 2, 3);
        let s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        let goal = current_gear_goal(&s);
        assert!(is_train(&decide(&s)), "{:?}", decide(&s));
        assert_eq!(requested_item(&s, goal.as_ref()), None);
        // Com um produtor (smith, weaponcrafting 3) na conta: pede a ESPADA (o nó bloqueado) e não
        // treina nem gasta a meta — o resto segue (luta/coleta).
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|_| {}));
        assert_eq!(requested_item(&s, goal.as_ref()), Some(("copper_sword".to_string(), 1)));
        let d = decide(&s);
        assert!(!is_train(&d) && !d.as_ref().is_some_and(is_gear_candidate), "{d:?}");
        // Pedido meu já ativo (Open/Claimed/Ready sem o item visível ainda): continua esperando.
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|v| v.mine = vec![req(1, "copper_sword", 1, "me", crate::brain::account::RequestState::Open)]));
        assert!(!is_train(&decide(&s)));
        // Quando o item aparece no banco: o resolvedor sozinho dá o saque.
        let bank = [ItemStack { code: "copper_sword".into(), quantity: 1 }];
        let mut s = deep_state(&k, &[], &bank, (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|_| {}));
        assert_eq!(requested_item(&s, goal.as_ref()), None);
    }

    #[test]
    fn request_without_possible_producer_expires_and_goal_falls_back() {
        let k = deep_world(3, 2, 3);
        let goal = current_gear_goal(&deep_state(&k, &[], &[], (0, 0), 100, crafter(1)));
        // Produtor que NÃO alcança a receita (weaponcrafting 1): ninguém pode → treina, não pede.
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(view(BoardView { producers: vec![("smith".into(), crafter(1))], ..Default::default() }));
        assert_eq!(requested_item(&s, goal.as_ref()), None);
        assert!(is_train(&decide(&s)));
        // O pedido expirou (cooldown de repostagem): volta ao comportamento antigo, mesmo com produtor.
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|v| v.cooldown = vec!["copper_sword".into()]));
        assert_eq!(requested_item(&s, goal.as_ref()), None, "não reposta durante o cooldown");
        assert!(is_train(&decide(&s)));
        // Lacuna de COLETA (não de craft) nunca vira pedido: o treino a resolve.
        assert!(!waits_for_request(&s, "copper_ore", 1));
    }

    #[test]
    fn single_character_board_is_inert() {
        // Vista vazia (1 personagem: nenhum outro produtor, nenhum pedido) == sem quadro.
        let k = deep_world(3, 2, 3);
        for (inv0, wc) in [(vec![], 1), (vec![("copper_ore", 3)], 3), (vec![("copper_bar", 2)], 3)] {
            let i = slots(&bmap(&inv0));
            let a = deep_state(&k, &i, &[], (0, 0), 100, crafter(wc));
            let mut b = deep_state(&k, &i, &[], (0, 0), 100, crafter(wc));
            b.board = Some(view(BoardView::default()));
            assert_eq!(decide(&a), decide(&b));
            assert_eq!(requested_item(&b, current_gear_goal(&b).as_ref()), None);
        }
    }

    #[test]
    fn producer_fulfills_claim_and_deposits_product() {
        use crate::brain::account::RequestState;
        use crate::brain::profile::Role;
        let k = deep_world(3, 2, 3);
        let claim = req(7, "copper_sword", 1, "fighter", RequestState::Claimed { by: "smith".into() });
        let board = view(BoardView { claim: Some(claim.clone()), ..Default::default() });
        // Inventário vazio: coleta o minério da cadeia (skills DELE). (A espada não é meta de gear
        // dele aqui: skip — senão a meta própria, em preempção, viria antes.)
        let no_self = Box::leak(Box::new(vec!["copper_sword".to_string()]));
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, smith_sk());
        s.skip_gear = no_self;
        s.profile = role_prof(Role::Crafter);
        s.board = Some(board);
        let d = decide(&s).unwrap();
        assert!(matches!(&d, Candidate::FulfillRequest { request_id: 7, step: FulfillStep::Gather { .. }, .. }), "{d:?}");
        assert!((score(&d, &s) - FULFILL_SCORE).abs() < 1e-12);
        // Barras no banco: saca.
        let bank = [ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let mut s = deep_state(&k, &[], &bank, (0, 0), 100, smith_sk());
        s.profile = role_prof(Role::Crafter);
        s.board = Some(board);
        s.skip_gear = no_self;
        assert!(matches!(decide(&s), Some(Candidate::FulfillRequest { step: FulfillStep::Withdraw(_), .. })), "{:?}", decide(&s));
        // Fighter/Generalist nunca produzem (mesmo com um claim "fantasma").
        let mut s = deep_state(&k, &[], &bank, (0, 0), 100, smith_sk());
        s.board = Some(board);
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::FulfillRequest { .. })));
    }

    #[test]
    fn deposit_of_product_not_blocked_by_keep_set() {
        use crate::brain::account::RequestState;
        use crate::brain::profile::Role;
        let k = deep_world(3, 2, 3);
        let claim = req(7, "copper_sword", 1, "fighter", RequestState::Claimed { by: "smith".into() });
        let board = view(BoardView { claim: Some(claim), ..Default::default() });
        // Produto na mão (+ 1 barra e 1 minério): o passo do pedido deposita SÓ o produto.
        let i = inv(&[("copper_sword", 1), ("copper_bar", 1), ("copper_ore", 2)]);
        let mut s = deep_state(&k, &i, &[], (5, 5), 100, smith_sk());
        s.profile = role_prof(Role::Crafter);
        s.board = Some(board);
        let d = decide(&s).unwrap();
        assert!(matches!(&d, Candidate::FulfillRequest { step: FulfillStep::Deposit, .. }), "{d:?}");
        assert_eq!(next_step(&d, &s), Step::DepositExcept { keep: vec![("copper_bar".into(), 1), ("copper_ore".into(), 2)] });
        // Longe do banco: vai até ele.
        s.pos = (0, 0);
        assert_eq!(next_step(&d, &s), Step::Move { x: 5, y: 5 });
        // O Deposit comum (mochila cheia) poupa os insumos do pedido mas NUNCA o produto.
        let mut full = deep_state(&k, &i, &[], (5, 5), 100, smith_sk());
        full.profile = role_prof(Role::Crafter);
        full.board = Some(board);
        full.inv_count = 95;
        match next_step(&Candidate::Deposit, &full) {
            Step::DepositExcept { keep } => assert!(keep.iter().all(|(c, _)| c != "copper_sword"), "{keep:?}"),
            Step::Deposit => {}
            other => panic!("{other:?}"),
        }
        // A venda nunca leva a cadeia do pedido (produto incluso).
        let m = mk_market(&[], &[npc_item("copper_sword", None, Some(500)), npc_item("copper_bar", None, Some(500))]);
        let mut sell = deep_state(&k, &i, &[], (0, 0), 100, smith_sk());
        sell.profile = role_prof(Role::Crafter);
        sell.board = Some(board);
        sell.market = Some(m);
        sell.gold = 1_000;
        sell.hand_gold = 1_000;
        assert!(!econ_of(&sell).iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "copper_sword" || plan.item == "copper_bar")),
            "{:?}", econ_of(&sell));
    }

    #[test]
    fn reserved_items_never_sold_or_consumed_by_others() {
        let k = deep_world(3, 2, 3);
        let m = mk_market(&[], &[npc_item("feather", None, Some(50))]);
        let i = inv(&[("feather", 5)]);
        let base = |board: Option<&'static BoardView>| {
            let mut s = deep_state(&k, &i, &[], (0, 0), 100, crafter(1));
            s.market = Some(m);
            s.gold = 1_000;
            s.hand_gold = 1_000;
            s.board = board;
            econ_of(&s).into_iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "feather"))
        };
        assert!(base(None), "controle: feather é vendável");
        assert!(!base(Some(view(BoardView { reserved_codes: vec!["feather".into()], ..Default::default() }))),
            "código reservado nunca vai à venda");
        // Consumo: 2 barras no banco reservadas para OUTRO; a vista do banco deste personagem (a
        // que o live_loop monta) não as tem → o resolvedor coleta em vez de sacar.
        let bank = [ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let mine = crate::brain::requests::bank_minus_reserved(&bank, &[("copper_bar".into(), 2)]);
        let s = deep_state(&k, &[], &mine, (0, 0), 100, crafter(3));
        assert_eq!(gear_cand(&s), Some(Candidate::GearGather { code: "copper_rocks".into(), tile: (2, 0) }));
        let s = deep_state(&k, &[], &bank, (0, 0), 100, crafter(3));
        assert!(matches!(decide(&s), Some(Candidate::GearWithdraw { .. })), "o solicitante (sem desconto) saca: {:?}", decide(&s));
    }

    #[test]
    fn producer_fulfilling_a_fighter_outranks_its_achievement_goal() {
        // Review final, I4: com o passo de conquista a 0.585, o pedido (0.509) nunca rodava — o
        // produtor não fabricava para os lutadores. Pedido de um Fighter → FULFILL_FIGHTER_SCORE.
        use crate::brain::account::RequestState;
        use crate::brain::profile::Role;
        let k = deep_world(3, 2, 3);
        let no_self = Box::leak(Box::new(vec!["copper_sword".to_string()]));
        let score_for = |for_fighter: bool| {
            let mut claim = req(7, "copper_sword", 1, "fighter", RequestState::Claimed { by: "smith".into() });
            claim.for_fighter = for_fighter;
            let board = view(BoardView { claim: Some(claim), ..Default::default() });
            let mut s = deep_state(&k, &[], &[], (0, 0), 100, smith_sk());
            s.skip_gear = no_self;
            s.profile = role_prof(Role::Crafter);
            s.board = Some(board);
            let d = decide(&s).unwrap();
            assert!(matches!(&d, Candidate::FulfillRequest { request_id: 7, .. }), "{d:?}");
            score(&d, &s)
        };
        assert!((score_for(true) - FULFILL_FIGHTER_SCORE).abs() < 1e-12);
        assert!((score_for(false) - FULFILL_SCORE).abs() < 1e-12, "outro solicitante: inalterado");
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn fulfill_fighter_score_sits_between_achievement_and_gear_preempt() {
        assert!(FULFILL_FIGHTER_SCORE > ACHIEVEMENT_SCORE);
        assert!(FULFILL_FIGHTER_SCORE < PREEMPT_TRAIN && FULFILL_FIGHTER_SCORE < GEAR_PREEMPT_SCORE);
        assert!(FULFILL_FIGHTER_SCORE < ACCEPT_TASK_SCORE - 0.002 && FULFILL_FIGHTER_SCORE < EQUIP_LOADOUT_SCORE);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn fulfill_score_sits_between_role_and_sell_active() {
        assert!(FULFILL_SCORE > ROLE_TRAIN_SCORE && FULFILL_SCORE > ROLE_GATHER_SCORE);
        assert!(FULFILL_SCORE < SELL_SCORE_ACTIVE);
        for d in [0.505, 0.508, 0.51] { assert!((FULFILL_SCORE - d).abs() > 1e-9, "distinto de {d}"); }
        for above in [TRAIN_SCORE, GEAR_GATHER_SCORE, GEAR_CRAFT_SCORE, GEAR_BUY_SCORE, GEAR_WITHDRAW_SCORE,
                      REST_TO_FIGHT_SCORE, TASK_FIGHT_SCORE, TASK_GATHER_SCORE, CRAFT_SCORE, EQUIP_LOADOUT_SCORE,
                      PREEMPT_TRAIN, PREEMPT_WITHDRAW] {
            assert!(FULFILL_SCORE < above);
        }
    }

    #[test]
    fn expired_ready_request_releases_reservation_and_item_becomes_sellable() {
        use crate::brain::account::{RequestBoard, REQUEST_TTL};
        let k = deep_world(3, 2, 3);
        let m = mk_market(&[], &[npc_item("feather", None, Some(50))]);
        let i = inv(&[("feather", 5)]);
        let mut b = RequestBoard::default();
        let id = b.post("feather", 5, "fighter", 0).unwrap();
        b.mark_ready(id, 0);
        let sells = |v: BoardView| {
            let mut s = deep_state(&k, &i, &[], (0, 0), 100, crafter(1));
            s.market = Some(m);
            s.gold = 1_000;
            s.hand_gold = 1_000;
            s.board = Some(view(v));
            econ_of(&s).into_iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "feather"))
        };
        assert!(!sells(b.view("miner", 1)), "reservado: ninguém vende");
        b.expire(REQUEST_TTL);
        assert!(sells(b.view("miner", REQUEST_TTL)), "expirou pronto: a reserva sai e o item volta a ser vendável");
    }

    #[test]
    fn requester_does_not_repost_during_cooldown() {
        use crate::brain::account::{RequestBoard, REPOST_COOLDOWN_TICKS, REQUEST_TTL};
        let k = deep_world(3, 2, 3);
        let mut b = RequestBoard::default();
        b.register("smith", true, smith_sk());
        b.post("copper_sword", 1, "me", 0).unwrap();
        b.expire(REQUEST_TTL);
        let goal = current_gear_goal(&deep_state(&k, &[], &[], (0, 0), 100, crafter(1)));
        let at = |now: u64| {
            let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
            s.board = Some(view(b.view("me", now)));
            (requested_item(&s, goal.as_ref()), is_train(&decide(&s)))
        };
        assert_eq!(at(REQUEST_TTL + 1), (None, true), "cooldown: treina, não reposta");
        assert_eq!(at(REQUEST_TTL + REPOST_COOLDOWN_TICKS), (Some(("copper_sword".into(), 1)), false), "depois do cooldown pede de novo");
    }

    // ---------------- fix da review: entrega parcial ----------------

    #[test]
    fn producer_does_not_see_or_withdraw_its_own_delivered_units() {
        use crate::brain::account::RequestBoard;
        use crate::brain::profile::Role;
        let k = deep_world(3, 2, 3);
        // Pedido de 10 barras; o produtor já depositou 4 (estão no banco).
        let mut b = RequestBoard::default();
        let id = b.post("copper_bar", 10, "fighter", 0).unwrap();
        b.claim(id, "smith", 0);
        b.deliver(id, "smith", 4, 1);
        let bank = [ItemStack { code: "copper_bar".into(), quantity: 4 }];
        // A vista do banco do produtor (a do live_loop) não tem as próprias unidades entregues.
        let mine = crate::brain::requests::bank_minus_reserved(&bank, &b.reservations_against("smith"));
        assert!(mine.is_empty(), "{:?}", mine.iter().map(|x| (&x.code, x.quantity)).collect::<Vec<_>>());
        let v = b.view("smith", 1);
        let mut s = deep_state(&k, &[], &mine, (0, 0), 100, smith_sk());
        s.profile = role_prof(Role::Crafter);
        s.skip_gear = Box::leak(Box::new(vec!["copper_sword".to_string()]));
        s.board = Some(view(v));
        let d = decide(&s).unwrap();
        assert!(matches!(&d, Candidate::FulfillRequest { qty: 6, step: FulfillStep::Gather { .. }, .. }), "faz só as 6 que faltam, sem sacar as suas: {d:?}");
        // O solicitante vê as 4.
        assert_eq!(crate::brain::requests::bank_minus_reserved(&bank, &b.reservations_against("fighter")).len(), 1);
    }

    #[test]
    fn product_deposit_waits_while_bank_full() {
        use crate::brain::account::RequestState;
        use crate::brain::profile::Role;
        let k = deep_world(3, 2, 3);
        let claim = req(7, "copper_sword", 1, "fighter", RequestState::Claimed { by: "smith".into() });
        let i = inv(&[("copper_sword", 1), ("copper_ore", 2), ("feather", 80)]);
        let mut s = deep_state(&k, &i, &[], (5, 5), 100, smith_sk());
        s.profile = role_prof(Role::Crafter);
        s.board = Some(view(BoardView { claim: Some(claim.clone()), deposit_blocked: true, ..Default::default() }));
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::FulfillRequest { .. })));
        assert!(!fulfill_possible(&s));
        match next_step(&Candidate::Deposit, &s) {
            Step::DepositExcept { keep } => assert!(keep.iter().any(|(c, _)| c == "copper_sword"), "produto protegido na mão: {keep:?}"),
            other => panic!("{other:?}"),
        }
        s.board = Some(view(BoardView { claim: Some(claim), ..Default::default() }));
        assert!(fulfill_possible(&s));
    }

    // ---------------- review final da slice 5: banco cheio (C1) ----------------

    #[test]
    fn no_deposit_loop_when_only_blocked_codes_remain() {
        let k = deep_world(3, 2, 3);
        let full = inv(&[("feather", 90)]);
        let blocked = Box::leak(Box::new(vec!["feather".to_string()]));
        let mut s = deep_state(&k, &full, &[], (5, 5), 100, crafter(1));
        assert_eq!(decide(&s), Some(Candidate::Deposit), "controle: mochila cheia deposita");
        s.bank_full_codes = blocked;
        assert_eq!(score(&Candidate::Deposit, &s), 0.0, "só códigos que não cabem: o Deposit não pontua");
        assert_ne!(decide(&s), Some(Candidate::Deposit));
        // Re-review: bloqueado + código POUPADO (copper_ore é da cadeia da meta de gear): o passo real
        // não depositaria nada — o Deposit não pontua e a venda volta a valer (antes: laço quente).
        let mixed = inv(&[("feather", 80), ("copper_ore", 10)]);
        let mut s = deep_state(&k, &mixed, &[], (5, 5), 100, crafter(1));
        s.bank_full_codes = blocked;
        assert_eq!(score(&Candidate::Deposit, &s), 0.0, "{:?}", next_step(&Candidate::Deposit, &s));
        assert!(!deposit_can_progress(&s));
        // Com um código que nem é poupado nem bloqueado: deposita, sem tentar o que não cabe.
        let other = inv(&[("feather", 80), ("iron_bar", 10)]);
        let mut s = deep_state(&k, &other, &[], (5, 5), 100, crafter(1));
        s.bank_full_codes = blocked;
        assert!(score(&Candidate::Deposit, &s) > 0.5);
        match next_step(&Candidate::Deposit, &s) {
            Step::DepositExcept { keep } => assert!(keep.contains(&("feather".to_string(), 80)) && !keep.iter().any(|(c, _)| c == "iron_bar"), "{keep:?}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_gather_or_fight_emitted_when_inventory_has_no_room() {
        // Mochila 100/100: coletar/lutar daria 497 (estado, não falha) — nada disso é emitido.
        let k = deep_world(3, 2, 3);
        let full = inv(&[("feather", 100)]);
        let mut s = deep_state(&k, &full, &[], (0, 0), 100, crafter(1));
        s.stats.attack = [50, 50, 50, 50];
        let gathers_or_fights = |s: &WorldState| candidates(s).filter(|c| matches!(next_step(c, s), Step::Gather | Step::Fight)
            || matches!(c, Candidate::Gather { .. } | Candidate::Fight { .. } | Candidate::GearGather { .. } | Candidate::TaskGather { .. }
                | Candidate::Train { action: crate::brain::training::TrainAction::Gather { .. }, .. })).count();
        assert_eq!(gathers_or_fights(&s), 0, "{:?}", candidates(&s).collect::<Vec<_>>());
        // Com 1 vaga: volta o normal.
        let room = inv(&[("feather", 99)]);
        let s = deep_state(&k, &room, &[], (0, 0), 100, crafter(1));
        assert!(gathers_or_fights(&s) > 0);
    }

    #[test]
    fn sell_allowed_when_full_and_bank_full() {
        let k = deep_world(3, 2, 3);
        let m = mk_market(&[], &[npc_item("feather", None, Some(5))]);
        let full = inv(&[("feather", 90)]);
        let mk = |blocked: &'static [String]| {
            let mut s = deep_state(&k, &full, &[], (0, 0), 100, crafter(1));
            s.market = Some(m);
            s.gold = 1_000;
            s.hand_gold = 1_000;
            s.bank_full_codes = blocked;
            s.skip_gear = Box::leak(Box::new(vec!["copper_sword".to_string()])); // sem meta de gear em preempção
            s
        };
        assert!(econ_of(&mk(&[])).is_empty(), "controle (slice 4): mochila cheia → o Deposit cuida, sem venda");
        let blocked: &'static [String] = Box::leak(Box::new(vec!["feather".to_string()]));
        let s = mk(blocked);
        assert!(econ_of(&s).iter().any(|c| matches!(c, Candidate::SellSurplus { plan, .. } if plan.item == "feather")), "{:?}", econ_of(&s));
        assert!(matches!(decide(&s), Some(Candidate::SellSurplus { .. })), "{:?}", decide(&s));
    }

    #[test]
    fn requester_does_not_wait_for_producer_that_skipped_the_item() {
        use crate::brain::account::RequestState;
        let k = deep_world(3, 2, 3);
        let goal = current_gear_goal(&deep_state(&k, &[], &[], (0, 0), 100, crafter(1)));
        // O único produtor capaz pôs a espada no skip dele: não posta, treina (comportamento antigo).
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|v| v.skipped = vec![("copper_sword".into(), "smith".into())]));
        assert_eq!(requested_item(&s, goal.as_ref()), None);
        assert!(is_train(&decide(&s)));
        // Pedido meu Open já postado, ninguém capaz o pega: cai no treino já (não espera o TTL).
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|v| {
            v.skipped = vec![("copper_sword".into(), "smith".into())];
            v.mine = vec![req(1, "copper_sword", 1, "me", RequestState::Open)];
        }));
        assert!(is_train(&decide(&s)));
        // Claimed por alguém: continua esperando.
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(1));
        s.board = Some(with_producer(|v| {
            v.skipped = vec![("copper_sword".into(), "smith".into())];
            v.mine = vec![req(1, "copper_sword", 1, "me", RequestState::Claimed { by: "smith2".into() })];
        }));
        assert!(!is_train(&decide(&s)));
    }

    // ---------------- re-check: staging com banco cheio ----------------

    #[test]
    fn gear_stage_not_emitted_when_nothing_can_be_deposited() {
        // Probe: weaponcrafting 3, mochila 8/10 só com `junk` (banco cheio para junk), 2 barras no
        // banco. O saque não cabe (75%) e o staging só depositaria junk — que não entra: sem GearStage.
        let k = deep_world(3, 2, 3);
        let bank = [ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let junk = inv(&[("junk", 8)]);
        let mut s = deep_state(&k, &junk, &bank, (5, 5), 10, crafter(3));
        assert!(candidates(&s).any(|c| matches!(c, Candidate::GearStage { .. })), "controle: sem bloqueio, faz staging");
        s.bank_full_codes = Box::leak(Box::new(vec!["junk".to_string()]));
        assert!(!candidates(&s).any(|c| matches!(c, Candidate::GearStage { .. })), "{:?}", candidates(&s).collect::<Vec<_>>());
        // Com um código depositável a mais: staging volta, guardando o bloqueado inteiro.
        let mixed = inv(&[("junk", 6), ("feather", 2)]);
        let mut s = deep_state(&k, &mixed, &bank, (5, 5), 10, crafter(3));
        s.bank_full_codes = Box::leak(Box::new(vec!["junk".to_string()]));
        let st = candidates(&s).find(|c| matches!(c, Candidate::GearStage { .. }));
        assert!(matches!(&st, Some(Candidate::GearStage { keep }) if keep.contains(&("junk".to_string(), 6))), "{st:?}");
    }

    #[test]
    fn role_and_fulfill_stage_respect_blocked_codes() {
        use crate::brain::account::RequestState;
        use crate::brain::profile::Role;
        let k = deep_world(3, 2, 3);
        let bank = [ItemStack { code: "copper_bar".into(), quantity: 2 }];
        let junk = inv(&[("junk", 8)]);
        let claim = req(7, "copper_sword", 1, "fighter", RequestState::Claimed { by: "smith".into() });
        let board = view(BoardView { claim: Some(claim), ..Default::default() });
        let mut s = deep_state(&k, &junk, &bank, (5, 5), 10, smith_sk());
        s.profile = role_prof(Role::Crafter);
        s.board = Some(board);
        s.skip_gear = Box::leak(Box::new(vec!["copper_sword".to_string()]));
        let is_stage = |c: &Candidate| matches!(c, Candidate::FulfillRequest { step: FulfillStep::Stage(_), .. } | Candidate::RoleTrain { step: RoleTrainStep::Stage(_), .. });
        assert!(candidates(&s).any(|c| is_stage(&c)), "controle: staging do pedido");
        s.bank_full_codes = Box::leak(Box::new(vec!["junk".to_string()]));
        assert!(!candidates(&s).any(|c| is_stage(&c)), "{:?}", candidates(&s).collect::<Vec<_>>());
        // O staging do treino de papel usa o mesmo stage_keep: nada a depositar → None.
        assert_eq!(stage_keep(&s, &chain_per_craft(&k, "copper_sword")), None);
    }

    // ---------------- pin forte (Stage 3, Task 3) ----------------

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn pinned_achieve_beats_preemptive_gear_fighter_fulfill_and_role_train_but_yields_to_urgent_rest_and_deposit() {
        use crate::brain::account::RequestState;
        use crate::brain::achieve::{GoalView, PINNED_ACHIEVEMENT_SCORE};
        use crate::brain::profile::Role;
        use crate::planner::cost::WorkKind;
        use crate::planner::rank::Goal;

        let k = deep_world(3, 2, 3);
        let pin_goal = Box::leak(Box::new(Goal {
            achievement: "ores".into(),
            objective: 0,
            kind: WorkKind::Gather { item: "copper_ore".into(), resource: "copper_rocks".into() },
            prerequisite: None,
            value: 1.0,
            since: 0,
        }));
        let gv = Some(GoalView { goal: pin_goal, remaining: 10, pinned: true });

        // 1. Vence preempção de gear (≤ 0.5902): smith com copper_sword como meta de gear em preempção.
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, crafter(3));
        s.achievement = gv;
        let d = decide(&s).unwrap();
        assert!(matches!(d, Candidate::Achieve { .. }), "pin (0.62) vence gear preempt (≤0.5902): {d:?}");
        assert!((score(&d, &s) - PINNED_ACHIEVEMENT_SCORE).abs() < 1e-12);

        // 2. Vence FulfillRequest de um Fighter (0.586) e RoleTrain (0.508).
        let mut claim = req(7, "copper_sword", 1, "fighter", RequestState::Claimed { by: "smith".into() });
        claim.for_fighter = true;
        let board = view(BoardView { claim: Some(claim), ..Default::default() });
        let mut s = deep_state(&k, &[], &[], (0, 0), 100, smith_sk());
        s.skip_gear = Box::leak(Box::new(vec!["copper_sword".to_string()]));
        s.profile = role_prof(Role::Crafter);
        s.board = Some(board);
        s.achievement = gv;
        let d = decide(&s).unwrap();
        assert!(matches!(d, Candidate::Achieve { .. }), "pin vence FulfillRequest de fighter e RoleTrain: {d:?}");

        // 3. Cede para Rest urgente (HP 15% → rampa ~0.786 > 0.62).
        let mut s_rest = deep_state(&k, &[], &[], (0, 0), 100, smith_sk());
        s_rest.hp = 15;
        s_rest.max_hp = 100;
        s_rest.stats.hp = 15;
        s_rest.achievement = gv;
        assert_eq!(decide(&s_rest), Some(Candidate::Rest), "HP 15% vence pin");

        // 4. Cede para Deposit com mochila a 95% (rampa 0.875 > 0.62).
        let full_inv = inv(&[("feather", 95)]);
        let mut s_dep = deep_state(&k, &full_inv, &[], (0, 0), 100, smith_sk());
        s_dep.achievement = gv;
        assert_eq!(decide(&s_dep), Some(Candidate::Deposit), "mochila 95% vence pin");

        // 5. Ordenação das constantes do pin forte.
        assert!(PINNED_ACHIEVEMENT_SCORE > ACCEPT_TASK_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE > PREEMPT_WITHDRAW);
        assert!(PINNED_ACHIEVEMENT_SCORE > FULFILL_FIGHTER_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE > ACHIEVEMENT_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE > ROLE_TRAIN_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE > ROLE_GATHER_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE < EQUIP_LOADOUT_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE < COMPLETE_TASK_SCORE);
        assert!(PINNED_ACHIEVEMENT_SCORE < TRADE_TASK_SCORE);
    }
}
