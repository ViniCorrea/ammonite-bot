// Modelo de custo das conquistas (slice 6, Task 2). Função pura: dado o mundo (Knowledge),
// o mercado/NPCs, os personagens e UM objetivo de conquista, estima os SEGUNDOS de trabalho que
// faltam (e quem pode executar) ou diz por que está bloqueado (e o pré-requisito mais barato).
//
// Regras gerais (v1):
// - Estimativas independem da posição: viagem é um custo médio fixo (AVG_TRAVEL_TILES), nunca a
//   distância real do personagem — senão o ranking mudaria conforme ele anda (thrash).
// - Nada divide por zero: taxa 0, quantidade 0, XP 0, sem fonte → Blocked, nunca inf/NaN.
// - Determinístico: empates por nome do personagem / código do item ou monstro.
// - `remaining ≤ 0` → Work{0 s, Done}: objetivo já cumprido não custa nada.
// - Segundos = UM personagem sozinho (o melhor). Quem divide o trabalho entre vários é a Task 3.
//
// PERF: roda a cada PLAN_REFRESH_TICKS (50) ticks de conta, ~91 conquistas × objetivos × 5
// personagens. O caro é o combate: best_loadout (milhares de estimate_fight) + Monte Carlo
// (200 lutas) por (personagem, monstro); combat_level/task/drops varrem vários monstros. Pior
// caso ~centenas de buscas → dezenas a centenas de ms por refresh — irrelevante frente ao
// cooldown (o bot é I/O-bound). Se pesar: cache de kill_cost por (personagem, monstro) válido
// durante UM refresh (o gear e o pool não mudam dentro dele), compartilhado entre objetivos.
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::brain::loadout::{gear_plan, GearPlanInput, best_loadout, build_pool, loadout_stats, GearPool};
use crate::brain::training::best_training;
use crate::gear::{GearStats, Loadout, Slot};
use crate::models::{Character, InventorySlot, ItemStack, Skills};
use crate::world::knowledge::{fight_accepted, Knowledge, SAFE_FINAL_HP_FRAC};
use crate::world::market::Market;
use crate::world::models::{DropRate, Monster, NpcItem, Objective, Resource};
use crate::world::resolver::{resolve, Owned};
use crate::world::skills::{max_xp_at, SkillXp};

// ---- Segundos por ação ----

/// Segundos por ação, v1. Fonte: medianas de cooldown da captura real (logs/api-capture.jsonl,
/// spec slice 6 "Facts"): coleta 30, luta 17 (10–42), descanso 65, movimento ~5 por tile (mediana
/// de um move 30, mínimo 5), craft 5, banco/equip/troca/task 3. `use`/`recycle` sem medição ao
/// vivo: assumidos 3 como as outras ações curtas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecondsPerAction {
    /// Coleta num recurso de nível 1 (medido); o custo por nível é gather_seconds.
    pub gather: f64,
    /// Mediana geral de luta. O custo de uma luta específica usa os turnos previstos
    /// (FIGHT_SECONDS_PER_TURN); este número é a referência de calibração.
    pub fight: f64,
    /// Descanso de HP quase cheio (mediana; referência). O custo por luta usa REST_SECONDS_PER_HP.
    pub rest: f64,
    pub move_per_tile: f64,
    pub move_min: f64,
    pub craft: f64,
    pub bank: f64,
    pub equip: f64,
    pub trade: f64,
    pub task: f64,
    pub use_item: f64,
    pub recycle: f64,
}

impl SecondsPerAction {
    pub const V1: SecondsPerAction = SecondsPerAction {
        gather: 30.0, fight: 17.0, rest: 65.0, move_per_tile: 5.0, move_min: 5.0, craft: 5.0,
        bank: 3.0, equip: 3.0, trade: 3.0, task: 3.0, use_item: 3.0, recycle: 3.0,
    };

    /// Um movimento de `tiles` tiles: 5 s por tile, mínimo 5 s.
    pub fn travel(&self, tiles: i32) -> f64 {
        (tiles.max(0) as f64 * self.move_per_tile).max(self.move_min)
    }
}

const S: SecondsPerAction = SecondsPerAction::V1;

/// Segundos de cooldown por TURNO de luta (turno = ação de um dos lados). Captura real: o
/// cooldown da luta é exatamente 2 × `turns` da resposta (chicken 7 → 14 s, red_slime 9 → 17,
/// sheep 15 → 30, yellow_slime 19 → 38). O simulador devolve os MEUS golpes (`Outcome.turns`);
/// o total de turnos é ~2× isso (o monstro bate entre os meus golpes), então luta ≈ 2 × 2 × turns
/// (chicken com water_bow: 4 golpes → 16 s, real 14 s; conservador em ≤ 2 s; haste ignorado).
pub const FIGHT_SECONDS_PER_TURN: f64 = 2.0;
/// Viagem média fixa (tiles) de um trecho qualquer: 6 × 5 s = 30 s = mediana real de um move.
pub const AVG_TRAVEL_TILES: i32 = 6;
/// Lutas entre idas ao banco (os drops enchem o inventário). Ida e volta = 2 moves + 1 depósito.
pub const KILLS_PER_BANK_TRIP: f64 = 50.0;
/// Coletas entre idas ao banco (inventário ~100 itens, folga para outras coisas).
pub const GATHERS_PER_BANK_TRIP: f64 = 80.0;
/// Treino de skill aceito como parte de um objetivo: abaixo de 12 h o treino é somado ao preço;
/// acima, o objetivo fica Blocked com Prereq::TrainSkill de UM nível (vira meta própria), com o
/// preço do caminho inteiro.
pub const TRAINING_BOUND_SECONDS: f64 = 12.0 * 3600.0;
/// Lutas por task de monstro. Captura real (tasks de monstro recebidas): chicken 237, cow 120,
/// sheep 287 → média ~215; 200 é o valor redondo v1 (a Task 5 calibra pelo progresso medido).
pub const TASK_KILLS: f64 = 200.0;
/// Segundos de descanso por HP recuperado. Captura real (cooldown de rest × hp_restored):
/// 98 HP → 51 s, 120 → 60, 134 → 67, 146 → 73 (≈ 0,5 s/HP), 204 → 64 (≈ 0,31 s/HP, outro
/// personagem). A regra "1 s por 5 HP" (0,2 s/HP) é DESMENTIDA pela captura; usamos a pior taxa
/// observada (0,5 s/HP), conservador. Descansos curtos têm piso (~50 s), mas o bot descansa só
/// com HP baixo, então o custo amortizado por HP perdido fica ~0,5 s.
pub const REST_SECONDS_PER_HP: f64 = 0.5;
/// Fração dos insumos que a reciclagem devolve (crédito grosseiro sobre a obtenção dos insumos).
pub const RECYCLE_RETURN_FRAC: f64 = 1.0 / 3.0;
/// Moedas de task por task concluída (doc: 2 a 5 conforme o nível; média grosseira).
pub const TASK_COINS_PER_TASK: f64 = 3.0;
/// Unidades por ação de compra/venda no NPC (a ação aceita `quantity`; limite do inventário).
pub const NPC_TRADE_BATCH: f64 = 100.0;
/// Nível máximo de personagem no jogo (combat_level além disso não tem XP a ganhar).
const MAX_LEVEL: i32 = 50;
/// Profundidade da obtenção recursiva de itens (craft de craft...). Cadeias reais têm 3-4.
const ACQUIRE_MAX_DEPTH: usize = 5;
/// Skills cujos itens são recicláveis (equipamento). O ciclo de reciclagem usa a receita mais
/// barata delas (copper_dagger-like).
const RECYCLE_SKILLS: [&str; 3] = ["weaponcrafting", "gearcrafting", "jewelrycrafting"];

fn avg_move() -> f64 { S.travel(AVG_TRAVEL_TILES) }
/// Segundos de UMA coleta num recurso de nível `level`: 30 + nível / 2. Só o nível 1 foi medido
/// (copper_rocks/ash_tree: sempre 30 s em ~1100 coletas da captura); o acréscimo por nível é a
/// regra v1 pedida na revisão, a confirmar ao vivo nos recursos mais altos.
fn gather_seconds(level: i32) -> f64 { S.gather + level.max(0) as f64 / 2.0 }
/// Uma coleta mais a ida ao banco amortizada.
fn per_gather(level: i32) -> f64 { gather_seconds(level) + bank_trip() / GATHERS_PER_BANK_TRIP }
// Ida e volta ao banco com depósito.
fn bank_trip() -> f64 { 2.0 * avg_move() + S.bank }
/// Fração do descanso "quase cheio" (S.rest, 65 s) cobrada por luta no piso do trabalho travado: um
/// monstro recém-destravado fica no limite do gate seguro (termina com ≥ 30% do HP), então cada
/// luta custa uns ~50% de HP de descanso — metade do descanso mediano.
pub const LOCKED_REST_FRAC: f64 = 0.5;
/// Segundos por kill no piso do trabalho travado (sem simulador: o personagem ainda não vence):
/// luta mediana (17 s) + LOCKED_REST_FRAC × descanso + banco amortizado (≈ 50,8 s).
fn locked_kill_seconds() -> f64 { S.fight + LOCKED_REST_FRAC * S.rest + bank_trip() / KILLS_PER_BANK_TRIP }

// ---- Visão do personagem ----

/// O recorte de um personagem que o modelo de custo usa, montado 1x por refresh.
/// `base` = stats SEM gear (Character::base_stats); `base.hp` = HP máximo sem gear.
/// `position` é guardada só para quem RANQUEIA executores depois (Task 3); nenhuma estimativa
/// daqui a lê (estimativas independem da posição).
#[derive(Debug, Clone)]
pub struct CharView {
    pub name: String,
    pub level: i32,
    pub xp: i32,
    pub max_xp: i32,
    pub gold: i32,
    pub skills: Skills,
    pub skill_xp: SkillXp,
    pub base: GearStats,
    pub loadout: Loadout,
    pub pool: GearPool,
    pub inventory: Vec<InventorySlot>,
    // Banco compartilhado da conta: um Arc para os 5 personagens apontarem para a mesma cópia.
    pub bank: Arc<[ItemStack]>,
    pub position: (i32, i32),
    /// Task ativa de MONSTRO (código do monstro), se houver. Task de item não prende o personagem
    /// num monstro, então não entra.
    pub monster_task: Option<String>,
}

impl CharView {
    // PERF: clona inventário e nome (~dezenas de slots) e monta o pool (O(inventário + banco));
    // 1x por personagem por refresh — nada perto do cooldown.
    pub fn from_character(k: &Knowledge, c: &Character, bank: Arc<[ItemStack]>) -> CharView {
        CharView {
            name: c.name.clone(),
            level: c.level,
            xp: c.xp,
            max_xp: c.max_xp,
            gold: c.gold,
            skills: c.skills(),
            skill_xp: c.skill_xp(),
            base: c.base_stats(&|code| k.item(code)),
            loadout: c.loadout(),
            pool: build_pool(k, c, &bank),
            inventory: c.inventory.clone(),
            bank,
            position: (c.x, c.y),
            monster_task: (c.task_type == "monsters" && !c.task.is_empty()).then(|| c.task.clone()),
        }
    }

    /// HP máximo sem gear.
    pub fn hp_base(&self) -> i32 { self.base.hp }

    // Unidades possuídas de `item` (inventário + banco).
    fn owned(&self, item: &str) -> f64 {
        let inv: i64 = self.inventory.iter().filter(|s| s.code == item).map(|s| s.quantity.max(0) as i64).sum();
        let bank: i64 = self.bank.iter().filter(|s| s.code == item).map(|s| s.quantity.max(0) as i64).sum();
        (inv + bank) as f64
    }
}

// ---- Saída ----

/// O que fazer para avançar o objetivo (a Task 4 transforma em candidatos da L1).
/// `Hash`: a distribuição (rank::assign) usa o tipo de trabalho como chave de vaga.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WorkKind {
    Kill { monster: String },
    Drop { item: String, monster: String },
    Gather { item: String, resource: String },
    Craft { item: String },
    Tasks,
    LevelUp,
    NpcBuy { item: String, npc: String },
    NpcSell { item: String, npc: String },
    Use { item: String },
    /// Ciclo fabricar + reciclar `item` (a receita reciclável mais barata).
    Recycle { item: String },
    /// Objetivo já cumprido (`remaining ≤ 0`).
    Done,
    /// Meta de destravamento: o que fazer está em `Goal.prerequisite` (rank::assign). Nunca sai
    /// de estimate_objective.
    Unblock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    /// Ninguém vence o monstro com o melhor gear possuído.
    MonsterTooStrong,
    /// Falta skill e o treino passa de TRAINING_BOUND_SECONDS (ou não há como treinar).
    SkillTooLow,
    /// Não há de onde tirar o item/monstro (sem recurso, sem drop, sem NPC, sem tile).
    NoSource,
    /// Falta ouro ou a moeda do NPC não é obtenível.
    NotAfford,
    /// Tipo de objetivo que o v1 não sabe fazer (favor, tipos novos) ou monstro com efeitos
    /// que o simulador não modela.
    Unsupported,
    /// Condição de nível do item (ex.: cooked_wolf_meat exige nível > 14) não atendida.
    LevelTooLow,
    /// Sem dados: nenhum personagem, alvo vazio ou desconhecido no catálogo.
    NoData,
}

/// Meta intermediária que destrava um objetivo bloqueado.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Prereq {
    LevelCharacter { name: String, level: i32 },
    TrainSkill { name: String, skill: String, level: i32 },
    GetGear { name: String, monster: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Estimate {
    /// `seconds` = o melhor personagem sozinho; `executors` = quem pode fazer agora, do mais
    /// rápido ao mais lento (empate → nome). Se o trabalho exige treino, só o personagem de
    /// menor custo total aparece (o treino é dele).
    Work { seconds: f64, executors: Vec<String>, kind: WorkKind },
    /// `prerequisite_seconds` = custo estimado do pré-requisito (treino: caminho INTEIRO até o nível
    /// que o objetivo exige, embora o passo peça só o seguinte; subir o nível por luta); None quando ele próprio não tem limite ou não tem preço (GetGear).
    /// `locked_seconds` = PISO do trabalho travado atrás do pré-requisito (o v1 não o mede enquanto
    /// travado; ver locked_floor), já com o multiplicador do tipo; None = sem piso (o ranking usa o
    /// palpite antigo — só estimativas montadas à mão nos testes).
    Blocked { reason: BlockReason, prerequisite: Option<Prereq>, prerequisite_seconds: Option<f64>, locked_seconds: Option<f64> },
}

/// Multiplicador por tipo de objetivo (padrão 1.0). A Task 5 alimenta com o medido/estimado.
/// Valor inválido (NaN, ±inf, ≤ 0) vale 1.0; o resto é limitado a [MIN, MAX] para uma medição
/// ruim não zerar (pontos/hora infinitos) nem explodir um preço.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RateTable {
    by_type: BTreeMap<String, f64>,
}

impl RateTable {
    pub const MIN: f64 = 0.1;
    pub const MAX: f64 = 10.0;

    pub fn set(&mut self, type_: &str, multiplier: f64) {
        self.by_type.insert(type_.to_string(), multiplier);
    }

    /// (tipo, multiplicador efetivo) em ordem de tipo — só os que foram definidos.
    pub fn entries(&self) -> impl Iterator<Item = (&str, f64)> {
        self.by_type.keys().map(|t| (t.as_str(), self.multiplier(t)))
    }

    pub fn multiplier(&self, type_: &str) -> f64 {
        match self.by_type.get(type_) {
            Some(m) if m.is_finite() && *m > 0.0 => m.clamp(Self::MIN, Self::MAX),
            _ => 1.0,
        }
    }
}

// ---- Entrada ----

/// Estima `remaining` unidades do objetivo `obj`. `npc_items` = catálogo GET /npcs/items (moeda
/// e preço; o Market só guarda ofertas em ouro). `market` só serve de fonte de ÚLTIMO recurso
/// na obtenção de insumos (compra), nunca para o preço de npc_buy.
pub fn estimate_objective(
    k: &Knowledge, market: Option<&Market>, npc_items: &[NpcItem], chars: &[CharView], obj: &Objective,
    remaining: i32, rates: &RateTable,
) -> Estimate {
    estimate_objective_cached(k, market, npc_items, chars, obj, remaining, rates, &TrainCache::default())
}

/// Estima `remaining` unidades de `obj` avaliando SOMENTE o personagem `char_view`.
/// Usado na validação e atribuição de metas fixadas pelo operador (pin): permite que um
/// personagem fixe um objetivo que consegue executar ou destravar mesmo quando outro
/// personagem da frota seria mais barato.
#[allow(clippy::too_many_arguments)]
pub fn estimate_for_character(
    k: &Knowledge, market: Option<&Market>, npc_items: &[NpcItem], char_view: &CharView, obj: &Objective,
    remaining: i32, rates: &RateTable, cache: &TrainCache,
) -> Estimate {
    estimate_objective_cached(k, market, npc_items, std::slice::from_ref(char_view), obj, remaining, rates, cache)
}

/// estimate_objective com o memo de treino compartilhado entre os objetivos de um refresh (os
/// personagens não mudam dentro dele).
#[allow(clippy::too_many_arguments)]
pub fn estimate_objective_cached(
    k: &Knowledge, market: Option<&Market>, npc_items: &[NpcItem], chars: &[CharView], obj: &Objective,
    remaining: i32, rates: &RateTable, cache: &TrainCache,
) -> Estimate {
    if remaining <= 0 {
        return Estimate::Work { seconds: 0.0, executors: Vec::new(), kind: WorkKind::Done };
    }
    let known = ["combat_kill", "combat_drop", "combat_level", "gathering", "crafting", "recycling", "task",
        "use", "npc_buy", "npc_sell"];
    if !known.contains(&obj.type_.as_str()) {
        return blocked(BlockReason::Unsupported, None); // favor e tipos novos de temporada
    }
    if chars.is_empty() {
        return blocked(BlockReason::NoData, None);
    }
    let cx = Cx { k, market, npc_items, cache };
    let target = obj.target.as_deref().filter(|t| !t.is_empty());
    let n = remaining as f64;
    let raw = match (obj.type_.as_str(), target) {
        ("combat_level", _) => cx.combat_level(chars, obj.total),
        ("task", _) => cx.tasks(chars, n),
        ("recycling", _) => cx.recycling(chars, n),
        (_, None) => blocked(BlockReason::NoData, None),
        ("combat_kill", Some(t)) => cx.kill(chars, t, n),
        ("combat_drop", Some(t)) => cx.drop(chars, t, n),
        ("gathering", Some(t)) => cx.gather(chars, t, n),
        ("crafting", Some(t)) => cx.craft(chars, t, n),
        ("use", Some(t)) => cx.use_item(chars, t, n),
        ("npc_buy", Some(t)) => cx.npc_buy(chars, t, n),
        ("npc_sell", Some(t)) => cx.npc_sell(chars, t, n),
        _ => blocked(BlockReason::Unsupported, None),
    };
    match raw {
        Estimate::Work { seconds, executors, kind } => {
            let seconds = seconds * rates.multiplier(&obj.type_);
            // Cinto de segurança: nenhum caminho deve chegar aqui com inf/NaN, mas se chegar
            // o objetivo sai como bloqueado (nunca vira pontos/hora infinitos ou NaN no ranking).
            if seconds.is_finite() && seconds >= 0.0 {
                Estimate::Work { seconds, executors, kind }
            } else {
                blocked(BlockReason::NoData, None)
            }
        }
        // O custo do pré-requisito acompanha o bloqueio: o ranking (Task 3) compara "destravar +
        // fazer" com as outras metas. None = sem preço v1 (gear) ou o próprio pré-requisito sem limite.
        Estimate::Blocked { reason, prerequisite, prerequisite_seconds, .. } => {
            // Treino já chega com o preço do caminho inteiro (None = sem limite): o passo
            // (nível seguinte) não diz quanto falta. Nível/gear são precificados aqui.
            // Monstro forte demais (review final, I2): o passo EXECUTADO continua +1 nível
            // (re-avaliado a cada refresh), mas o PREÇO é subir até max(nível + 1, nível do
            // monstro) — abaixo disso o simulador certamente não aceita a luta. Ainda otimista
            // (no nível do monstro pode faltar gear), mas não mais "1 nível destrava tudo".
            let prerequisite_seconds = match &prerequisite {
                Some(Prereq::TrainSkill { .. }) => prerequisite_seconds,
                // NotAfford com nível = moedas de task presas atrás de uma task invencível (npc_buy).
                Some(Prereq::LevelCharacter { name, level })
                    if matches!(reason, BlockReason::MonsterTooStrong | BlockReason::NotAfford) =>
                {
                    let to = cx.locked_monster_level(chars, name, &obj.type_, target).map_or(*level, |m| m.max(*level));
                    cx.prereq_seconds(chars, &Prereq::LevelCharacter { name: name.clone(), level: to })
                }
                p => p.as_ref().and_then(|p| cx.prereq_seconds(chars, p)),
            };
            // Piso do trabalho travado só faz sentido com o destravamento precificado.
            let locked_seconds = prerequisite_seconds
                .map(|_| cx.locked_floor(chars, &obj.type_, target, n) * rates.multiplier(&obj.type_))
                .filter(|s| s.is_finite());
            Estimate::Blocked { reason, prerequisite, prerequisite_seconds, locked_seconds }
        }
    }
}

fn blocked(reason: BlockReason, prerequisite: Option<Prereq>) -> Estimate {
    Estimate::Blocked { reason, prerequisite, prerequisite_seconds: None, locked_seconds: None }
}

// ---- Miolo ----

// Bloqueio de UM personagem, com uma dica de custo para escolher o pré-requisito mais barato
// entre personagens (menor `hint` vence; empate → nome).
#[derive(Debug, Clone)]
struct Blk {
    reason: BlockReason,
    prereq: Option<Prereq>,
    hint: f64,
    // Preço do caminho de treino inteiro (só com Prereq::TrainSkill; None = sem limite).
    price: Option<f64>,
}

impl Blk {
    fn plain(reason: BlockReason) -> Blk { Blk { reason, prereq: None, hint: f64::INFINITY, price: None } }
}

// Plano de UM personagem: segundos totais, se inclui treino, o que fazer.
struct Plan {
    seconds: f64,
    trained: bool,
    kind: WorkKind,
}

// Junta os resultados por personagem. `single`: só o melhor executa (combat_level não se divide).
fn combine(results: Vec<(&str, Result<Plan, Blk>)>, single: bool) -> Estimate {
    let mut ok: Vec<(&str, Plan)> = Vec::new();
    let mut errs: Vec<(&str, Blk)> = Vec::new();
    for (name, r) in results {
        match r {
            Ok(p) if p.seconds.is_finite() && p.seconds >= 0.0 => ok.push((name, p)),
            Ok(_) => errs.push((name, Blk::plain(BlockReason::NoData))),
            Err(b) => errs.push((name, b)),
        }
    }
    let by_cost = |a: &(&str, Plan), b: &(&str, Plan)| a.1.seconds.total_cmp(&b.1.seconds).then_with(|| a.0.cmp(b.0));
    let ready = ok.iter().any(|(_, p)| !p.trained);
    if ready {
        ok.retain(|(_, p)| !p.trained);
    }
    ok.sort_by(by_cost);
    if ready && !single {
        let seconds = ok[0].1.seconds;
        let kind = ok[0].1.kind.clone();
        let executors = ok.iter().map(|(n, _)| n.to_string()).collect();
        return Estimate::Work { seconds, executors, kind };
    }
    if let Some((name, p)) = ok.into_iter().next() {
        return Estimate::Work { seconds: p.seconds, executors: vec![name.to_string()], kind: p.kind };
    }
    errs.sort_by(|a, b| a.1.hint.total_cmp(&b.1.hint).then_with(|| a.0.cmp(b.0)));
    match errs.into_iter().next() {
        Some((_, b)) => Estimate::Blocked { reason: b.reason, prerequisite: b.prereq, prerequisite_seconds: b.price, locked_seconds: None },
        None => blocked(BlockReason::NoData, None),
    }
}

// Lacunas de skill (skill, nível) de um caminho; o maior nível por skill. O treino é cobrado UMA
// vez por skill no fim (training), não por nó — sem contar duas vezes a mesma lacuna.
type Gaps = Vec<(String, i32)>;

fn merge_gap(g: &mut Gaps, skill: &str, level: i32) {
    match g.iter_mut().find(|(s, _)| s == skill) {
        Some(e) => e.1 = e.1.max(level),
        None => g.push((skill.to_string(), level)),
    }
}

// Obtenção de um item: segundos de trabalho (sem treino) + lacunas de skill do caminho.
#[derive(Debug, Clone, Default)]
struct Acq {
    work: f64,
    gaps: Gaps,
}

// Custo de lutar contra um monstro: segundos por kill e preparo único (ir até lá + trocar gear).
struct KillCost {
    per_kill: f64,
    setup: f64,
}

// Monstro "lutável" em princípio: efeitos confiáveis e algum tile conhecido.
fn placed_and_modeled(k: &Knowledge, mob: &Monster) -> bool {
    k.allows(mob) && !k.monster_tiles(&mob.code).is_empty()
}

// Pré-requisito de combate para `c` contra `mob`: nível já basta → falta gear; senão subir 1
// nível (incremental: re-avaliado a cada refresh). Dica = −nível (o mais forte primeiro).
fn monster_blk(c: &CharView, mob: &Monster) -> Blk {
    let prereq = if mob.level <= c.level {
        Prereq::GetGear { name: c.name.clone(), monster: mob.code.clone() }
    } else {
        Prereq::LevelCharacter { name: c.name.clone(), level: c.level + 1 }
    };
    Blk { reason: BlockReason::MonsterTooStrong, prereq: Some(prereq), hint: -(c.level as f64), price: None }
}

// Quantidade média de um drop; taxa ≤ 0 ou média ≤ 0 → None. Mesma guarda para drop de monstro e
// de recurso: unidades = ações × média / rate, nunca divide por zero.
fn actions_per_unit(d: &DropRate) -> Option<f64> {
    let avg = (d.min_quantity.max(0) + d.max_quantity.max(0)) as f64 / 2.0;
    (d.rate > 0 && avg > 0.0).then(|| d.rate as f64 / avg)
}

// Drop válido de `item` num monstro: kills por unidade.
fn kills_per_unit(mob: &Monster, item: &str) -> Option<f64> {
    actions_per_unit(mob.drops.iter().find(|d| d.code == item)?)
}

// XP de combate aproximado por luta. Ajuste v1 sobre a captura real (xp × nível do personagem ≈
// constante por monstro): chicken(1) 24–30, yellow_slime(2) 43–48, green_slime(4) 95–105,
// sheep(5) 125–133, red_slime(7) 140–143 → xp ≈ (10 + 20 × nível_monstro) / nível_personagem.
// Subestima um pouco nos níveis 4–5 (conservador). Nível ≤ 0 tratado como 1.
fn fight_xp(monster_level: i32, char_level: i32) -> f64 {
    (10.0 + 20.0 * monster_level.max(1) as f64) / char_level.max(1) as f64
}

// Nível exigido por uma condição de item (`gt v` → v + 1; `eq v` → v). `lt` não se resolve
// subindo de nível → None.
fn required_level(op: &str, value: i32) -> Option<i32> {
    match op {
        "gt" => Some(value + 1),
        "eq" => Some(value),
        _ => None,
    }
}

/// Memo de UM refresh: (personagem, skill, nível) → segundos para sair daquele nível.
// PERF: as chaves clonam 2 Strings por consulta; um índice (usize, u8, u8) evitaria, mas são
// poucas centenas de consultas por refresh.
#[derive(Debug, Default)]
pub struct TrainCache {
    level_seconds: RefCell<HashMap<(String, String, i32), f64>>,
    // (personagem, monstro) → segundos do gear que o vence (None: nada vence).
    gear_seconds: RefCell<HashMap<(String, String), Option<f64>>>,
}

struct Cx<'a> {
    cache: &'a TrainCache,
    k: &'a Knowledge,
    market: Option<&'a Market>,
    npc_items: &'a [NpcItem],
}

impl Cx<'_> {
    // Luta de `c` contra `mob` com o MELHOR loadout possuído (best_loadout), aceita só com a mesma
    // régua do bot: vitória prevista com hp_final ≥ SAFE_FINAL_HP_FRAC do HP máximo E Monte Carlo
    // P(vitória) ≥ FIGHT_ACCEPT_PROB (fight_accepted). Segundos por kill:
    //   luta     = FIGHT_SECONDS_PER_TURN × 2 × golpes meus (ver a constante)
    //   descanso = HP perdido × REST_SECONDS_PER_HP (0,5 s/HP, da captura)
    //   banco    = ida e volta (2 moves + depósito) / KILLS_PER_BANK_TRIP
    // Preparo único = 1 move médio + 1 equip por slot trocado.
    // PERF: best_loadout (milhares de estimate_fight) + 200 lutas de Monte Carlo — o ponto caro
    // do módulo; ver o PERF do topo (cache por refresh se pesar).
    fn kill_cost(&self, c: &CharView, mob: &Monster) -> Option<KillCost> {
        if !placed_and_modeled(self.k, mob) {
            return None;
        }
        let (lo, out) = best_loadout(self.k, &c.base, c.base.hp, &c.loadout, &c.pool, mob);
        let stats = loadout_stats(self.k, &c.base, c.base.hp, &lo);
        let max_hp = stats.max_hp.max(1) as f64;
        let safe = out.win && out.hp_final as f64 >= SAFE_FINAL_HP_FRAC * max_hp;
        if !safe || !fight_accepted(self.k, &stats, mob) {
            return None;
        }
        let fight = FIGHT_SECONDS_PER_TURN * 2.0 * out.turns.max(1) as f64;
        let rest = (max_hp - out.hp_final as f64).max(0.0) * REST_SECONDS_PER_HP;
        let swaps = Slot::ALL.iter().filter(|s| lo.get(**s) != c.loadout.get(**s)).count() as f64;
        Some(KillCost { per_kill: fight + rest + bank_trip() / KILLS_PER_BANK_TRIP, setup: avg_move() + swaps * S.equip })
    }

    // Monstros que dropam `item` com taxa válida, em ordem de código (determinismo).
    // PERF: varre o catálogo de monstros (~60) e aloca um Vec pequeno; por objetivo de drop.
    fn drop_sources(&self, item: &str) -> Vec<(&Monster, f64)> {
        let mut v: Vec<(&Monster, f64)> = self.k.monsters()
            .filter(|m| placed_and_modeled(self.k, m))
            .filter_map(|m| kills_per_unit(m, item).map(|kpu| (m, kpu)))
            .collect();
        v.sort_by(|a, b| a.0.code.cmp(&b.0.code));
        v
    }

    // Recursos (com tile) que dropam `item` com taxa válida: (recurso, coletas por unidade).
    // PERF: varre os recursos (~30) por consulta; cold path.
    fn gather_sources(&self, item: &str) -> Vec<(&Resource, f64)> {
        self.k.resources()
            .filter(|r| !self.k.resource_tiles(&r.code).is_empty())
            .filter_map(|r| actions_per_unit(r.drops.iter().find(|d| d.code == item)?).map(|gpu| (r, gpu)))
            .collect()
    }

    // Melhor recurso para `c` coletar `item` AGORA (skill suficiente): menor segundos por unidade
    // (coletas por unidade × per_gather do nível); empate → código. Independe da posição.
    fn gather_source(&self, c: &CharView, item: &str) -> Option<(&Resource, f64)> {
        self.gather_sources(item).into_iter()
            .filter(|(r, _)| r.level <= c.skills.level(&r.skill))
            .min_by(|a, b| (a.1 * per_gather(a.0.level)).total_cmp(&(b.1 * per_gather(b.0.level)))
                .then_with(|| a.0.code.cmp(&b.0.code)))
    }

    // Recurso de MENOR nível que dropa `item` (o que destrava a coleta); empate → código.
    fn lowest_source(&self, item: &str) -> Option<(&Resource, f64)> {
        self.gather_sources(item).into_iter()
            .min_by(|a, b| a.0.level.cmp(&b.0.level).then_with(|| a.0.code.cmp(&b.0.code)))
    }

    // Segundos de treino de UMA lacuna (0 se já está no nível): ações de best_training × 30 s
    // (o treino de craft conta as coletas dos insumos como ações). Sem atividade que dê XP no
    // caminho → infinito (quem chama trata). `pos` fixo (0,0): só escolhe o tile, nunca o custo.
    // PERF: best_training = O(receitas × resolvedor); por lacuna, por personagem.
    fn train_raw(&self, c: &CharView, skill: &str, level: i32) -> f64 {
        if c.skills.level(skill) >= level {
            return 0.0;
        }
        best_training(self.k, &c.skills, &c.skill_xp, skill, level, &c.inventory, &c.bank, (0, 0))
            .map_or(f64::INFINITY, |p| p.actions_to_target * S.gather)
    }

    // Segundos do treino INTEIRO de `skill` até `to`, somando nível a nível com a melhor atividade
    // de CADA nível (recursos/receitas novos destravam no caminho; train_raw, com uma atividade só,
    // daria infinito assim que a penalidade de nível zera o XP). Algum nível sem atividade que dê
    // XP → infinito. As OUTRAS skills ficam como estão (insumo que exige outra skill não conta).
    // PERF: 1 best_training por nível (≤ 50) por (personagem, skill), memorizado no refresh.
    fn full_training(&self, c: &CharView, skill: &str, to: i32) -> f64 {
        let from = c.skills.level(skill);
        let mut total = 0.0;
        for level in from..to.min(MAX_LEVEL) {
            let key = (c.name.clone(), skill.to_string(), level);
            let cached = self.cache.level_seconds.borrow().get(&key).copied();
            let seconds = cached.unwrap_or_else(|| {
                let mut skills = c.skills;
                skills.set(skill, level);
                // Níveis futuros começam com 0 de XP (best_training usa a curva).
                let xp = if level == from { c.skill_xp } else { SkillXp::default() };
                let s = best_training(self.k, &skills, &xp, skill, level + 1, &c.inventory, &c.bank, (0, 0))
                    .map_or(f64::INFINITY, |p| p.actions_to_target * S.gather);
                self.cache.level_seconds.borrow_mut().insert(key, s);
                s
            });
            total += seconds;
            if !total.is_finite() {
                break;
            }
        }
        total
    }

    // Bloqueio por treino: o passo executado é UM nível de `skill`; o preço (para o ranking) é o
    // caminho inteiro de `gaps` (None se sem limite). Dica: o preço, ou 1e15 − nível da skill
    // quando sem limite (prefere quem tem a skill mais alta).
    fn skill_blk(&self, c: &CharView, skill: &str, gaps: &[(&str, i32)]) -> Blk {
        let total: f64 = gaps.iter().map(|(s, l)| self.full_training(c, s, *l)).sum();
        let price = total.is_finite().then_some(total);
        let next = c.skills.level(skill) + 1;
        Blk { reason: BlockReason::SkillTooLow,
            prereq: Some(Prereq::TrainSkill { name: c.name.clone(), skill: skill.to_string(), level: next }),
            hint: price.unwrap_or(1e15 - c.skills.level(skill) as f64), price }
    }

    // Treino TOTAL das lacunas. O teto TRAINING_BOUND_SECONDS vale para a SOMA (duas lacunas de 9 h
    // não cabem em 12 h). Estourou, ou alguma lacuna sem limite → Blk SkillTooLow (skill_blk) com
    // o passo na lacuna de passo mais barato (empate → skill).
    fn training(&self, c: &CharView, gaps: &Gaps) -> Result<f64, Blk> {
        let costs: Vec<(f64, &str, i32)> = gaps.iter()
            .map(|(s, l)| (self.train_raw(c, s, *l), s.as_str(), *l))
            .filter(|(t, _, _)| *t != 0.0)
            .collect();
        let total: f64 = costs.iter().map(|x| x.0).sum();
        if total.is_finite() && total < TRAINING_BOUND_SECONDS {
            return Ok(total);
        }
        let step = costs.iter()
            .map(|(_, s, _)| (self.train_raw(c, s, c.skills.level(s) + 1), *s))
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)))
            .expect("estourar o teto exige ao menos uma lacuna")
            .1;
        let all: Vec<(&str, i32)> = costs.iter().map(|(_, s, l)| (*s, *l)).collect();
        Err(self.skill_blk(c, step, &all))
    }

    // Custo de um pré-requisito de COMBATE (para o ranking comparar; o de treino vem pronto de
    // skill_blk). Nível: level_seconds até o nível pedido — o exigido pela condição do item quando
    // conhecido (LevelTooLow); para monstro forte demais (monster_blk) NÃO se sabe em que nível o
    // simulador passa a aceitar a luta, então fica o passo de 1 nível (v1, otimista quando faltam
    // vários). Gear: o plano de peças que faz o personagem vencer (loadout::gear_plan), em ações ×
    // S.gather; None = nenhum equipamento alcançável vence.
    fn prereq_seconds(&self, chars: &[CharView], p: &Prereq) -> Option<f64> {
        let find = |name: &str| chars.iter().find(|c| c.name == name);
        let s = match p {
            Prereq::TrainSkill { .. } => return None, // precificado em skill_blk
            Prereq::LevelCharacter { name, level } => self.level_seconds(find(name)?, *level).ok()?,
            Prereq::GetGear { name, monster } => self.gear_seconds(find(name)?, monster)?,
        };
        s.is_finite().then_some(s)
    }

    // Memo por (personagem, monstro): o mesmo par aparece em vários objetivos do mesmo refresh.
    // PERF: gear_plan é caro (milhares de lutas estimadas por peça); roda 1x por par por refresh.
    fn gear_seconds(&self, c: &CharView, monster: &str) -> Option<f64> {
        let key = (c.name.clone(), monster.to_string());
        if let Some(cached) = self.cache.gear_seconds.borrow().get(&key) {
            return *cached;
        }
        let input = GearPlanInput {
            base: &c.base, current: &c.loadout, pool: &c.pool, level: c.level, skills: &c.skills,
            skill_xp: &c.skill_xp, inventory: &c.inventory, bank: &c.bank,
        };
        let seconds = self.k.monster(monster)
            .and_then(|mob| gear_plan(self.k, &input, mob))
            .map(|plan| plan.actions * S.gather);
        self.cache.gear_seconds.borrow_mut().insert(key, seconds);
        seconds
    }

    // Nível do monstro que trava um objetivo de luta (o que monster_blk viu): o alvo do kill; no
    // drop, a fonte de MENOR nível (a mesma de `drop`); em task/npc_buy (moedas de task), o monstro
    // da task ATUAL de `owner` (preso nela sem moeda para cancelar). Senão None (preço = o do passo).
    fn locked_monster_level(&self, chars: &[CharView], owner: &str, type_: &str, target: Option<&str>) -> Option<i32> {
        match (type_, target) {
            ("combat_kill", Some(t)) => self.k.monster(t).map(|m| m.level),
            ("combat_drop", Some(t)) => self.drop_sources(t).iter().map(|(m, _)| m.level).min(),
            ("task", _) => self.task_monster_level(chars, owner),
            // Moeda de task → o monstro da task atual; moeda-item → a fonte de drop de MENOR nível dela.
            ("npc_buy", Some(t)) => match self.npc_offer(t)?.currency.as_str() {
                "gold" => None,
                "tasks_coin" => self.task_monster_level(chars, owner),
                cur => self.drop_sources(cur).iter().map(|(m, _)| m.level).min(),
            },
            _ => None,
        }
    }

    fn task_monster_level(&self, chars: &[CharView], owner: &str) -> Option<i32> {
        let c = chars.iter().find(|c| c.name == owner)?;
        self.k.monster(c.monster_task.as_deref()?).map(|m| m.level)
    }

    // Oferta de compra de `item` (NPC com buy_price > 0 e tile conhecido, a mais barata; empate → NPC).
    fn npc_offer(&self, item: &str) -> Option<&NpcItem> {
        self.npc_items.iter()
            .filter(|o| o.code == item && o.buy_price.is_some_and(|p| p > 0) && self.k.npc_tiles().contains_key(&o.npc))
            .min_by(|a, b| a.buy_price.cmp(&b.buy_price).then_with(|| a.npc.cmp(&b.npc)))
    }

    // Piso por UNIDADE de um item obtido (moeda-item travada): drop → kills por unidade (fonte mais
    // generosa) × locked_kill; coleta → coletas por unidade × per_gather; senão 1 ação curta.
    fn unit_floor(&self, item: &str) -> f64 {
        if let Some(kpu) = self.drop_sources(item).iter().map(|(_, kpu)| *kpu).min_by(f64::total_cmp) {
            return kpu * locked_kill_seconds();
        }
        match self.lowest_source(item) {
            Some((r, gpu)) => gpu * per_gather(r.level),
            None => S.trade,
        }
    }

    // PISO (segundos) do trabalho de `n` unidades travadas atrás de um pré-requisito (review final,
    // I2) — substitui o palpite proporcional ao preço do destravamento, que fazia 1 nível barato
    // parecer destravar 100 kills de graça. Cada tipo conta o MÍNIMO de ações que o objetivo exige,
    // com as constantes v1 (nada aqui depende de quem executa, que ainda não pode):
    //   combat_kill  n × locked_kill_seconds (17 s de luta + descanso + banco amortizado)
    //   combat_drop  n × kills por unidade (a fonte mais generosa) × locked_kill_seconds
    //   task         n × TASK_KILLS × locked_kill_seconds
    //   gathering    n × coletas por unidade (recurso de menor nível) × per_gather(nível dele)
    //   crafting     ⌈n / rendimento⌉ × (1 craft + 1 coleta de nível 1 por unidade de insumo)
    //   use/recycle  n × 3 s (uma ação por unidade); npc_sell ⌈n / lote⌉ × 3 s
    //   npc_buy      ⌈n / lote⌉ × 3 s + as moedas que faltam ao personagem que mais tem: tasks_coin
    //                → faltam / TASK_COINS_PER_TASK × TASK_KILLS × locked_kill; moeda-item → faltam ×
    //                unit_floor (kills/coletas por moeda); ouro → nada (o v1 não fabrica ouro)
    //   combat_level 0 (o trabalho travado É o próprio nível, já no preço)
    // Fonte desconhecida → 1 ação do tipo por unidade (ainda um piso).
    fn locked_floor(&self, chars: &[CharView], type_: &str, target: Option<&str>, n: f64) -> f64 {
        let kill = locked_kill_seconds();
        match (type_, target) {
            ("combat_kill", _) => n * kill,
            ("combat_drop", Some(t)) => {
                let kpu = self.drop_sources(t).iter().map(|(_, kpu)| *kpu).min_by(f64::total_cmp).unwrap_or(1.0);
                n * kpu * kill
            }
            ("task", _) => n * TASK_KILLS * kill,
            ("gathering", Some(t)) => match self.lowest_source(t) {
                Some((r, gpu)) => n * gpu * per_gather(r.level),
                None => n * per_gather(1),
            },
            ("crafting", Some(t)) => match self.k.recipe(t) {
                Some(r) => {
                    let ings: f64 = r.items.iter().map(|i| i.quantity.max(0) as f64).sum();
                    (n / r.quantity.max(1) as f64).ceil() * (S.craft + ings * gather_seconds(1))
                }
                None => n * S.craft,
            },
            ("use", _) => n * S.use_item,
            ("recycling", _) => n * S.recycle,
            ("npc_buy", Some(t)) => {
                let trade = (n / NPC_TRADE_BATCH).ceil() * S.trade;
                let Some(o) = self.npc_offer(t) else { return trade };
                let owned = chars.iter().map(|c| c.owned(&o.currency)).fold(0.0, f64::max);
                let missing = (o.buy_price.unwrap_or(0) as f64 * n - owned).max(0.0);
                match o.currency.as_str() {
                    "gold" => trade,
                    "tasks_coin" => trade + (missing / TASK_COINS_PER_TASK).ceil() * TASK_KILLS * kill,
                    cur => trade + missing * self.unit_floor(cur),
                }
            }
            ("npc_buy", _) | ("npc_sell", _) => (n / NPC_TRADE_BATCH).ceil() * S.trade,
            ("combat_level", _) => 0.0,
            _ => n * S.use_item,
        }
    }

    // ---- combat_kill ----
    // segundos = preparo + restantes × segundos por kill (kill_cost). Executores = todos que vencem.
    // Ninguém vence → MonsterTooStrong com o pré-requisito do personagem mais forte (monster_blk).
    fn kill(&self, chars: &[CharView], monster: &str, n: f64) -> Estimate {
        let Some(mob) = self.k.monster(monster) else { return blocked(BlockReason::NoData, None) };
        if !self.k.allows(mob) {
            return blocked(BlockReason::Unsupported, None); // o simulador não preveria a luta
        }
        if self.k.monster_tiles(monster).is_empty() {
            return blocked(BlockReason::NoSource, None); // monstro de evento ausente do mapa
        }
        let results = chars.iter().map(|c| {
            let r = match self.kill_cost(c, mob) {
                Some(kc) => Ok(Plan { seconds: kc.setup + n * kc.per_kill, trained: false,
                    kind: WorkKind::Kill { monster: monster.to_string() } }),
                None => Err(monster_blk(c, mob)),
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- combat_drop ----
    // kills = restantes × rate / quantidade média (kills_per_unit); segundos = preparo + kills ×
    // segundos por kill, no monstro mais barato para cada personagem (empate → código).
    // Nenhum monstro vencível → MonsterTooStrong contra o monstro-fonte de MENOR nível.
    fn drop(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let sources = self.drop_sources(item);
        let Some(weakest) = sources.iter().map(|(m, _)| *m).min_by(|a, b| a.level.cmp(&b.level).then_with(|| a.code.cmp(&b.code)))
        else { return blocked(BlockReason::NoSource, None) };
        let results = chars.iter().map(|c| {
            let best = sources.iter()
                .filter_map(|(m, kpu)| self.kill_cost(c, m).map(|kc| (kc.setup + n * kpu * kc.per_kill, *m)))
                .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.code.cmp(&b.1.code)));
            let r = match best {
                Some((seconds, m)) => Ok(Plan { seconds, trained: false,
                    kind: WorkKind::Drop { item: item.to_string(), monster: m.code.clone() } }),
                None => Err(monster_blk(c, weakest)),
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- gathering ----
    // Só COLETA conta (drop/craft não progridem o objetivo). Recurso = gather_source (taxa > 0,
    // menor segundos por unidade). segundos = 1 move + restantes × coletas por unidade ×
    // per_gather(nível) (30 s + nível/2 + banco amortizado). Skill baixa: recurso de menor nível
    // (lowest_source) + treino (training, teto de 12 h).
    fn gather(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let Some((lowest, lowest_gpu)) = self.lowest_source(item) else { return blocked(BlockReason::NoSource, None) };
        let results = chars.iter().map(|c| {
            let r = match self.gather_source(c, item) {
                Some((res, gpu)) => Ok(Plan { seconds: avg_move() + n * gpu * per_gather(res.level), trained: false,
                    kind: WorkKind::Gather { item: item.to_string(), resource: res.code.clone() } }),
                None => self.training(c, &vec![(lowest.skill.clone(), lowest.level)]).map(|t| Plan {
                    seconds: t + avg_move() + n * lowest_gpu * per_gather(lowest.level), trained: t > 0.0,
                    kind: WorkKind::Gather { item: item.to_string(), resource: lowest.code.clone() } }),
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- crafting ----
    // Precisa FABRICAR (o progresso conta crafts): craft_branch força a receita do alvo; os
    // insumos vêm de acquire (coleta a 30 s + nível/2, drop, sub-craft a 5 s por craft). O estoque
    // é ignorado (preço estável entre refreshes; conservador). As lacunas do resolvedor
    // (needs_skills, sem estoque) somam-se às do caminho; treino = training (teto de 12 h na soma).
    // Resolvedor inresolvível não bloqueia sozinho: ele não conhece drops de monstro, o acquire sim.
    fn craft(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        if self.k.item(item).is_none() {
            return blocked(BlockReason::NoData, None);
        }
        let Some(recipe) = self.k.recipe(item) else { return blocked(BlockReason::NoSource, None) };
        let per_craft = recipe.quantity.max(1);
        let empty = Owned { inventory: &[], bank: &[] };
        let results = chars.iter().map(|c| {
            let r = self.craft_branch(c, item, n, 0).and_then(|mut acq| {
                let res = resolve(self.k, &c.skills, &empty, item, per_craft, None);
                for (s, l) in &res.needs_skills {
                    merge_gap(&mut acq.gaps, s, *l);
                }
                self.training(c, &acq.gaps).map(|t| Plan { seconds: t + acq.work, trained: t > 0.0,
                    kind: WorkKind::Craft { item: item.to_string() } })
            });
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- combat_level ----
    // Por personagem (level_seconds); só o melhor executa: subir de nível não se divide.
    fn combat_level(&self, chars: &[CharView], total: i32) -> Estimate {
        let results = chars.iter()
            .map(|c| (c.name.as_str(), self.level_seconds(c, total).map(|s| Plan { seconds: s, trained: false, kind: WorkKind::LevelUp })))
            .collect();
        combine(results, true)
    }

    // Segundos para `c` chegar ao nível `target` (≤ MAX_LEVEL) lutando: o monstro de maior XP por
    // segundo que ele vence agora (empate → código); XP até o alvo = (max_xp − xp) do nível atual +
    // max_xp_at de cada nível seguinte; XP por luta no nível l = fight_xp(m + (l − L), l) — supõe
    // que ele troca de alvo mantendo a MESMA folga de nível (m = nível do monstro de hoje, L = nível
    // de hoje) e que os segundos por kill ficam os de hoje. Grosseiro, mas monotônico e finito.
    // PERF: kill_cost para cada monstro do catálogo — o cálculo mais caro do módulo.
    fn level_seconds(&self, c: &CharView, target: i32) -> Result<f64, Blk> {
        let target = target.min(MAX_LEVEL);
        if c.level >= target {
            return Ok(0.0);
        }
        let monsters = self.sorted_monsters();
        let best = monsters.iter()
            .filter_map(|m| self.kill_cost(c, m).map(|kc| (fight_xp(m.level, c.level) / kc.per_kill, *m, kc)))
            .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.code.cmp(&a.1.code)));
        let Some((_, m, kc)) = best else {
            return Err(monsters.first().map_or(Blk::plain(BlockReason::NoSource), |w| monster_blk(c, w)));
        };
        let from = c.level.max(1);
        let max_now = if c.max_xp > 0 { c.max_xp } else { max_xp_at(from) };
        let mut kills = 0.0;
        for l in from..target {
            let need = if l == from { (max_now - c.xp).max(0) } else { max_xp_at(l) } as f64;
            kills += need / fight_xp(m.level + (l - from), l);
        }
        Ok(kc.setup + kills * kc.per_kill)
    }

    // Monstros lutáveis em princípio, ordenados por (nível, código).
    // PERF: Vec de referências (~60) por chamada; ordena O(n log n).
    fn sorted_monsters(&self) -> Vec<&Monster> {
        let mut v: Vec<&Monster> = self.k.monsters().filter(|m| placed_and_modeled(self.k, m)).collect();
        v.sort_by(|a, b| a.level.cmp(&b.level).then_with(|| a.code.cmp(&b.code)));
        v
    }

    // ---- task ----
    // Grosseiro (documentado): o Tasks Master sorteia monstros até o nível do personagem; a task é
    // precificada no monstro de MAIOR nível ≤ nível do personagem que ele vence (empate → código):
    // TASK_KILLS lutas + ir e voltar do Tasks Master (2 moves) + aceitar e entregar (2 × 3 s).
    // Task ATUAL de um monstro que ele não vence: com tasks_coin, custo fixo de cancelar (1 move +
    // 1 ação); sem moeda, o personagem está preso → bloqueado com o pré-requisito daquele monstro.
    // Devolve (custo fixo, segundos por task).
    fn task_cost(&self, c: &CharView) -> Result<(f64, f64), Blk> {
        let monsters = self.sorted_monsters();
        let Some(weakest) = monsters.first() else { return Err(Blk::plain(BlockReason::NoSource)) };
        // Do mais alto para o mais baixo: normalmente o 1º vencível sai em 1–2 kill_cost.
        let per_task = monsters.iter().rev().filter(|m| m.level <= c.level.max(1))
            .find_map(|m| self.kill_cost(c, m))
            .map(|kc| TASK_KILLS * kc.per_kill + 2.0 * avg_move() + 2.0 * S.task)
            .ok_or_else(|| monster_blk(c, weakest))?;
        let mut fixed = 0.0;
        if let Some(mob) = c.monster_task.as_deref().and_then(|code| self.k.monster(code))
            && self.kill_cost(c, mob).is_none()
        {
            if c.owned("tasks_coin") >= 1.0 {
                fixed = avg_move() + S.task; // cancelar no Tasks Master
            } else {
                return Err(monster_blk(c, mob));
            }
        }
        Ok((fixed, per_task))
    }

    fn tasks(&self, chars: &[CharView], n: f64) -> Estimate {
        let results = chars.iter()
            .map(|c| (c.name.as_str(), self.task_cost(c)
                .map(|(fixed, per)| Plan { seconds: fixed + n * per, trained: false, kind: WorkKind::Tasks })))
            .collect();
        combine(results, false)
    }

    // ---- npc_buy ----
    // Oferta = NPC com buy_price > 0 e tile conhecido, mais barata (empate → NPC). Custo total =
    // preço × restantes na moeda do NPC:
    // - "gold": o personagem precisa ter o ouro (ouro do banco não conta no v1) → senão NotAfford;
    // - "tasks_coin": moedas possuídas; as que faltam vêm de tasks (TASK_COINS_PER_TASK cada);
    // - outra moeda (item, ex.: cowhide): possuídas + obtenção (acquire) do que falta; moeda
    //   inobtenível → NotAfford (com o pré-requisito da obtenção, se houver).
    // segundos = obter a moeda + 1 move + ⌈restantes / NPC_TRADE_BATCH⌉ compras.
    fn npc_buy(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let Some(offer) = self.npc_offer(item) else { return blocked(BlockReason::NoSource, None) };
        let cost = offer.buy_price.unwrap_or(0) as f64 * n;
        let trade = avg_move() + (n / NPC_TRADE_BATCH).ceil() * S.trade;
        let kind = WorkKind::NpcBuy { item: item.to_string(), npc: offer.npc.clone() };
        let not_afford = |b: Blk| Blk { reason: BlockReason::NotAfford, ..b };
        let results = chars.iter().map(|c| {
            let r = match offer.currency.as_str() {
                "gold" if c.gold as f64 >= cost => Ok(0.0),
                "gold" => Err(Blk { reason: BlockReason::NotAfford, prereq: None, hint: -(c.gold as f64), price: None }),
                "tasks_coin" => {
                    let missing = (cost - c.owned("tasks_coin")).max(0.0);
                    if missing == 0.0 { Ok(0.0) } else {
                        self.task_cost(c).map(|(fixed, per)| fixed + (missing / TASK_COINS_PER_TASK).ceil() * per)
                            .map_err(not_afford)
                    }
                }
                cur => self.acquire(c, cur, (cost - c.owned(cur)).max(0.0), 0).map_err(not_afford)
                    .and_then(|a| self.training(c, &a.gaps).map(|t| t + a.work)),
            };
            (c.name.as_str(), r.map(|s| Plan { seconds: s + trade, trained: false, kind: kind.clone() }))
        }).collect();
        combine(results, false)
    }

    // ---- npc_sell ----
    // Oferta = NPC com sell_price > 0 e tile conhecido, que paga mais (empate → NPC). segundos =
    // obter o que falta do item (restantes − possuídas, via acquire) + treino + 1 move + vendas.
    fn npc_sell(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let offer = self.npc_items.iter()
            .filter(|o| o.code == item && o.sell_price.is_some_and(|p| p > 0) && self.k.npc_tiles().contains_key(&o.npc))
            .min_by(|a, b| b.sell_price.cmp(&a.sell_price).then_with(|| a.npc.cmp(&b.npc)));
        let Some(offer) = offer else { return blocked(BlockReason::NoSource, None) };
        let trade = avg_move() + (n / NPC_TRADE_BATCH).ceil() * S.trade;
        let kind = WorkKind::NpcSell { item: item.to_string(), npc: offer.npc.clone() };
        let results = chars.iter().map(|c| {
            let r = self.acquire_trained(c, item, (n - c.owned(item)).max(0.0))
                .map(|(s, t)| Plan { seconds: s + trade, trained: t > 0.0, kind: kind.clone() });
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- use ----
    // Condições do item (Item::conditions, como no equip): nível não atendido → LevelTooLow com
    // LevelCharacter(nível exigido); skill → SkillTooLow com TrainSkill; outras (conquista, `lt`)
    // → Unsupported. Atendidas: obter o consumível (possuídos primeiro; o resto via acquire) +
    // 1 ação de `use` por unidade (3 s; o cooldown por unidade não foi medido — conservador).
    fn use_item(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let Some(it) = self.k.item(item) else { return blocked(BlockReason::NoData, None) };
        let kind = WorkKind::Use { item: item.to_string() };
        let results = chars.iter().map(|c| {
            let r = self.use_conditions(c, it).and_then(|()| self.acquire_trained(c, item, (n - c.owned(item)).max(0.0)))
                .map(|(s, t)| Plan { seconds: s + n * S.use_item, trained: t > 0.0, kind: kind.clone() });
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // A 1ª condição não atendida vira o bloqueio (dica: níveis que faltam, o mais perto vence).
    fn use_conditions(&self, c: &CharView, it: &crate::world::models::Item) -> Result<(), Blk> {
        let Some(cond) = it.conditions.iter().find(|x| !x.met(c.level, &c.skills)) else { return Ok(()) };
        let req = required_level(&cond.operator, cond.value);
        Err(match (cond.code.as_str(), req) {
            ("level", Some(l)) => Blk { reason: BlockReason::LevelTooLow,
                prereq: Some(Prereq::LevelCharacter { name: c.name.clone(), level: l }), hint: (l - c.level) as f64, price: None },
            (code, Some(l)) if code.strip_suffix("_level").is_some_and(|s| Skills::KNOWN.contains(&s)) => {
                let skill = code.trim_end_matches("_level");
                self.skill_blk(c, skill, &[(skill, l)])
            }
            _ => Blk::plain(BlockReason::Unsupported),
        })
    }

    // ---- recycling ----
    // Ciclo: fabricar 1 item reciclável (RECYCLE_SKILLS) + reciclá-lo. A receita é a de MENOR
    // esforço do resolvedor (sem estoque, sem lacuna de skill; empate → código) que o personagem já
    // fabrica. segundos = 1 move + obtenção dos insumos × (1 − RECYCLE_RETURN_FRAC) (a reciclagem
    // devolve ~1/3 deles) + crafts × 5 s + restantes × 3 s de reciclagem.
    // PERF: um resolve por receita reciclável do catálogo (~centenas), por personagem.
    fn recycling(&self, chars: &[CharView], n: f64) -> Estimate {
        let empty = Owned { inventory: &[], bank: &[] };
        let results = chars.iter().map(|c| {
            let best = self.k.items()
                .filter_map(|it| {
                    let r = it.craft.as_ref()?;
                    let ok = RECYCLE_SKILLS.contains(&r.skill.as_str()) && r.level <= c.skills.level(&r.skill)
                        && r.quantity > 0 && !self.k.workshop_tiles(&r.skill).is_empty();
                    if !ok { return None; }
                    let res = resolve(self.k, &c.skills, &empty, &it.code, r.quantity, None);
                    (res.effort.is_finite() && res.needs_skills.is_empty())
                        .then(|| (res.effort / r.quantity as f64, it))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.code.cmp(&b.1.code)));
            let r = match best {
                Some((_, it)) => self.recycle_cycle(c, it, n).map(|(s, t)| Plan { seconds: s, trained: t > 0.0,
                    kind: WorkKind::Recycle { item: it.code.clone() } }),
                None => Err(Blk::plain(BlockReason::NoSource)),
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    fn recycle_cycle(&self, c: &CharView, it: &crate::world::models::Item, n: f64) -> Result<(f64, f64), Blk> {
        let r = it.craft.as_ref().ok_or(Blk::plain(BlockReason::NoSource))?;
        let crafts = (n / r.quantity.max(1) as f64).ceil();
        let mut ings = Acq::default();
        for ing in &r.items {
            let a = self.acquire(c, &ing.code, crafts * ing.quantity.max(0) as f64, 1)?;
            ings.work += a.work;
            for (s, l) in &a.gaps { merge_gap(&mut ings.gaps, s, *l); }
        }
        let t = self.training(c, &ings.gaps)?;
        Ok((t + avg_move() + ings.work * (1.0 - RECYCLE_RETURN_FRAC) + crafts * S.craft + n * S.recycle, t))
    }

    // ---- obtenção recursiva de itens ----

    // acquire + treino das lacunas (teto na soma): (segundos totais, segundos de treino).
    fn acquire_trained(&self, c: &CharView, item: &str, qty: f64) -> Result<(f64, f64), Blk> {
        let a = self.acquire(c, item, qty, 0)?;
        let t = self.training(c, &a.gaps)?;
        Ok((t + a.work, t))
    }

    // Fabricar `qty` unidades de `item` pela receita: 1 move + ⌈qty / rendimento⌉ crafts × 5 s +
    // insumos (acquire, recursivo). Skill abaixo do nível da receita → lacuna. Sem receita ou sem
    // workshop conhecido → NoSource.
    fn craft_branch(&self, c: &CharView, item: &str, qty: f64, depth: usize) -> Result<Acq, Blk> {
        let r = self.k.recipe(item)
            .filter(|r| r.quantity > 0 && !self.k.workshop_tiles(&r.skill).is_empty())
            .ok_or(Blk::plain(BlockReason::NoSource))?;
        let crafts = (qty / r.quantity as f64).ceil();
        let mut acq = Acq { work: avg_move() + crafts * S.craft, gaps: Vec::new() };
        if c.skills.level(&r.skill) < r.level {
            merge_gap(&mut acq.gaps, &r.skill, r.level);
        }
        for ing in &r.items {
            let a = self.acquire(c, &ing.code, crafts * ing.quantity.max(0) as f64, depth + 1)?;
            acq.work += a.work;
            for (s, l) in &a.gaps { merge_gap(&mut acq.gaps, s, *l); }
        }
        Ok(acq)
    }

    // Trabalho para `c` ter `qty` unidades de `item` (sem contar o estoque — quem chama desconta),
    // com as lacunas de skill do caminho. Fontes; vence a de menor (trabalho + treino):
    //   1. coleta (gather_source; skill baixa → lowest_source com a lacuna);
    //   2. drop de monstro vencível (kills = qty × rate / quantidade média);
    //   3. receita (craft_branch, recursivo até ACQUIRE_MAX_DEPTH);
    //   4. só se nada acima serve: compra no mercado (buy_offer) com o ouro do personagem.
    // Sem fonte → o bloqueio mais barato encontrado (ou NoSource).
    // PERF: recursão limitada; cada nível varre recursos e monstros (~dezenas) e o treino chama
    // best_training por lacuna candidata. Por objetivo, no refresh.
    fn acquire(&self, c: &CharView, item: &str, qty: f64, depth: usize) -> Result<Acq, Blk> {
        if qty <= 0.0 {
            return Ok(Acq::default());
        }
        if depth > ACQUIRE_MAX_DEPTH {
            return Err(Blk::plain(BlockReason::NoSource));
        }
        let mut best: Option<(f64, Acq)> = None;
        let mut errs: Vec<Blk> = Vec::new();
        let mut consider = |r: Result<Acq, Blk>, best: &mut Option<(f64, Acq)>| {
            match r.and_then(|a| self.training(c, &a.gaps).map(|t| (a.work + t, a))) {
                Ok((cost, a)) if cost.is_finite() => {
                    if best.as_ref().is_none_or(|b| cost < b.0) { *best = Some((cost, a)); }
                }
                Ok(_) => errs.push(Blk::plain(BlockReason::NoSource)),
                Err(b) => errs.push(b),
            }
        };
        // 1. coleta
        if let Some((res, gpu)) = self.gather_source(c, item) {
            consider(Ok(Acq { work: avg_move() + qty * gpu * per_gather(res.level), gaps: Vec::new() }), &mut best);
        } else if let Some((res, gpu)) = self.lowest_source(item) {
            consider(Ok(Acq { work: avg_move() + qty * gpu * per_gather(res.level), gaps: vec![(res.skill.clone(), res.level)] }),
                &mut best);
        }
        // 2. drop de monstro
        for (m, kpu) in self.drop_sources(item) {
            let r = self.kill_cost(c, m).map(|kc| Acq { work: kc.setup + qty * kpu * kc.per_kill, gaps: Vec::new() })
                .ok_or_else(|| monster_blk(c, m));
            consider(r, &mut best);
        }
        // 3. receita
        if self.k.recipe(item).is_some() {
            consider(self.craft_branch(c, item, qty, depth), &mut best);
        }
        // 4. compra (último recurso)
        if best.is_none()
            && let Some(m) = self.market
            && let Some(o) = m.buy_offer(item, qty.min(i32::MAX as f64) as i32)
        {
            let r = if c.gold as f64 >= o.unit_price as f64 * qty {
                Ok(Acq { work: avg_move() + S.trade, gaps: Vec::new() })
            } else {
                Err(Blk { reason: BlockReason::NotAfford, prereq: None, hint: f64::INFINITY, price: None })
            };
            consider(r, &mut best);
        }
        match best {
            Some((_, a)) => Ok(a),
            None => Err(errs.into_iter().min_by(|a, b| a.hint.total_cmp(&b.hint)).unwrap_or(Blk::plain(BlockReason::NoSource))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Character, InventorySlot, ItemStack};
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{
        CraftInfo, DropRate, Effect, Item, MapContent, MapInteractions, MapTile, Monster, NpcItem, Objective,
        RecipeItem, Resource,
    };
    use std::sync::Arc;

    // ---- mundo de teste (stats reais de chicken/blue_slime/water_bow/copper_helmet do cache) ----

    fn drop(code: &str, rate: i32) -> DropRate {
        DropRate { code: code.into(), rate, min_quantity: 1, max_quantity: 1 }
    }
    #[allow(clippy::too_many_arguments)]
    fn mob(code: &str, level: i32, hp: i32, atk_water: i32, res_water: i32, init: i32, drops: Vec<DropRate>) -> Monster {
        Monster {
            code: code.into(), name: code.into(), level, hp,
            attack_fire: 0, attack_earth: 0, attack_water: atk_water, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water, res_air: 0,
            min_gold: 0, max_gold: 0, drops, critical_strike: 0, initiative: init, effects: vec![],
        }
    }
    fn res(code: &str, skill: &str, level: i32, item: &str) -> Resource {
        Resource { code: code.into(), skill: skill.into(), level, drops: vec![drop(item, 1)] }
    }
    fn raw(code: &str) -> Item {
        Item { code: code.into(), name: code.into(), level: 1, type_: "resource".into(), subtype: String::new(),
            craft: None, effects: vec![], conditions: vec![] }
    }
    fn craft(code: &str, type_: &str, skill: &str, level: i32, ings: &[(&str, i32)]) -> Item {
        Item { code: code.into(), name: code.into(), level, type_: type_.into(), subtype: String::new(),
            craft: Some(CraftInfo { skill: skill.into(), level,
                items: ings.iter().map(|(c, q)| RecipeItem { code: (*c).into(), quantity: *q }).collect(), quantity: 1 }),
            effects: vec![], conditions: vec![] }
    }
    fn gear(code: &str, type_: &str, effects: &[(&str, i32)]) -> Item {
        Item { code: code.into(), name: code.into(), level: 1, type_: type_.into(), subtype: String::new(), craft: None,
            effects: effects.iter().map(|(c, v)| Effect { code: (*c).into(), value: *v }).collect(), conditions: vec![] }
    }
    fn tile(x: i32, y: i32, type_: &str, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: type_.into(), code: code.into() }) } }
    }

    fn world() -> Knowledge {
        let mut slimy = mob("slimy", 1, 10, 1, 0, 0, vec![]);
        slimy.effects = vec![Effect { code: "poison".into(), value: 5 }];
        let mut zero = mob("zero_mob", 1, 10, 0, 0, 0, vec![drop("ghost_item", 0)]);
        zero.drops.push(DropRate { code: "dust".into(), rate: 5, min_quantity: 0, max_quantity: 0 });
        let monsters = vec![
            // chicken real: hp 60, attack_water 4, initiative 50; drops reais.
            mob("chicken", 1, 60, 4, 0, 50, vec![drop("raw_chicken", 2), drop("feather", 8), drop("golden_egg", 1000)]),
            mob("blue_slime", 6, 120, 15, 25, 100, vec![drop("blue_slimeball", 10)]),
            mob("dragon", 30, 5000, 200, 50, 300, vec![drop("dragon_bone", 1)]),
            // Vencível pelo Vang (nível 5): 7 golpes, 6 × 4 de dano recebido.
            mob("sheep", 5, 120, 4, 0, 50, vec![]),
            slimy,
            zero,
            mob("event_mob", 1, 10, 0, 0, 0, vec![drop("event_item", 1)]), // sem tile no mapa
        ];
        let resources = vec![
            res("copper_rocks", "mining", 1, "copper_ore"),
            res("iron_rocks", "mining", 10, "iron_ore"),
            res("gold_rocks", "mining", 20, "gold_ore"),
            res("ash_tree", "woodcutting", 1, "ash_wood"),
            res("birch_tree", "woodcutting", 10, "birch_wood"),
            Resource { code: "fake_rocks".into(), skill: "mining".into(), level: 1, drops: vec![drop("fake_ore", 0)] },
        ];
        let items = vec![
            raw("copper_ore"), raw("iron_ore"), raw("gold_ore"), raw("raw_chicken"), raw("feather"),
            raw("golden_egg"), raw("unobtainium"), raw("cowhide"), raw("blue_slimeball"), raw("dragon_bone"),
            raw("hard_leather"), raw("ash_wood"), raw("birch_wood"), raw("fake_ore"),
            craft("alloy_bar", "resource", "mining", 10, &[("iron_ore", 5), ("birch_wood", 5)]),
            craft("copper_bar", "resource", "mining", 1, &[("copper_ore", 10)]),
            craft("iron_bar", "resource", "mining", 10, &[("iron_ore", 10)]),
            craft("copper_dagger", "weapon", "weaponcrafting", 1, &[("copper_bar", 6)]),
            craft("cooked_chicken", "consumable", "cooking", 1, &[("raw_chicken", 1)]),
            craft("mystery_bar", "resource", "mining", 1, &[("unobtainium", 3)]),
            {
                // Condição real: cooked_wolf_meat exige nível > 14.
                let mut m = craft("cooked_wolf_meat", "consumable", "cooking", 1, &[("raw_chicken", 1)]);
                m.conditions = vec![crate::gear::Condition { code: "level".into(), operator: "gt".into(), value: 14 }];
                m
            },
            {
                let mut m = craft("miner_snack", "consumable", "cooking", 1, &[("raw_chicken", 1)]);
                m.conditions = vec![crate::gear::Condition { code: "mining_level".into(), operator: "gt".into(), value: 14 }];
                m
            },
            {
                let mut b = gear("water_bow", "weapon", &[("attack_water", 16), ("critical_strike", 35)]);
                b.level = 5;
                b
            },
            gear("copper_helmet", "helmet", &[("hp", 20), ("dmg", 3)]),
        ];
        let maps = vec![
            tile(0, 1, "monster", "chicken"), tile(2, 2, "monster", "blue_slime"), tile(9, 9, "monster", "dragon"), tile(7, 1, "monster", "sheep"),
            tile(3, 3, "monster", "slimy"), tile(5, 5, "monster", "zero_mob"),
            tile(2, 0, "resource", "copper_rocks"), tile(1, 7, "resource", "iron_rocks"), tile(8, 8, "resource", "gold_rocks"),
            tile(0, 8, "resource", "ash_tree"), tile(0, 9, "resource", "birch_tree"), tile(9, 0, "resource", "fake_rocks"),
            tile(4, 1, "bank", "bank"),
            tile(1, 5, "workshop", "mining"), tile(2, 1, "workshop", "weaponcrafting"), tile(1, 1, "workshop", "cooking"),
            tile(3, 4, "npc", "tailor"), tile(6, 6, "npc", "nomadic_merchant"),
            tile(1, 2, "tasks_master", "monsters"),
        ];
        Knowledge::build(resources, maps, monsters, items)
    }

    // Personagem sem gear: ataque 0 → não mata nada.
    fn plain(name: &str, level: i32) -> Character {
        Character {
            name: name.into(), level, hp: 170, max_hp: 170, inventory_max_items: 100,
            mining_level: 1, woodcutting_level: 1, fishing_level: 1, cooking_level: 1, alchemy_level: 1,
            weaponcrafting_level: 1, gearcrafting_level: 1, jewelrycrafting_level: 1,
            ..Default::default()
        }
    }
    // Shape real (captura de luta vs chicken): Vang_Blade nível 5, water_bow + copper_helmet,
    // max_hp 190, attack_water 16, crit 35, dmg 3, initiative 100.
    fn vang(name: &str) -> Character {
        Character {
            max_hp: 190, hp: 190, attack_water: 16, critical_strike: 35, dmg: 3, initiative: 100,
            weapon_slot: "water_bow".into(), helmet_slot: "copper_helmet".into(), gold: 0,
            ..plain(name, 5)
        }
    }
    fn view(k: &Knowledge, c: &Character) -> CharView {
        CharView::from_character(k, c, Arc::from(Vec::<ItemStack>::new()))
    }
    fn obj(type_: &str, target: Option<&str>, total: i32) -> Objective {
        Objective { type_: type_.into(), target: target.map(Into::into), total }
    }
    fn est(k: &Knowledge, chars: &[CharView], o: &Objective, remaining: i32) -> Estimate {
        estimate_objective(k, None, &[], chars, o, remaining, &RateTable::default())
    }
    fn work(e: &Estimate) -> (f64, Vec<String>, WorkKind) {
        match e {
            Estimate::Work { seconds, executors, kind } => (*seconds, executors.clone(), kind.clone()),
            other => panic!("esperava Work, veio {other:?}"),
        }
    }
    fn blocked(e: &Estimate) -> (BlockReason, Option<Prereq>) {
        match e {
            Estimate::Blocked { reason, prerequisite, .. } => (*reason, prerequisite.clone()),
            other => panic!("esperava Blocked, veio {other:?}"),
        }
    }
    fn prereq_seconds(e: &Estimate) -> Option<f64> {
        match e {
            Estimate::Blocked { prerequisite_seconds, .. } => *prerequisite_seconds,
            other => panic!("esperava Blocked, veio {other:?}"),
        }
    }

    // ---- gear ----

    // Javali: desarmado perde; uma espada fabricável vence. Titã: nada alcançável vence.
    fn gear_world() -> Knowledge {
        let mut sword = craft("iron_sword", "weapon", "weaponcrafting", 1, &[("copper_ore", 10)]);
        sword.effects = vec![Effect { code: "attack_earth".into(), value: 20 }];
        Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")],
            vec![tile(1, 0, "monster", "boar"), tile(2, 2, "monster", "titan"), tile(2, 0, "resource", "copper_rocks"),
                 tile(2, 1, "workshop", "weaponcrafting"), tile(4, 1, "bank", "bank")],
            vec![mob("boar", 1, 60, 4, 0, 0, vec![]), mob("titan", 1, 100_000, 500, 0, 0, vec![])],
            vec![raw("copper_ore"), sword],
        )
    }

    fn kill(k: &Knowledge, chars: &[CharView], monster: &str) -> Estimate {
        est(k, chars, &obj("combat_kill", Some(monster), 10), 10)
    }

    #[test]
    fn a_gear_blocked_kill_is_priced_and_ranked_above_hard_blocked() {
        let k = gear_world();
        let chars = [view(&k, &plain("Ana", 5))];
        let boar = kill(&k, &chars, "boar");
        assert_eq!(blocked(&boar), (BlockReason::MonsterTooStrong, Some(Prereq::GetGear { name: "Ana".into(), monster: "boar".into() })));
        assert!(prereq_seconds(&boar).is_some_and(|s| s >= 10.0 * S.gather), "{:?}", prereq_seconds(&boar));
        let ach = |code: &str, target: &str| crate::world::models::Achievement {
            code: code.into(), name: code.into(), points: 2,
            objectives: vec![obj("combat_kill", Some(target), 10)],
        };
        let ranked = crate::planner::rank::rank(&[ach("a_titan", "titan"), ach("b_boar", "boar")], &[], |a, i, rem| {
            est(&k, &chars, &a.objectives[i], rem)
        });
        assert_eq!(ranked[0].code, "b_boar");
        assert!(!ranked[0].hard_blocked() && ranked[0].points_per_hour > 0.0);
        assert!(ranked[1].hard_blocked());
    }

    #[test]
    fn an_unreachable_monster_stays_unpriced() {
        let k = gear_world();
        let e = kill(&k, &[view(&k, &plain("Ana", 5))], "titan");
        assert_eq!(blocked(&e).0, BlockReason::MonsterTooStrong);
        assert_eq!(prereq_seconds(&e), None);
    }

    #[test]
    fn pricing_uses_the_executing_characters_own_materials() {
        let k = gear_world();
        let bare = kill(&k, &[view(&k, &plain("Ana", 5))], "boar");
        let mut stocked = plain("Ana", 5);
        stocked.inventory = vec![InventorySlot { slot: 1, code: "copper_ore".into(), quantity: 10 }];
        let rich = kill(&k, &[view(&k, &stocked)], "boar");
        assert!(prereq_seconds(&rich).unwrap() < prereq_seconds(&bare).unwrap());
        // O mesmo par é calculado uma vez por refresh.
        let cache = TrainCache::default();
        let chars = [view(&k, &plain("Ana", 5))];
        let cx = Cx { k: &k, market: None, npc_items: &[], cache: &cache };
        let p = Prereq::GetGear { name: "Ana".into(), monster: "boar".into() };
        assert_eq!(cx.prereq_seconds(&chars, &p), cx.prereq_seconds(&chars, &p));
        assert_eq!(cache.gear_seconds.borrow().len(), 1);
    }

    // ---- combate ----

    #[test]
    fn a_trusted_effect_lets_the_planner_price_the_kill() {
        use crate::world::effects::{CombatEffect, Status};
        let k = world();
        let mut strong = [view(&k, &plain("Ana", 5))];
        strong[0].base.attack = [0, 200, 0, 0];
        let kill = obj("combat_kill", Some("slimy"), 10);
        assert_eq!(blocked(&est(&k, &strong, &kill, 10)).0, BlockReason::Unsupported);
        k.effects().set(CombatEffect::Poison, Status::Trusted);
        assert!(matches!(est(&k, &strong, &kill, 10), Estimate::Work { .. }));
    }

    #[test]
    fn kill_uses_best_character_and_simulator() {
        let k = world();
        let chars = [view(&k, &plain("Ana", 5)), view(&k, &vang("Vang"))];
        let (s, ex, kind) = work(&est(&k, &chars, &obj("combat_kill", Some("chicken"), 100), 10));
        assert_eq!(ex, vec!["Vang".to_string()], "só quem vence a luta executa");
        assert_eq!(kind, WorkKind::Kill { monster: "chicken".into() });
        // O melhor personagem decide: o mesmo preço que o Vang sozinho.
        let (alone, _, _) = work(&est(&k, &chars[1..], &obj("combat_kill", Some("chicken"), 100), 10));
        assert_eq!(s, alone);
        assert!(s > 0.0 && s.is_finite());
    }

    #[test]
    fn kill_counts_owned_gear_from_pool() {
        // Sem arma vestida, mas com water_bow no inventário: o best_loadout veste e vence.
        let k = world();
        let mut c = plain("Ana", 5);
        c.inventory = vec![InventorySlot { slot: 1, code: "water_bow".into(), quantity: 1 }];
        let (_, ex, _) = work(&est(&k, &[view(&k, &c)], &obj("combat_kill", Some("chicken"), 10), 10));
        assert_eq!(ex, vec!["Ana".to_string()]);
    }

    #[test]
    fn kill_blocked_gives_gear_or_level_prerequisite() {
        let k = world();
        // Nível basta (chicken nível 1 ≤ 5), falta gear.
        let (r, p) = blocked(&est(&k, &[view(&k, &plain("Ana", 5))], &obj("combat_kill", Some("chicken"), 10), 10));
        assert_eq!(r, BlockReason::MonsterTooStrong);
        assert_eq!(p, Some(Prereq::GetGear { name: "Ana".into(), monster: "chicken".into() }));
        // Monstro acima do nível: subir o mais forte (maior nível; empate → nome) um nível.
        let chars = [view(&k, &plain("Zed", 3)), view(&k, &vang("Vang"))];
        let (r, p) = blocked(&est(&k, &chars, &obj("combat_kill", Some("dragon"), 10), 10));
        assert_eq!(r, BlockReason::MonsterTooStrong);
        assert_eq!(p, Some(Prereq::LevelCharacter { name: "Vang".into(), level: 6 }));
        // O custo do pré-requisito vem junto: subir o Vang ao 6 (finito).
        let e = est(&k, &chars, &obj("combat_kill", Some("dragon"), 10), 10);
        assert!(prereq_seconds(&e).is_some_and(|s| s.is_finite() && s > 0.0));
        // Gear SEM preço (review final, I3): o esforço de gear não está ligado ao planejador, então
        // o objetivo fica bloqueado de vez em vez de se passar por "subir 1 nível".
        let cx = Cx { k: &k, market: None, npc_items: &[], cache: &TrainCache::default() };
        assert_eq!(cx.prereq_seconds(&chars, &Prereq::GetGear { name: "Vang".into(), monster: "chicken".into() }), Some(0.0), "já vence");
        assert!(cx.prereq_seconds(&chars, &Prereq::LevelCharacter { name: "Vang".into(), level: 6 }).is_some_and(|s| s.is_finite() && s > 0.0));
        // Quem não vence monstro nenhum não sobe de nível: sem preço (continua bloqueado de vez).
        assert_eq!(prereq_seconds(&est(&k, &[view(&k, &plain("Ana", 5))], &obj("combat_kill", Some("chicken"), 10), 10)), None);
    }

    #[test]
    fn kill_unknown_unmodeled_or_unplaced_monster_is_blocked() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        assert_eq!(blocked(&est(&k, &chars, &obj("combat_kill", Some("nope"), 10), 10)).0, BlockReason::NoData);
        assert_eq!(blocked(&est(&k, &chars, &obj("combat_kill", Some("slimy"), 10), 10)), (BlockReason::Unsupported, None));
        assert_eq!(blocked(&est(&k, &chars, &obj("combat_kill", Some("event_mob"), 10), 10)).0, BlockReason::NoSource);
        assert_eq!(blocked(&est(&k, &chars, &obj("combat_kill", None, 10), 10)).0, BlockReason::NoData);
    }

    #[test]
    fn real_shaped_chicken_seconds_per_kill_in_capture_range() {
        // Captura real: Vang_Blade vs chicken = 7 turnos, cooldown 14 s, 12 de dano recebido.
        let k = world();
        let (s, _, _) = work(&est(&k, &[view(&k, &vang("Vang"))], &obj("combat_kill", Some("chicken"), 1000), 1000));
        let per_kill = s / 1000.0;
        assert!((17.0..=40.0).contains(&per_kill), "segundos por kill = {per_kill}");
        // Exato: luta 2 × 2 × 4 golpes = 16 s; descanso 12 HP × 0,5 s/HP = 6 s; banco 63 s / 50 kills.
        let (s1, _, _) = work(&est(&k, &[view(&k, &vang("Vang"))], &obj("combat_kill", Some("chicken"), 1000), 1));
        let (s1001, _, _) = work(&est(&k, &[view(&k, &vang("Vang"))], &obj("combat_kill", Some("chicken"), 1001), 1001));
        assert!(((s1001 - s1) / 1000.0 - (16.0 + 6.0 + 63.0 / 50.0)).abs() < 1e-9);
    }

    #[test]
    fn drop_divides_by_rate() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        // feather rate 8 (1 em 8), 1 por drop: 10 penas = 80 kills.
        let (drop_s, ex, kind) = work(&est(&k, &chars, &obj("combat_drop", Some("feather"), 10), 10));
        let (kill_s, _, _) = work(&est(&k, &chars, &obj("combat_kill", Some("chicken"), 80), 80));
        assert!((drop_s - kill_s).abs() < 1e-6, "drop {drop_s} vs kill {kill_s}");
        assert_eq!(ex, vec!["Vang".to_string()]);
        assert_eq!(kind, WorkKind::Drop { item: "feather".into(), monster: "chicken".into() });
    }

    #[test]
    fn zero_rate_or_zero_quantity_drop_is_blocked_not_infinite() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        assert_eq!(blocked(&est(&k, &chars, &obj("combat_drop", Some("ghost_item"), 10), 10)).0, BlockReason::NoSource);
        assert_eq!(blocked(&est(&k, &chars, &obj("combat_drop", Some("dust"), 10), 10)).0, BlockReason::NoSource);
    }

    // ---- coleta ----

    #[test]
    fn gather_with_skill_counts_gathers() {
        let k = world();
        let (s, ex, kind) = work(&est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("copper_ore"), 100), 100));
        assert_eq!(kind, WorkKind::Gather { item: "copper_ore".into(), resource: "copper_rocks".into() });
        assert_eq!(ex, vec!["Ana".to_string()]);
        // 1 move + 100 × (30 s + nível 1 / 2 + banco 63 s / 80 coletas).
        assert!((s - (30.0 + 100.0 * (30.5 + 63.0 / 80.0))).abs() < 1e-9, "s = {s}");
    }

    #[test]
    fn gather_without_skill_adds_bounded_training() {
        let k = world();
        // iron_rocks exige mining 10; Ana tem 1 → treino (copper_rocks) somado ao trabalho.
        let (s, ex, kind) = work(&est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("iron_ore"), 10), 10));
        assert_eq!(kind, WorkKind::Gather { item: "iron_ore".into(), resource: "iron_rocks".into() });
        assert_eq!(ex, vec!["Ana".to_string()]);
        assert!(s > 3600.0 && s < 12.0 * 3600.0 + 10.0 * 60.0, "s = {s}");
        // Com alguém já no nível, ele executa (sem treino) e o preço cai.
        let mut miner = plain("Miner", 1);
        miner.mining_level = 10;
        let chars = [view(&k, &plain("Ana", 1)), view(&k, &miner)];
        let (s2, ex2, _) = work(&est(&k, &chars, &obj("gathering", Some("iron_ore"), 10), 10));
        assert_eq!(ex2, vec!["Miner".to_string()]);
        assert!(s2 < s);
    }

    #[test]
    fn gather_with_unbounded_training_is_blocked_with_train_prereq() {
        let k = world();
        let (r, p) = blocked(&est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("gold_ore"), 10), 10));
        assert_eq!(r, BlockReason::SkillTooLow);
        assert_eq!(p, Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 2 }));
        // Treino sem limite para todos: o pré-requisito vai para quem tem a skill mais alta
        // (não para o primeiro nome).
        let mut miner = plain("Zeca", 1);
        miner.mining_level = 8;
        let chars = [view(&k, &plain("Ana", 1)), view(&k, &miner)];
        let (_, p) = blocked(&est(&k, &chars, &obj("gathering", Some("gold_ore"), 10), 10));
        assert_eq!(p, Some(Prereq::TrainSkill { name: "Zeca".into(), skill: "mining".into(), level: 9 }));
        // Item sem recurso algum.
        assert_eq!(blocked(&est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("feather"), 10), 10)).0,
            BlockReason::NoSource);
        // Drop de recurso com taxa 0: mesma guarda dos drops de monstro.
        assert_eq!(blocked(&est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("fake_ore"), 10), 10)).0,
            BlockReason::NoSource);
    }

    // Oráculo: Σ por nível das ações até o próximo, cada nível com a melhor atividade DELE.
    fn per_level_seconds(k: &Knowledge, c: &Character, skill: &str, to: i32) -> f64 {
        let cache = TrainCache::default();
        let cx = Cx { k, market: None, npc_items: &[], cache: &cache };
        let from = view(k, c).skills.level(skill);
        (from..to).map(|l| {
            let mut v = view(k, c);
            v.skills.set(skill, l);
            if l > from { v.skill_xp = Default::default(); }
            cx.train_raw(&v, skill, l + 1)
        }).sum()
    }

    #[test]
    fn training_beyond_the_bound_steps_one_level_but_prices_the_whole_path() {
        // Mining 20 estoura as 12 h: o passo executado é UM nível, mas o preço do pré-requisito
        // (o que o ranking usa) é o caminho inteiro até o nível que o objetivo exige.
        let k = world();
        let c = plain("Ana", 1);
        let e = est(&k, &[view(&k, &c)], &obj("gathering", Some("gold_ore"), 10), 10);
        assert_eq!(blocked(&e).1, Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 2 }));
        let full = prereq_seconds(&e).expect("caminho com preço");
        let expect = per_level_seconds(&k, &c, "mining", 20);
        assert!(expect.is_finite() && expect > TRAINING_BOUND_SECONDS, "{expect}");
        assert!((full - expect).abs() < 1e-6, "{full} vs {expect}");
    }

    #[test]
    fn unbounded_full_training_stays_unpriced() {
        // Só copper_rocks (nível 1) e gold_rocks (20): o copper para de dar XP no nível 12.
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore"), res("gold_rocks", "mining", 20, "gold_ore")],
            vec![tile(2, 0, "resource", "copper_rocks"), tile(8, 8, "resource", "gold_rocks")],
            vec![], vec![raw("copper_ore"), raw("gold_ore")],
        );
        let e = est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("gold_ore"), 10), 10);
        assert_eq!(blocked(&e).1, Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 2 }));
        assert_eq!(prereq_seconds(&e), None);
    }

    #[test]
    fn two_gaps_are_priced_together() {
        let k = world();
        let c = plain("Ana", 1);
        let e = est(&k, &[view(&k, &c)], &obj("crafting", Some("alloy_bar"), 1), 1);
        let expect = per_level_seconds(&k, &c, "mining", 10) + per_level_seconds(&k, &c, "woodcutting", 10);
        let got = prereq_seconds(&e).expect("preço das duas lacunas");
        assert!((got - expect).abs() < 1e-6, "{got} vs {expect}");
    }

    #[test]
    fn use_skill_condition_also_steps_one_level_with_the_full_price() {
        let k = world();
        let c = plain("Ana", 1);
        let e = est(&k, &[view(&k, &c)], &obj("use", Some("miner_snack"), 10), 10);
        assert_eq!(blocked(&e), (BlockReason::SkillTooLow,
            Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 2 })));
        let got = prereq_seconds(&e).expect("preço até mining 15");
        assert!((got - per_level_seconds(&k, &c, "mining", 15)).abs() < 1e-6, "{got}");
    }

    // ---- craft ----

    #[test]
    fn craft_uses_resolver_effort() {
        let k = world();
        let a = view(&k, &plain("Ana", 1));
        let (s, ex, kind) = work(&est(&k, std::slice::from_ref(&a), &obj("crafting", Some("copper_bar"), 5), 5));
        assert_eq!(kind, WorkKind::Craft { item: "copper_bar".into() });
        assert_eq!(ex, vec!["Ana".to_string()]);
        // Resolvedor: 10 coletas + 1 craft = 11 ações por barra.
        let r = crate::world::resolver::resolve(&k, &a.skills, &crate::world::resolver::Owned { inventory: &[], bank: &[] },
            "copper_bar", 1, None);
        assert_eq!(r.effort, 11.0);
        // Crafts a 5 s, coletas a 30,5 s: 1 move + 5 crafts + (1 move + 50 coletas com banco).
        let expect = 30.0 + 5.0 * 5.0 + 30.0 + 50.0 * (30.5 + 63.0 / 80.0);
        assert!((s - expect).abs() < 1e-9, "s = {s}, esperado {expect}");
    }

    #[test]
    fn craft_adds_training_from_needs_skills_and_unresolvable_blocks() {
        let k = world();
        let a = [view(&k, &plain("Ana", 1))];
        let (plain_s, _, _) = work(&est(&k, &a, &obj("crafting", Some("copper_bar"), 1), 1));
        let (iron_s, _, _) = work(&est(&k, &a, &obj("crafting", Some("iron_bar"), 1), 1));
        assert!(iron_s > plain_s + 3600.0, "treino de mining 10 somado: {iron_s}");
        assert_eq!(blocked(&est(&k, &a, &obj("crafting", Some("mystery_bar"), 1), 1)).0, BlockReason::NoSource);
        // Duas lacunas (mining 10 e woodcutting 10, ~9 h cada): o teto de 12 h vale para a SOMA.
        let e = est(&k, &a, &obj("crafting", Some("alloy_bar"), 1), 1);
        let (r, p) = blocked(&e);
        assert_eq!(r, BlockReason::SkillTooLow);
        assert!(matches!(p, Some(Prereq::TrainSkill { ref skill, level: 2, .. }) if skill == "mining" || skill == "woodcutting"));
        assert!(prereq_seconds(&e).is_some_and(|s| s > TRAINING_BOUND_SECONDS), "o caminho inteiro das duas lacunas");
        assert_eq!(blocked(&est(&k, &a, &obj("crafting", Some("nope"), 1), 1)).0, BlockReason::NoData);
    }

    // ---- nível, tasks ----

    #[test]
    fn combat_level_uses_xp_and_only_the_best_leveler() {
        let k = world();
        let chars = [view(&k, &plain("Ana", 5)), view(&k, &vang("Vang"))];
        let (s, ex, kind) = work(&est(&k, &chars, &obj("combat_level", None, 10), 5));
        assert_eq!(kind, WorkKind::LevelUp);
        assert_eq!(ex, vec!["Vang".to_string()], "nível não se divide: um executor");
        assert!(s > 0.0 && s.is_finite());
        // Mais níveis → mais tempo.
        let (s2, _, _) = work(&est(&k, &chars, &obj("combat_level", None, 15), 10));
        assert!(s2 > s);
        // Ninguém vence nada → bloqueado.
        assert_eq!(blocked(&est(&k, &chars[..1], &obj("combat_level", None, 10), 5)).0, BlockReason::MonsterTooStrong);
    }

    #[test]
    fn task_prices_task_kills_on_the_strongest_beatable_monster_up_to_own_level() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        let (one, ex, kind) = work(&est(&k, &chars, &obj("task", None, 100), 1));
        let (two, _, _) = work(&est(&k, &chars, &obj("task", None, 100), 2));
        assert_eq!(kind, WorkKind::Tasks);
        assert_eq!(ex, vec!["Vang".to_string()]);
        assert!((two - 2.0 * one).abs() < 1e-6);
        // Vang (nível 5) vence chicken (1) e sheep (5): a task é precificada no sheep, não no chicken.
        let kills = TASK_KILLS as i32;
        assert_eq!(kills, 200);
        let (sheep, _, _) = work(&est(&k, &chars, &obj("combat_kill", Some("sheep"), kills), kills));
        let (chicken, _, _) = work(&est(&k, &chars, &obj("combat_kill", Some("chicken"), kills), kills));
        assert!(sheep > chicken);
        assert!(one >= sheep, "uma task ≥ {kills} kills de sheep: {one} vs {sheep}");
        // Ninguém vence nada até o próprio nível → bloqueado.
        assert_eq!(blocked(&est(&k, &[view(&k, &plain("Ana", 5))], &obj("task", None, 100), 1)).0,
            BlockReason::MonsterTooStrong);
    }

    #[test]
    fn task_with_unbeatable_current_monster_needs_cancel_or_blocks() {
        let k = world();
        let base = [view(&k, &vang("Vang"))];
        let (free, _, _) = work(&est(&k, &base, &obj("task", None, 100), 2));
        let stuck = Character { task: "dragon".into(), task_type: "monsters".into(), task_total: 10, ..vang("Vang") };
        // Com 1 tasks_coin: cancela (1 move + 1 ação) e segue.
        let with_coin = Character { inventory: vec![InventorySlot { slot: 1, code: "tasks_coin".into(), quantity: 1 }],
            ..stuck.clone() };
        let (s, _, _) = work(&est(&k, &[view(&k, &with_coin)], &obj("task", None, 100), 2));
        assert!((s - free - (30.0 + 3.0)).abs() < 1e-6, "{s} vs {free}");
        // Sem moeda: preso na task do dragon → bloqueado com o pré-requisito de combate.
        let (r, p) = blocked(&est(&k, &[view(&k, &stuck)], &obj("task", None, 100), 2));
        assert_eq!(r, BlockReason::MonsterTooStrong);
        assert_eq!(p, Some(Prereq::LevelCharacter { name: "Vang".into(), level: 6 }));
        // Task vencível atual: nada muda.
        let ok_task = Character { task: "chicken".into(), task_type: "monsters".into(), task_total: 10, ..vang("Vang") };
        assert_eq!(work(&est(&k, &[view(&k, &ok_task)], &obj("task", None, 100), 2)).0, free);
        // Review final, I2: o passo é +1 nível, mas o PREÇO é chegar ao nível do monstro da task (30),
        // e o trabalho travado tem piso de 2 tasks × TASK_KILLS lutas.
        let stuck_view = [view(&k, &stuck)];
        let e = est(&k, &stuck_view, &obj("task", None, 100), 2);
        let cx = Cx { k: &k, market: None, npc_items: &[], cache: &TrainCache::default() };
        let one = cx.prereq_seconds(&stuck_view, &Prereq::LevelCharacter { name: "Vang".into(), level: 6 });
        let price = prereq_seconds(&e);
        assert!(price.zip(one).is_some_and(|(p, o)| p > 3.0 * o), "{price:?} vs +1 nível {one:?}");
        let Estimate::Blocked { locked_seconds, .. } = e else { unreachable!() };
        assert!(locked_seconds.is_some_and(|l| l >= 2.0 * TASK_KILLS * 17.0), "{locked_seconds:?}");
        // Compra em tasks_coin travada pela mesma task: o piso inclui as tasks das moedas que faltam
        // (5 × 6 moedas = 30 → 10 tasks), não só as 3 s da troca.
        let npcs = [npc("feather", "tailor", "tasks_coin", Some(6), None)];
        let e = estimate_objective(&k, None, &npcs, &stuck_view, &obj("npc_buy", Some("feather"), 5), 5, &RateTable::default());
        let Estimate::Blocked { reason, locked_seconds, prerequisite_seconds, .. } = e else { panic!("{e:?}") };
        assert_eq!(reason, BlockReason::NotAfford);
        assert!(prerequisite_seconds.zip(one).is_some_and(|(p, o)| p > 3.0 * o), "{prerequisite_seconds:?}");
        assert!(locked_seconds.is_some_and(|l| l >= 10.0 * TASK_KILLS * 17.0), "{locked_seconds:?}");
    }

    // ---- NPC ----

    fn npc(code: &str, npc: &str, currency: &str, buy: Option<i32>, sell: Option<i32>) -> NpcItem {
        NpcItem { code: code.into(), npc: npc.into(), currency: currency.into(), buy_price: buy, sell_price: sell }
    }

    #[test]
    fn npc_buy_needs_gold_or_currency() {
        let k = world();
        let o = obj("npc_buy", Some("hard_leather"), 25);
        let r = RateTable::default();
        let npcs = [npc("hard_leather", "tailor", "gold", Some(100), None)];
        let poor = [view(&k, &vang("Vang"))];
        assert_eq!(blocked(&estimate_objective(&k, None, &npcs, &poor, &o, 5, &r)), (BlockReason::NotAfford, None));
        let rich = [view(&k, &Character { gold: 1000, ..vang("Vang") })];
        let (s, ex, kind) = work(&estimate_objective(&k, None, &npcs, &rich, &o, 5, &r));
        assert_eq!(kind, WorkKind::NpcBuy { item: "hard_leather".into(), npc: "tailor".into() });
        assert_eq!(ex, vec!["Vang".to_string()]);
        assert!(s > 0.0 && s < 120.0);
        // Moeda-item sem fonte → não dá para pagar.
        let barter = [npc("hard_leather", "tailor", "cowhide", Some(3), None)];
        assert_eq!(blocked(&estimate_objective(&k, None, &barter, &poor, &o, 5, &r)).0, BlockReason::NotAfford);
        // Moeda-item obtenível (raw_chicken, drop de chicken): o custo de obtê-la entra.
        let chicken_pay = [npc("hard_leather", "tailor", "raw_chicken", Some(3), None)];
        let (s, _, _) = work(&estimate_objective(&k, None, &chicken_pay, &poor, &o, 5, &r));
        assert!(s > 15.0 * 2.0 * 17.0, "15 raw_chicken × 2 kills: {s}");
        // Sem NPC que venda → sem fonte.
        assert_eq!(blocked(&estimate_objective(&k, None, &[], &rich, &o, 5, &r)).0, BlockReason::NoSource);
        // Review final, I2 (shape real: sandwhisper_bag custa 230 moedas que só monstros 45+ dropam):
        // moeda-item travada atrás de um monstro forte → preço até o nível da fonte da moeda (dragon,
        // 30) e piso = moedas × kills por moeda × locked_kill — não "+1 nível e 3 s de troca".
        let bone_pay = [npc("hard_leather", "tailor", "dragon_bone", Some(10), None)];
        let e = estimate_objective(&k, None, &bone_pay, &poor, &obj("npc_buy", Some("hard_leather"), 1), 1, &r);
        let Estimate::Blocked { reason, prerequisite, prerequisite_seconds, locked_seconds } = e else { panic!("{e:?}") };
        assert_eq!((reason, prerequisite), (BlockReason::NotAfford, Some(Prereq::LevelCharacter { name: "Vang".into(), level: 6 })));
        let cx = Cx { k: &k, market: None, npc_items: &[], cache: &TrainCache::default() };
        let one = cx.prereq_seconds(&poor, &Prereq::LevelCharacter { name: "Vang".into(), level: 6 }).unwrap();
        assert!(prerequisite_seconds.is_some_and(|p| p > 3.0 * one), "{prerequisite_seconds:?} vs +1 nível {one}");
        assert!(locked_seconds.is_some_and(|l| l >= 10.0 * 17.0), "{locked_seconds:?}");
    }

    #[test]
    fn npc_sell_acquires_the_item() {
        let k = world();
        let npcs = [npc("golden_egg", "nomadic_merchant", "gold", None, Some(1000))];
        let chars = [view(&k, &vang("Vang"))];
        let (s, _, kind) = work(&estimate_objective(&k, None, &npcs, &chars, &obj("npc_sell", Some("golden_egg"), 5), 1,
            &RateTable::default()));
        assert_eq!(kind, WorkKind::NpcSell { item: "golden_egg".into(), npc: "nomadic_merchant".into() });
        assert!(s > 1000.0 * 15.0, "1 ovo = ~1000 kills: {s}");
    }

    // ---- use / recycling ----

    #[test]
    fn use_and_recycle_are_cycles() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        let (u, _, kind) = work(&est(&k, &chars, &obj("use", Some("cooked_chicken"), 100), 10));
        assert_eq!(kind, WorkKind::Use { item: "cooked_chicken".into() });
        // 10 raw_chicken (rate 2 → 20 kills) + 10 crafts + 10 usos.
        assert!(u > 20.0 * 17.0, "u = {u}");
        let (r, _, kind) = work(&est(&k, &chars, &obj("recycling", None, 1000), 10));
        assert_eq!(kind, WorkKind::Recycle { item: "copper_dagger".into() });
        // 10 adagas = 60 barras = 600 minérios. Barras: 1 move + 60 crafts × 5 s + minério (1 move +
        // 600 × (30.5 s + 63/80 s de banco)). Reciclagem devolve ~1/3 dos insumos: crédito sobre os
        // insumos. Total = 1 move + 2/3 × barras + 10 crafts × 5 s + 10 reciclagens × 3 s.
        let bars = 30.0 + 60.0 * 5.0 + 30.0 + 600.0 * (30.5 + 63.0 / 80.0);
        let expect = 30.0 + bars * 2.0 / 3.0 + 10.0 * 5.0 + 10.0 * 3.0;
        assert!((r - expect).abs() < 1e-6, "r = {r}, esperado {expect}");
        assert_eq!(blocked(&est(&k, &chars, &obj("use", Some("unobtainium"), 1), 1)).0, BlockReason::NoSource);
    }

    #[test]
    fn use_respects_item_conditions() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        let e = est(&k, &chars, &obj("use", Some("cooked_wolf_meat"), 100), 10);
        let (r, p) = blocked(&e);
        assert_eq!(r, BlockReason::LevelTooLow);
        assert_eq!(p, Some(Prereq::LevelCharacter { name: "Vang".into(), level: 15 }));
        // O custo do pré-requisito (subir do 5 ao 15) vem junto, finito e positivo.
        assert!(prereq_seconds(&e).is_some_and(|s| s.is_finite() && s > 0.0));
        // Nível 15: pode usar.
        let lvl15 = [view(&k, &Character { level: 15, ..vang("Vang") })];
        assert!(matches!(est(&k, &lvl15, &obj("use", Some("cooked_wolf_meat"), 100), 10), Estimate::Work { .. }));
    }

    // ---- tipos sem suporte, bordas ----

    #[test]
    fn favor_and_unknown_types_are_blocked() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        assert_eq!(blocked(&est(&k, &chars, &obj("favor", None, 50), 50)), (BlockReason::Unsupported, None));
        assert_eq!(blocked(&est(&k, &chars, &obj("brand_new_type", Some("x"), 5), 5)), (BlockReason::Unsupported, None));
    }

    #[test]
    fn finished_objective_is_free_and_no_characters_is_no_data() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        for rem in [0, -3] {
            assert_eq!(est(&k, &chars, &obj("combat_kill", Some("dragon"), 10), rem),
                Estimate::Work { seconds: 0.0, executors: vec![], kind: WorkKind::Done });
        }
        assert_eq!(blocked(&est(&k, &[], &obj("combat_kill", Some("chicken"), 10), 10)).0, BlockReason::NoData);
    }

    fn sweep() -> Vec<Objective> {
        let mut v = Vec::new();
        for t in ["combat_kill", "combat_drop", "gathering", "crafting", "use", "npc_buy", "npc_sell"] {
            for target in [None, Some("chicken"), Some("feather"), Some("copper_ore"), Some("iron_ore"), Some("gold_ore"),
                Some("copper_bar"), Some("iron_bar"), Some("mystery_bar"), Some("ghost_item"), Some("dust"),
                Some("cooked_chicken"), Some("golden_egg"), Some("dragon"), Some("slimy"), Some("zero_mob"), Some("")] {
                v.push(obj(t, target, 100));
            }
        }
        for t in ["combat_level", "task", "recycling", "favor", "?"] {
            v.push(obj(t, None, 100));
        }
        v
    }

    #[test]
    fn no_infinite_or_nan_anywhere() {
        let k = world();
        let npcs = [npc("golden_egg", "nomadic_merchant", "gold", None, Some(0)),
            npc("feather", "tailor", "tasks_coin", Some(0), None), npc("copper_ore", "tailor", "gold", Some(i32::MAX), None)];
        let sets = [vec![view(&k, &plain("Ana", 1))], vec![view(&k, &vang("Vang")), view(&k, &plain("Bo", 0))]];
        for chars in &sets {
            for o in sweep() {
                for rem in [1, 50, i32::MAX] {
                    if let Estimate::Work { seconds, .. } =
                        estimate_objective(&k, None, &npcs, chars, &o, rem, &RateTable::default())
                    {
                        assert!(seconds.is_finite() && seconds >= 0.0, "{o:?} rem {rem}: {seconds}");
                    }
                }
            }
        }
    }

    #[test]
    fn estimates_do_not_depend_on_position() {
        let k = world();
        let mut far = vang("Vang");
        far.x = 9;
        far.y = -7;
        let near = [view(&k, &vang("Vang"))];
        let far = [view(&k, &far)];
        for o in sweep() {
            assert_eq!(est(&k, &near, &o, 20), est(&k, &far, &o, 20), "{o:?}");
        }
    }

    #[test]
    fn rate_table_multiplier_is_applied_and_sanitized() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        let o = obj("combat_kill", Some("chicken"), 100);
        let (base, _, _) = work(&est(&k, &chars, &o, 10));
        let mut r = RateTable::default();
        r.set("combat_kill", 2.0);
        let (doubled, _, _) = work(&estimate_objective(&k, None, &[], &chars, &o, 10, &r));
        assert!((doubled - 2.0 * base).abs() < 1e-9);
        // Outro tipo não é afetado; multiplicador inválido vira 1.0.
        assert_eq!(r.multiplier("gathering"), 1.0);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            r.set("combat_kill", bad);
            assert_eq!(r.multiplier("combat_kill"), 1.0, "{bad}");
        }
    }

    #[test]
    fn executors_are_sorted_by_seconds_then_name() {
        let k = world();
        let chars = [view(&k, &vang("Zoe")), view(&k, &vang("Bia")), view(&k, &plain("Ana", 5))];
        let (_, ex, _) = work(&est(&k, &chars, &obj("combat_kill", Some("chicken"), 100), 10));
        assert_eq!(ex, vec!["Bia".to_string(), "Zoe".to_string()]);
    }
}
