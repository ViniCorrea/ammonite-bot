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
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::brain::loadout::{best_loadout, build_pool, loadout_stats, GearPool};
use crate::brain::training::best_training;
use crate::gear::{GearStats, Loadout, Slot};
use crate::models::{Character, InventorySlot, ItemStack, Skills};
use crate::world::knowledge::{effects_modeled, fight_accepted, Knowledge, SAFE_FINAL_HP_FRAC};
use crate::world::market::Market;
use crate::world::models::{Monster, NpcItem, Objective};
use crate::world::resolver::{resolve, Owned};
use crate::world::skills::{max_xp_at, SkillXp};

// ---- Segundos por ação ----

/// Segundos por ação, v1. Fonte: medianas de cooldown da captura real (logs/api-capture.jsonl,
/// spec slice 6 "Facts"): coleta 30, luta 17 (10–42), descanso 65, movimento ~5 por tile (mediana
/// de um move 30, mínimo 5), craft 5, banco/equip/troca/task 3. `use`/`recycle` sem medição ao
/// vivo: assumidos 3 como as outras ações curtas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecondsPerAction {
    pub gather: f64,
    /// Mediana geral de luta. O custo de uma luta específica usa os turnos previstos
    /// (FIGHT_SECONDS_PER_TURN); este número é a referência de calibração.
    pub fight: f64,
    /// Descanso de HP quase cheio (mediana). O custo por luta é a fração do HP perdida × isto.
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
/// acima, o objetivo fica Blocked com Prereq::TrainSkill (vira meta própria na Task 3/4).
pub const TRAINING_BOUND_SECONDS: f64 = 12.0 * 3600.0;
/// Lutas por task de monstro (estimativa grosseira: as tasks reais variam; ver `task`).
pub const TASK_KILLS: f64 = 100.0;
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
// Ida e volta ao banco com depósito.
fn bank_trip() -> f64 { 2.0 * avg_move() + S.bank }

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Sem dados: nenhum personagem, alvo vazio ou desconhecido no catálogo.
    NoData,
}

/// Meta intermediária que destrava um objetivo bloqueado.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    Blocked { reason: BlockReason, prerequisite: Option<Prereq> },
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
    let cx = Cx { k, market, npc_items };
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
        b => b,
    }
}

fn blocked(reason: BlockReason, prerequisite: Option<Prereq>) -> Estimate {
    Estimate::Blocked { reason, prerequisite }
}

// ---- Miolo ----

// Bloqueio de UM personagem, com uma dica de custo para escolher o pré-requisito mais barato
// entre personagens (menor `hint` vence; empate → nome).
#[derive(Debug, Clone)]
struct Blk {
    reason: BlockReason,
    prereq: Option<Prereq>,
    hint: f64,
}

impl Blk {
    fn plain(reason: BlockReason) -> Blk { Blk { reason, prereq: None, hint: f64::INFINITY } }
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
        Some((_, b)) => blocked(b.reason, b.prereq),
        None => blocked(BlockReason::NoData, None),
    }
}

// Custo de lutar contra um monstro: segundos por kill e preparo único (ir até lá + trocar gear).
struct KillCost {
    per_kill: f64,
    setup: f64,
}

// Monstro "lutável" em princípio: efeitos modelados e algum tile conhecido.
fn placed_and_modeled(k: &Knowledge, mob: &Monster) -> bool {
    effects_modeled(mob) && !k.monster_tiles(&mob.code).is_empty()
}

// Pré-requisito de combate para `c` contra `mob`: nível já basta → falta gear; senão subir 1
// nível (incremental: re-avaliado a cada refresh). Dica = −nível (o mais forte primeiro).
fn monster_blk(c: &CharView, mob: &Monster) -> Blk {
    let prereq = if mob.level <= c.level {
        Prereq::GetGear { name: c.name.clone(), monster: mob.code.clone() }
    } else {
        Prereq::LevelCharacter { name: c.name.clone(), level: c.level + 1 }
    };
    Blk { reason: BlockReason::MonsterTooStrong, prereq: Some(prereq), hint: -(c.level as f64) }
}

// Drop válido de `item` num monstro: (kills por unidade = rate / quantidade média). Taxa ≤ 0
// ou quantidade média ≤ 0 → None (nunca divide por zero).
fn kills_per_unit(mob: &Monster, item: &str) -> Option<f64> {
    let d = mob.drops.iter().find(|d| d.code == item)?;
    let avg = (d.min_quantity.max(0) + d.max_quantity.max(0)) as f64 / 2.0;
    (d.rate > 0 && avg > 0.0).then(|| d.rate as f64 / avg)
}

// XP de combate aproximado por luta. Ajuste v1 sobre a captura real (xp × nível do personagem ≈
// constante por monstro): chicken(1) 24–30, yellow_slime(2) 43–48, green_slime(4) 95–105,
// sheep(5) 125–133, red_slime(7) 140–143 → xp ≈ (10 + 20 × nível_monstro) / nível_personagem.
// Subestima um pouco nos níveis 4–5 (conservador). Nível ≤ 0 tratado como 1.
fn fight_xp(monster_level: i32, char_level: i32) -> f64 {
    (10.0 + 20.0 * monster_level.max(1) as f64) / char_level.max(1) as f64
}

struct Cx<'a> {
    k: &'a Knowledge,
    market: Option<&'a Market>,
    npc_items: &'a [NpcItem],
}

impl Cx<'_> {
    // Luta de `c` contra `mob` com o MELHOR loadout possuído (best_loadout), aceita só com a mesma
    // régua do bot: vitória prevista com hp_final ≥ SAFE_FINAL_HP_FRAC do HP máximo E Monte Carlo
    // P(vitória) ≥ FIGHT_ACCEPT_PROB (fight_accepted). Segundos por kill:
    //   luta     = FIGHT_SECONDS_PER_TURN × 2 × golpes meus (ver a constante)
    //   descanso = (dano recebido / HP máximo) × descanso cheio (65 s)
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
        if !safe || !fight_accepted(&stats, mob) {
            return None;
        }
        let fight = FIGHT_SECONDS_PER_TURN * 2.0 * out.turns.max(1) as f64;
        let rest = (max_hp - out.hp_final as f64).max(0.0) / max_hp * S.rest;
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

    // Segundos de treino de `skill` até `level` para `c` (0 se já está lá): ações de best_training
    // × segundos de coleta (o treino de craft conta as coletas dos insumos como ações; 30 s para
    // tudo é conservador). Acima de TRAINING_BOUND_SECONDS, ou sem atividade que dê XP → Blk com
    // Prereq::TrainSkill. `pos` fixo (0,0): ela só escolhe o tile da atividade, nunca o custo.
    // PERF: best_training = O(receitas × resolvedor); por lacuna de skill, por personagem.
    fn train(&self, c: &CharView, skill: &str, level: i32) -> Result<f64, Blk> {
        if c.skills.level(skill) >= level {
            return Ok(0.0);
        }
        let prereq = Some(Prereq::TrainSkill { name: c.name.clone(), skill: skill.to_string(), level });
        let plan = best_training(self.k, &c.skills, &c.skill_xp, skill, level, &c.inventory, &c.bank, (0, 0));
        let secs = plan.map_or(f64::INFINITY, |p| p.actions_to_target * S.gather);
        if secs.is_finite() && secs < TRAINING_BOUND_SECONDS {
            Ok(secs)
        } else {
            // Treino sem limite (XP 0 no caminho): a dica ainda prefere a skill mais alta, depois
            // de qualquer treino finito (1e15 s ≫ qualquer treino real).
            let hint = if secs.is_finite() { secs } else { 1e15 - c.skills.level(skill) as f64 };
            Err(Blk { reason: BlockReason::SkillTooLow, prereq, hint })
        }
    }


    // ---- combat_kill ----
    // segundos = preparo + restantes × segundos por kill (kill_cost). Executores = todos que vencem.
    // Ninguém vence → MonsterTooStrong com o pré-requisito do personagem mais forte (monster_blk).
    fn kill(&self, chars: &[CharView], monster: &str, n: f64) -> Estimate {
        let Some(mob) = self.k.monster(monster) else { return blocked(BlockReason::NoData, None) };
        if !effects_modeled(mob) {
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
    // Só COLETA conta (drop/craft não progridem o objetivo). Recurso = o de menor custo por
    // unidade (best_drop_source: rate / quantidade média) dentro da skill. segundos = 1 move +
    // restantes × coletas por unidade × (30 s + ida ao banco / GATHERS_PER_BANK_TRIP).
    // Skill baixa: recurso de menor nível (lowest_level_source) + treino (train) se < 12 h.
    fn gather(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let Some(lowest) = self.k.lowest_level_source(item) else { return blocked(BlockReason::NoSource, None) };
        let per_gather = S.gather + bank_trip() / GATHERS_PER_BANK_TRIP;
        let results = chars.iter().map(|c| {
            let r = match self.k.best_drop_source(item, &c.skills) {
                Some((res, gpu)) => Ok(Plan { seconds: avg_move() + n * gpu * per_gather, trained: false,
                    kind: WorkKind::Gather { item: item.to_string(), resource: res.to_string() } }),
                None => self.train(c, &lowest.skill, lowest.level).map(|t| {
                    // Mesma conta do best_drop_source para o recurso de menor nível.
                    let gpu = lowest.drops.iter().find(|d| d.code == item).map_or(1.0, |d| {
                        d.rate.max(1) as f64 / ((d.min_quantity + d.max_quantity) as f64 / 2.0).max(1.0)
                    });
                    Plan { seconds: t + avg_move() + n * gpu * per_gather, trained: t > 0.0,
                        kind: WorkKind::Gather { item: item.to_string(), resource: lowest.code.clone() } }
                }),
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- crafting ----
    // Resolvedor (resolve, market None): a 1ª unidade com o estoque do personagem (inventário +
    // banco); as demais SEM estoque (o estoque cobre no máximo o começo; ignorá-lo depois mantém o
    // preço estável entre refreshes). segundos = 1 move + ações × 30 s (coleta; os crafts de 5 s
    // contados a 30 s — conservador) + treino das lacunas (needs_skills, cada uma via train).
    // Cadeia inresolvível pelo resolvedor (ex.: insumo que é drop de monstro) → obtenção
    // recursiva (acquire), que também cobre drops; sem fonte nenhuma → NoSource.
    fn craft(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        if self.k.item(item).is_none() {
            return blocked(BlockReason::NoData, None);
        }
        let Some(recipe) = self.k.recipe(item) else { return blocked(BlockReason::NoSource, None) };
        let per_craft = recipe.quantity.max(1);
        let kind = WorkKind::Craft { item: item.to_string() };
        let empty = Owned { inventory: &[], bank: &[] };
        let results = chars.iter().map(|c| {
            let owned = Owned { inventory: &c.inventory, bank: &c.bank };
            let first = resolve(self.k, &c.skills, &owned, item, 1, None);
            let unit = resolve(self.k, &c.skills, &empty, item, per_craft, None);
            let r = if first.effort.is_finite() && unit.effort.is_finite() {
                let actions = first.effort + (n - 1.0) * unit.effort / per_craft as f64;
                // As lacunas da resolução sem estoque contêm as da com estoque (superconjunto).
                let mut gaps = unit.needs_skills.clone();
                for g in first.needs_skills {
                    if !gaps.contains(&g) { gaps.push(g); }
                }
                gaps.sort();
                let training: Result<f64, Blk> = gaps.iter().map(|(s, l)| self.train(c, s, *l)).sum();
                training.map(|t| Plan { seconds: t + avg_move() + actions * S.gather, trained: t > 0.0, kind: kind.clone() })
            } else {
                self.acquire(c, item, n, 0).map(|(s, trained)| Plan { seconds: s, trained, kind: kind.clone() })
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- combat_level ----
    // Alvo = `total` (nível a atingir; o `remaining` só diz se ainda falta). Por personagem: o
    // monstro de maior XP por segundo que ele vence agora (empate → código); XP até o alvo =
    // (max_xp − xp) do nível atual + max_xp_at de cada nível seguinte; XP por luta no nível l =
    // fight_xp(m + (l − L), l) — supõe que ele troca de alvo mantendo a MESMA folga de nível
    // (m = nível do monstro de hoje, L = nível de hoje) e que os segundos por kill ficam os de hoje.
    // Grosseiro, mas monotônico e finito. Só o melhor executa: subir de nível não se divide.
    // PERF: kill_cost para cada monstro do catálogo, por personagem — o objetivo mais caro.
    fn combat_level(&self, chars: &[CharView], total: i32) -> Estimate {
        let target = total.min(MAX_LEVEL);
        let weakest = self.weakest_monster();
        let results = chars.iter().map(|c| {
            let r = if c.level >= target {
                Ok(Plan { seconds: 0.0, trained: false, kind: WorkKind::LevelUp })
            } else {
                let best = self.sorted_monsters().into_iter()
                    .filter_map(|m| self.kill_cost(c, m).map(|kc| (fight_xp(m.level, c.level) / kc.per_kill, m, kc)))
                    .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.code.cmp(&a.1.code)));
                match best {
                    Some((_, m, kc)) => {
                        let max_now = if c.max_xp > 0 { c.max_xp } else { max_xp_at(c.level) };
                        let mut kills = 0.0;
                        for l in c.level.max(1)..target {
                            let need = if l == c.level.max(1) { (max_now - c.xp).max(0) } else { max_xp_at(l) } as f64;
                            kills += need / fight_xp(m.level + (l - c.level.max(1)), l);
                        }
                        Ok(Plan { seconds: kc.setup + kills * kc.per_kill, trained: false, kind: WorkKind::LevelUp })
                    }
                    None => Err(match weakest {
                        Some(w) => monster_blk(c, w),
                        None => Blk::plain(BlockReason::NoSource),
                    }),
                }
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, true)
    }

    // Monstros lutáveis em princípio, ordenados por (nível, código).
    // PERF: Vec de referências (~60) por chamada; ordena O(n log n). Por objetivo.
    fn sorted_monsters(&self) -> Vec<&Monster> {
        let mut v: Vec<&Monster> = self.k.monsters().filter(|m| placed_and_modeled(self.k, m)).collect();
        v.sort_by(|a, b| a.level.cmp(&b.level).then_with(|| a.code.cmp(&b.code)));
        v
    }

    fn weakest_monster(&self) -> Option<&Monster> {
        self.sorted_monsters().into_iter().next()
    }

    // ---- task ----
    // Grosseiro (documentado): uma task de monstro ≈ TASK_KILLS lutas no monstro mais fraco que o
    // personagem vence ("chicken-like") + ir e voltar do Tasks Master (2 moves) + aceitar e
    // entregar (2 × 3 s). segundos = restantes × isso. As tasks reais sorteiam monstros do nível
    // do personagem e com quantidades variáveis; o erro fica para a calibração da Task 5.
    // Obs.: tasks_coins_fan (task, total 1000) provavelmente conta MOEDAS; aqui conta tasks.
    fn task_seconds(&self, c: &CharView) -> Result<f64, Blk> {
        let monsters = self.sorted_monsters();
        let Some(weakest) = monsters.first() else { return Err(Blk::plain(BlockReason::NoSource)) };
        // Para no 1º vencível (níveis baixos primeiro): normalmente 1 só kill_cost.
        monsters.iter().find_map(|m| self.kill_cost(c, m))
            .map(|kc| TASK_KILLS * kc.per_kill + 2.0 * avg_move() + 2.0 * S.task)
            .ok_or_else(|| monster_blk(c, weakest))
    }

    fn tasks(&self, chars: &[CharView], n: f64) -> Estimate {
        let results = chars.iter()
            .map(|c| (c.name.as_str(), self.task_seconds(c).map(|s| Plan { seconds: n * s, trained: false, kind: WorkKind::Tasks })))
            .collect();
        combine(results, false)
    }

    // ---- npc_buy ----
    // Oferta = NPC com buy_price > 0 e tile conhecido, mais barata (empate → NPC). Custo total =
    // preço × restantes na moeda do NPC:
    // - "gold": o personagem precisa ter o ouro (ouro do banco não conta no v1) → senão NotAfford;
    // - "tasks_coin": moedas possuídas; as que faltam vêm de tasks (TASK_COINS_PER_TASK cada);
    // - outra moeda (item, ex.: cowhide): possuídas + obtenção recursiva (acquire) do que falta;
    //   moeda inobtenível → NotAfford (com o pré-requisito da obtenção, se houver).
    // segundos = obter a moeda + 1 move + ⌈restantes / NPC_TRADE_BATCH⌉ compras.
    fn npc_buy(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let offer = self.npc_items.iter()
            .filter(|o| o.code == item && o.buy_price.is_some_and(|p| p > 0) && self.k.npc_tiles().contains_key(&o.npc))
            .min_by(|a, b| a.buy_price.cmp(&b.buy_price).then_with(|| a.npc.cmp(&b.npc)));
        let Some(offer) = offer else { return blocked(BlockReason::NoSource, None) };
        let cost = offer.buy_price.unwrap_or(0) as f64 * n;
        let trade = avg_move() + (n / NPC_TRADE_BATCH).ceil() * S.trade;
        let kind = WorkKind::NpcBuy { item: item.to_string(), npc: offer.npc.clone() };
        let not_afford = |b: Blk| Blk { reason: BlockReason::NotAfford, ..b };
        let results = chars.iter().map(|c| {
            let r = match offer.currency.as_str() {
                "gold" if c.gold as f64 >= cost => Ok(0.0),
                "gold" => Err(Blk { reason: BlockReason::NotAfford, prereq: None, hint: -(c.gold as f64) }),
                "tasks_coin" => {
                    let missing = (cost - c.owned("tasks_coin")).max(0.0);
                    if missing == 0.0 { Ok(0.0) } else {
                        self.task_seconds(c).map(|s| (missing / TASK_COINS_PER_TASK).ceil() * s).map_err(not_afford)
                    }
                }
                cur => self.acquire(c, cur, (cost - c.owned(cur)).max(0.0), 0).map(|(s, _)| s).map_err(not_afford),
            };
            (c.name.as_str(), r.map(|s| Plan { seconds: s + trade, trained: false, kind: kind.clone() }))
        }).collect();
        combine(results, false)
    }

    // ---- npc_sell ----
    // Oferta = NPC com sell_price > 0 e tile conhecido, que paga mais (empate → NPC). segundos =
    // obter o que falta do item (restantes − possuídas, via acquire) + 1 move + vendas em lote.
    fn npc_sell(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        let offer = self.npc_items.iter()
            .filter(|o| o.code == item && o.sell_price.is_some_and(|p| p > 0) && self.k.npc_tiles().contains_key(&o.npc))
            .min_by(|a, b| b.sell_price.cmp(&a.sell_price).then_with(|| a.npc.cmp(&b.npc)));
        let Some(offer) = offer else { return blocked(BlockReason::NoSource, None) };
        let trade = avg_move() + (n / NPC_TRADE_BATCH).ceil() * S.trade;
        let kind = WorkKind::NpcSell { item: item.to_string(), npc: offer.npc.clone() };
        let results = chars.iter().map(|c| {
            let r = self.acquire(c, item, (n - c.owned(item)).max(0.0), 0)
                .map(|(s, trained)| Plan { seconds: s + trade, trained, kind: kind.clone() });
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- use ----
    // Ciclo: obter o consumível (possuídos primeiro; o resto via acquire: coleta, drop, craft ou
    // compra) + 1 ação de `use` por unidade (3 s; a ação aceita quantidade, mas o cooldown por
    // unidade não foi medido — conservador).
    fn use_item(&self, chars: &[CharView], item: &str, n: f64) -> Estimate {
        if self.k.item(item).is_none() {
            return blocked(BlockReason::NoData, None);
        }
        let kind = WorkKind::Use { item: item.to_string() };
        let results = chars.iter().map(|c| {
            let r = self.acquire(c, item, (n - c.owned(item)).max(0.0), 0)
                .map(|(s, trained)| Plan { seconds: s + n * S.use_item, trained, kind: kind.clone() });
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- recycling ----
    // Ciclo por unidade: fabricar 1 item reciclável (RECYCLE_SKILLS) + reciclá-lo. A receita é a
    // de MENOR esforço do resolvedor (sem estoque, sem lacuna de skill; empate → código) que o
    // personagem já fabrica. segundos = 1 move + restantes × (ações × 30 s + 3 s de reciclagem).
    // Os insumos devolvidos pela reciclagem são ignorados (conservador).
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
                        .then(|| (res.effort / r.quantity as f64, it.code.as_str()))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            let r = match best {
                Some((actions, code)) => Ok(Plan { seconds: avg_move() + n * (actions * S.gather + S.recycle),
                    trained: false, kind: WorkKind::Recycle { item: code.to_string() } }),
                None => Err(Blk::plain(BlockReason::NoSource)),
            };
            (c.name.as_str(), r)
        }).collect();
        combine(results, false)
    }

    // ---- obtenção recursiva de itens ----
    // Segundos para `c` ter `qty` unidades de `item` (sem contar o estoque — quem chama desconta),
    // e se o caminho inclui treino. Fontes, a mais barata vence:
    //   1. coleta (best_drop_source; skill baixa → recurso de menor nível + treino < 12 h);
    //   2. drop de monstro vencível (kills = qty × rate / quantidade média);
    //   3. receita: treino da skill + insumos (recursivo, até ACQUIRE_MAX_DEPTH) + crafts × 5 s;
    //   4. só se nada acima serve: compra no mercado (buy_offer) com o ouro do personagem.
    // Sem fonte → o bloqueio mais barato encontrado (ou NoSource).
    // PERF: recursão limitada; cada nível varre recursos e monstros (~dezenas). Por objetivo.
    fn acquire(&self, c: &CharView, item: &str, qty: f64, depth: usize) -> Result<(f64, bool), Blk> {
        if qty <= 0.0 {
            return Ok((0.0, false));
        }
        if depth > ACQUIRE_MAX_DEPTH {
            return Err(Blk::plain(BlockReason::NoSource));
        }
        let mut best: Option<(f64, bool)> = None;
        let mut errs: Vec<Blk> = Vec::new();
        let mut consider = |r: Result<(f64, bool), Blk>, best: &mut Option<(f64, bool)>| match r {
            Ok(v) if v.0.is_finite() => {
                if best.is_none_or(|b| v.0 < b.0) { *best = Some(v); }
            }
            Ok(_) => errs.push(Blk::plain(BlockReason::NoSource)),
            Err(b) => errs.push(b),
        };
        let per_gather = S.gather + bank_trip() / GATHERS_PER_BANK_TRIP;
        // 1. coleta
        if let Some((_, gpu)) = self.k.best_drop_source(item, &c.skills) {
            consider(Ok((avg_move() + qty * gpu * per_gather, false)), &mut best);
        } else if let Some(r) = self.k.lowest_level_source(item) {
            let gpu = r.drops.iter().find(|d| d.code == item).map_or(1.0, |d| {
                d.rate.max(1) as f64 / ((d.min_quantity + d.max_quantity) as f64 / 2.0).max(1.0)
            });
            consider(self.train(c, &r.skill, r.level).map(|t| (t + avg_move() + qty * gpu * per_gather, t > 0.0)), &mut best);
        }
        // 2. drop de monstro
        for (m, kpu) in self.drop_sources(item) {
            let r = self.kill_cost(c, m).map(|kc| (kc.setup + qty * kpu * kc.per_kill, false)).ok_or_else(|| monster_blk(c, m));
            consider(r, &mut best);
        }
        // 3. receita
        if let Some(r) = self.k.recipe(item).filter(|r| r.quantity > 0 && !self.k.workshop_tiles(&r.skill).is_empty()) {
            let crafts = (qty / r.quantity as f64).ceil();
            let mut total = self.train(c, &r.skill, r.level).map(|t| (t + avg_move() + crafts * S.craft, t > 0.0));
            for ing in &r.items {
                total = total.and_then(|(s, tr)| {
                    self.acquire(c, &ing.code, crafts * ing.quantity.max(0) as f64, depth + 1).map(|(s2, tr2)| (s + s2, tr || tr2))
                });
            }
            consider(total, &mut best);
        }
        // 4. compra (último recurso)
        if best.is_none()
            && let Some(m) = self.market
            && let Some(o) = m.buy_offer(item, qty.min(i32::MAX as f64) as i32)
        {
            let r = if c.gold as f64 >= o.unit_price as f64 * qty {
                Ok((avg_move() + S.trade, false))
            } else {
                Err(Blk { reason: BlockReason::NotAfford, prereq: None, hint: f64::INFINITY })
            };
            consider(r, &mut best);
        }
        match best {
            Some(v) => Ok(v),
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
            slimy,
            zero,
            mob("event_mob", 1, 10, 0, 0, 0, vec![drop("event_item", 1)]), // sem tile no mapa
        ];
        let resources = vec![
            res("copper_rocks", "mining", 1, "copper_ore"),
            res("iron_rocks", "mining", 10, "iron_ore"),
            res("gold_rocks", "mining", 20, "gold_ore"),
        ];
        let items = vec![
            raw("copper_ore"), raw("iron_ore"), raw("gold_ore"), raw("raw_chicken"), raw("feather"),
            raw("golden_egg"), raw("unobtainium"), raw("cowhide"), raw("blue_slimeball"), raw("dragon_bone"),
            raw("hard_leather"),
            craft("copper_bar", "resource", "mining", 1, &[("copper_ore", 10)]),
            craft("iron_bar", "resource", "mining", 10, &[("iron_ore", 10)]),
            craft("copper_dagger", "weapon", "weaponcrafting", 1, &[("copper_bar", 6)]),
            craft("cooked_chicken", "consumable", "cooking", 1, &[("raw_chicken", 1)]),
            craft("mystery_bar", "resource", "mining", 1, &[("unobtainium", 3)]),
            {
                let mut b = gear("water_bow", "weapon", &[("attack_water", 16), ("critical_strike", 35)]);
                b.level = 5;
                b
            },
            gear("copper_helmet", "helmet", &[("hp", 20), ("dmg", 3)]),
        ];
        let maps = vec![
            tile(0, 1, "monster", "chicken"), tile(2, 2, "monster", "blue_slime"), tile(9, 9, "monster", "dragon"),
            tile(3, 3, "monster", "slimy"), tile(5, 5, "monster", "zero_mob"),
            tile(2, 0, "resource", "copper_rocks"), tile(1, 7, "resource", "iron_rocks"), tile(8, 8, "resource", "gold_rocks"),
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
            Estimate::Blocked { reason, prerequisite } => (*reason, prerequisite.clone()),
            other => panic!("esperava Blocked, veio {other:?}"),
        }
    }

    // ---- combate ----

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
        assert!((100.0 * 30.0..100.0 * 30.0 * 1.2).contains(&s), "s = {s}");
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
        assert_eq!(p, Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 20 }));
        // Treino sem limite para todos: o pré-requisito vai para quem tem a skill mais alta
        // (não para o primeiro nome).
        let mut miner = plain("Zeca", 1);
        miner.mining_level = 8;
        let chars = [view(&k, &plain("Ana", 1)), view(&k, &miner)];
        let (_, p) = blocked(&est(&k, &chars, &obj("gathering", Some("gold_ore"), 10), 10));
        assert_eq!(p, Some(Prereq::TrainSkill { name: "Zeca".into(), skill: "mining".into(), level: 20 }));
        // Item sem recurso algum.
        assert_eq!(blocked(&est(&k, &[view(&k, &plain("Ana", 1))], &obj("gathering", Some("feather"), 10), 10)).0,
            BlockReason::NoSource);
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
        assert!((5.0 * 11.0 * 30.0..5.0 * 11.0 * 30.0 + 120.0).contains(&s), "s = {s}");
    }

    #[test]
    fn craft_adds_training_from_needs_skills_and_unresolvable_blocks() {
        let k = world();
        let a = [view(&k, &plain("Ana", 1))];
        let (plain_s, _, _) = work(&est(&k, &a, &obj("crafting", Some("copper_bar"), 1), 1));
        let (iron_s, _, _) = work(&est(&k, &a, &obj("crafting", Some("iron_bar"), 1), 1));
        assert!(iron_s > plain_s + 3600.0, "treino de mining 10 somado: {iron_s}");
        assert_eq!(blocked(&est(&k, &a, &obj("crafting", Some("mystery_bar"), 1), 1)).0, BlockReason::NoSource);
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
    fn task_estimate_is_rough_kills_per_task() {
        let k = world();
        let chars = [view(&k, &vang("Vang"))];
        let (one, ex, kind) = work(&est(&k, &chars, &obj("task", None, 100), 1));
        let (two, _, _) = work(&est(&k, &chars, &obj("task", None, 100), 2));
        assert_eq!(kind, WorkKind::Tasks);
        assert_eq!(ex, vec!["Vang".to_string()]);
        assert!((two - 2.0 * one).abs() < 1e-6);
        let (kill, _, _) = work(&est(&k, &chars, &obj("combat_kill", Some("chicken"), 100), 100));
        assert!(one >= kill, "uma task ≥ 100 kills de chicken");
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
        // copper_dagger = 6 barras × 11 + 1 craft = 67 ações por unidade.
        assert!(r >= 10.0 * 67.0 * 30.0, "r = {r}");
        assert_eq!(blocked(&est(&k, &chars, &obj("use", Some("unobtainium"), 1), 1)).0, BlockReason::NoSource);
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
