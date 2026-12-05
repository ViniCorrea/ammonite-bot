// Ranking e distribuição de metas de conquista (slice 6, Task 3). Puro: sem I/O.
//
// `rank` transforma as estimativas da Task 2 (segundos por objetivo) em PONTOS POR HORA de trabalho
// RESTANTE por conquista; `assign` dá a cada personagem a melhor meta que ele pode executar, sem
// amontoar todo mundo no mesmo lugar e sem trocar de meta a toda hora (histerese).
//
// Fórmulas (v1):
// - restantes de um objetivo = total − progresso da conta (progresso ausente = 0). Conquista com
//   `completed_at` ou sem nenhum objetivo restante sai do ranking; objetivo terminado não é estimado.
// - S(a) = Σ segundos dos objetivos Work restantes de `a` (multiobjetivo = soma).
// - Objetivo bloqueado com pré-requisito de preço finito p: S += p 1x por pré-requisito DISTINTO
//   + o trabalho travado (que o v1 não mede enquanto travado): o PISO do modelo de custo
//   (Estimate::Blocked.locked_seconds = restantes × ações mínimas por unidade; ver
//   cost::locked_floor — review final, I2). Sem piso (só estimativas montadas à mão), o palpite
//   antigo: p × (UNBLOCK_WORK_FACTOR − 1) × min(1, restantes / LOCKED_TYPICAL_UNITS).
// - Se ALGUM objetivo bloqueado não tem preço, a conquista é "bloqueada de vez": segundos = ∞,
//   pontos/hora = 0, vai para o fim. Mas `priced_points_per_hour` (pontos/hora sobre a parte com
//   preço MAIS TRAINING_BOUND_SECONDS por objetivo sem preço) é guardado e `assign` dela só
//   oferece, a HARD_PARTIAL_FACTOR (0,5×), o que serve para tudo: nivelar e treinar skill. Coletar,
//   comprar, lutar ou buscar gear para metade de uma conquista que não se conclui não dá ponto e
//   gasta material que faz falta (decisão do operador, 2026-12-05).
// - Crédito de trabalho compartilhado (o mesmo (tipo, alvo) em várias conquistas conta 1x: a
//   moagem avança todas): valor(a) = P(a) + Σ_{b ≠ a} P(b) × min(1, coberto(a→b) / S(b)), onde, para
//   cada objetivo Work `o` de `a` com chave k e cada objetivo Work `o'` de `b` com a mesma chave,
//   coberto += seg(o') × min(r(o), r(o')) / r(o') — a fração do trabalho de `b` que já sai de
//   graça ao terminar `o`. Só entre conquistas não bloqueadas de vez.
// - pontos/hora(a) = valor(a) × 3600 / max(S(a), MIN_SECONDS).
// - Ordem: pontos/hora decrescente (empate → código); bloqueadas de vez no fim, por código.
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::planner::cost::{BlockReason, Estimate, Prereq, WorkKind, TRAINING_BOUND_SECONDS};
use crate::world::models::{AccountAchievement, AccountObjective, Achievement};

/// Máximo de personagens no mesmo spawn (monstro ou recurso) / mesma moagem compartilhável
/// (kills/coleta/craft somam na conta). Mais que isso disputa o spawn e deixa outras conquistas paradas.
pub const MAX_SHARERS: usize = 3;
/// Uma meta nova só substitui a atual se for ≥ 20% melhor (evita thrash e viagem perdida).
pub const SWITCH_FACTOR: f64 = 1.2;
/// Piso de segundos: trabalho estimado em 0 s não vira pontos/hora infinitos.
pub const MIN_SECONDS: f64 = 1.0;
/// Teto de segundos por estimativa (~317 anos): f64::MAX somado não vira ∞.
pub const MAX_SECONDS: f64 = 1e10;
/// Pré-requisito por objetivo bloqueado: 1× o próprio + até (FACTOR − 1)× de palpite do trabalho travado.
pub const UNBLOCK_WORK_FACTOR: f64 = 2.0;
/// Restantes a partir dos quais o palpite do trabalho travado é cheio (ver o cabeçalho).
pub const LOCKED_TYPICAL_UNITS: f64 = 100.0;
/// Peso das partes com preço de uma conquista bloqueada de vez.
pub const HARD_PARTIAL_FACTOR: f64 = 0.5;

/// Um objetivo ainda não terminado de uma conquista ranqueada.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedObjective {
    /// Índice em `Achievement.objectives`.
    pub index: usize,
    pub estimate: Estimate,
    pub remaining: i32,
    pub total: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ranked {
    pub code: String,
    pub points: i32,
    /// Pontos próprios + crédito das outras conquistas que a mesma moagem avança.
    pub value: f64,
    /// Segundos restantes (soma dos objetivos + destravamento); ∞ se bloqueada de vez.
    pub seconds: f64,
    pub points_per_hour: f64,
    /// Pontos/hora sobre a parte com preço (= points_per_hour se não bloqueada de vez; 0 se nada tem preço).
    pub priced_points_per_hour: f64,
    pub objectives: Vec<RankedObjective>,
    /// Motivo do 1º objetivo bloqueado (por índice). Some com pontos/hora > 0 = candidata a
    /// destravar; Some com segundos ∞ = bloqueada de vez.
    pub blocked: Option<BlockReason>,
}

impl Ranked {
    /// Algum objetivo bloqueado sem pré-requisito com preço.
    pub fn hard_blocked(&self) -> bool { !self.seconds.is_finite() }
}

// Estimativa saneada: Work com segundos inválidos vira NoData; o resto é limitado a [0, MAX].
fn sanitize(e: Estimate) -> Estimate {
    match e {
        Estimate::Work { seconds, .. } if seconds.is_nan() || seconds == f64::INFINITY => {
            Estimate::Blocked { reason: BlockReason::NoData, prerequisite: None, prerequisite_seconds: None, locked_seconds: None }
        }
        Estimate::Work { seconds, executors, kind } => {
            Estimate::Work { seconds: seconds.clamp(0.0, MAX_SECONDS), executors, kind }
        }
        Estimate::Blocked { reason, prerequisite, prerequisite_seconds, locked_seconds } => Estimate::Blocked {
            reason,
            prerequisite,
            prerequisite_seconds: prerequisite_seconds.filter(|s| s.is_finite()).map(|s| s.clamp(0.0, MAX_SECONDS)),
            locked_seconds: locked_seconds.filter(|s| s.is_finite()).map(|s| s.clamp(0.0, MAX_SECONDS)),
        },
    }
}

// Palpite do trabalho de um objetivo travado atrás de um pré-requisito de `p` segundos (fallback
// para estimativas sem piso — só as montadas à mão; o modelo de custo sempre manda o piso).
fn locked_guess(p: f64, remaining: i32) -> f64 {
    p * (UNBLOCK_WORK_FACTOR - 1.0) * (remaining.max(0) as f64 / LOCKED_TYPICAL_UNITS).min(1.0)
}

// Trabalho travado de um objetivo bloqueado: o PISO do modelo de custo (cost::locked_floor —
// restantes × ações mínimas por unidade) quando veio; senão o palpite proporcional ao preço.
fn locked_work(e: &Estimate, p: f64, remaining: i32) -> f64 {
    match e {
        Estimate::Blocked { locked_seconds: Some(l), .. } => *l,
        _ => locked_guess(p, remaining),
    }
}

/// Ranqueia as conquistas não concluídas. `estimate(conquista, índice do objetivo, restantes)` só é
/// chamado para objetivos com restantes > 0 (a Task 4 passa um fecho sobre estimate_objective).
// PERF: o crédito compartilhado é O(conquistas² × objetivos²) no pior caso (~91² × poucos) com
// comparação de String; um índice (tipo, alvo) → lista evitaria, mas são ~10⁴ comparações por
// refresh a cada 50 ticks — irrelevante frente ao cooldown.
pub fn rank(
    achievements: &[Achievement], progress: &[AccountAchievement],
    mut estimate: impl FnMut(&Achievement, usize, i32) -> Estimate,
) -> Vec<Ranked> {
    // PERF: HashMap de &str emprestado (sem clonar códigos).
    let by_code: HashMap<&str, &AccountAchievement> = progress.iter().map(|p| (p.code.as_str(), p)).collect();
    let mut out: Vec<Ranked> = Vec::new();
    // Chaves (tipo, alvo) dos objetivos de cada entrada de `out`, na mesma ordem.
    let mut keys: Vec<Vec<(&str, Option<&str>)>> = Vec::new();
    let mut priced: Vec<f64> = Vec::new(); // segundos da parte com preço
    for a in achievements {
        let p = by_code.get(a.code.as_str());
        if p.is_some_and(|p| p.completed_at.is_some()) {
            continue;
        }
        let mut objectives = Vec::new();
        let mut obj_keys = Vec::new();
        for (i, o) in a.objectives.iter().enumerate() {
            let done = p.map_or(0, |p| progress_of(p, i, &o.type_, o.target.as_deref()));
            let remaining = o.total.saturating_sub(done.max(0));
            if remaining <= 0 {
                continue;
            }
            let estimate = sanitize(estimate(a, i, remaining));
            objectives.push(RankedObjective { index: i, estimate, remaining, total: o.total });
            obj_keys.push((o.type_.as_str(), o.target.as_deref()));
        }
        if objectives.is_empty() {
            continue; // tudo cumprido; completed_at só ainda não chegou
        }
        let b = base_seconds(&objectives);
        let seconds = if b.hard { f64::INFINITY } else { b.priced };
        out.push(Ranked {
            code: a.code.clone(), points: a.points, value: a.points.max(0) as f64, seconds,
            points_per_hour: 0.0, priced_points_per_hour: 0.0, objectives, blocked: b.reason,
        });
        keys.push(obj_keys);
        // A parte sem preço entra no tempo como cara (o teto de treino por objetivo): sem isso os
        // pontos INTEIROS eram divididos só pelo pedaço fácil, e uma compra de 33 s de uma
        // conquista que não se conclui passava na frente de tudo.
        priced.push(if b.any_priced { b.priced + b.unpriced as f64 * TRAINING_BOUND_SECONDS } else { f64::INFINITY });
    }
    // Crédito compartilhado (fórmula no cabeçalho). Lê `out` imutável, escreve depois.
    let bonus: Vec<f64> = (0..out.len()).map(|ai| {
        let a = &out[ai];
        if a.hard_blocked() {
            return 0.0;
        }
        let mut sum = 0.0;
        for (bi, b) in out.iter().enumerate() {
            if bi == ai || b.hard_blocked() || b.seconds <= 0.0 || b.points <= 0 {
                continue;
            }
            let mut covered = 0.0;
            for (oa, ka) in a.objectives.iter().zip(&keys[ai]) {
                if !matches!(oa.estimate, Estimate::Work { .. }) {
                    continue;
                }
                for (ob, kb) in b.objectives.iter().zip(&keys[bi]) {
                    if let Estimate::Work { seconds: sb, .. } = ob.estimate
                        && ka == kb {
                        covered += sb * (oa.remaining.min(ob.remaining) as f64) / ob.remaining as f64;
                    }
                }
            }
            sum += b.points as f64 * (covered / b.seconds).min(1.0);
        }
        sum
    }).collect();
    for ((r, extra), ps) in out.iter_mut().zip(bonus).zip(priced) {
        r.value += extra;
        if ps.is_finite() {
            r.priced_points_per_hour = r.value * 3600.0 / ps.max(MIN_SECONDS);
        }
        if !r.hard_blocked() {
            r.points_per_hour = r.priced_points_per_hour;
        }
    }
    out.sort_by(|x, y| {
        x.hard_blocked().cmp(&y.hard_blocked())
            .then_with(|| y.points_per_hour.total_cmp(&x.points_per_hour))
            .then_with(|| x.code.cmp(&y.code))
    });
    out
}

// Progresso do objetivo `i`: o da mesma posição se (tipo, alvo) bate, senão o 1º que bate.
pub(crate) fn progress_of(p: &AccountAchievement, i: usize, type_: &str, target: Option<&str>) -> i32 {
    let same = |o: &&AccountObjective| o.type_ == type_ && o.target.as_deref() == target;
    p.objectives.get(i).filter(same).or_else(|| p.objectives.iter().find(same)).map_or(0, |o| o.progress)
}

struct Base {
    priced: f64,
    any_priced: bool,
    hard: bool,
    // Objetivos sem preço nenhum (os que tornam a conquista bloqueada de vez).
    unpriced: usize,
    reason: Option<BlockReason>,
}

fn base_seconds(objectives: &[RankedObjective]) -> Base {
    let mut sum = 0.0;
    // Pré-requisito → o maior preço pedido (o mesmo passo de treino pode ter alvos diferentes).
    let mut distinct: BTreeMap<&Prereq, f64> = BTreeMap::new();
    let (mut reason, mut hard, mut any_priced) = (None, false, false);
    let mut unpriced = 0;
    for o in objectives {
        match &o.estimate {
            Estimate::Work { seconds, .. } => { sum += seconds; any_priced = true; }
            Estimate::Blocked { reason: r, prerequisite, prerequisite_seconds, .. } => {
                reason.get_or_insert(*r);
                match (prerequisite, prerequisite_seconds) {
                    (Some(p), Some(s)) => {
                        any_priced = true;
                        sum += locked_work(&o.estimate, *s, o.remaining);
                        let paid = distinct.entry(p).or_insert(0.0);
                        if *s > *paid {
                            sum += s - *paid;
                            *paid = *s;
                        }
                    }
                    _ => {
                        hard = true;
                        unpriced += 1;
                    }
                }
            }
        }
    }
    Base { priced: sum.min(MAX_SECONDS * 4.0), any_priced, hard, unpriced, reason }
}

// ---- Distribuição ----

/// Meta de conquista de um personagem. `prerequisite` Some → o personagem trabalha no
/// pré-requisito (kind = Unblock); senão no objetivo `objective` com o trabalho `kind`.
#[derive(Debug, Clone, PartialEq)]
pub struct Goal {
    pub achievement: String,
    pub objective: usize,
    pub kind: WorkKind,
    pub prerequisite: Option<Prereq>,
    /// Pontos/hora da meta no último ranking (base da histerese).
    pub value: f64,
    /// Tick de conta em que a meta foi escolhida (mantido enquanto ela continua).
    pub since: u64,
}

/// Identidade de um pré-requisito para agrupar e para a histerese: dono + tipo (+ skill / monstro);
/// o nível exato fica de fora (ele sobe em degraus a cada refresh).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PrereqKey {
    Level(String),
    Train(String, String),
    Gear(String, String),
}

impl PrereqKey {
    pub fn of(p: &Prereq) -> PrereqKey {
        match p {
            Prereq::LevelCharacter { name, .. } => PrereqKey::Level(name.clone()),
            Prereq::TrainSkill { name, skill, .. } => PrereqKey::Train(name.clone(), skill.clone()),
            Prereq::GetGear { name, monster } => PrereqKey::Gear(name.clone(), monster.clone()),
        }
    }
    pub(crate) fn owner(&self) -> &str {
        match self { PrereqKey::Level(n) | PrereqKey::Train(n, _) | PrereqKey::Gear(n, _) => n }
    }
}

// Vaga disputada: spawn (monstro de kill/drop, recurso de coleta), outra moagem compartilhável
// (por tipo de trabalho), objetivo não compartilhável (conquista/objetivo) ou pré-requisito.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Slot {
    Spawn(String),
    Shared(WorkKind),
    Single(String, usize),
    Prereq(PrereqKey),
}

impl Slot {
    fn of(kind: &WorkKind, code: &str, objective: usize) -> Slot {
        match kind {
            WorkKind::Kill { monster } | WorkKind::Drop { monster, .. } => Slot::Spawn(format!("m:{monster}")),
            WorkKind::Gather { resource, .. } => Slot::Spawn(format!("r:{resource}")),
            // Somam na conta, qualquer personagem contribui.
            WorkKind::Craft { .. } | WorkKind::Tasks | WorkKind::Recycle { .. } => Slot::Shared(kind.clone()),
            // LevelUp (nível de UM personagem), compra/venda em NPC, uso de itens: 1 só.
            _ => Slot::Single(code.to_string(), objective),
        }
    }
    fn cap(&self) -> usize { if matches!(self, Slot::Spawn(_) | Slot::Shared(_)) { MAX_SHARERS } else { 1 } }
}

#[derive(Debug, Clone)]
struct Opt {
    code: String,
    objective: usize,
    kind: WorkKind,
    prerequisite: Option<Prereq>,
    value: f64,
    slot: Slot,
}

impl Opt {
    // Mesma meta: trabalho → mesma (conquista, objetivo); pré-requisito → mesmo PrereqKey. O kind
    // (monstro do drop, recurso da coleta) e o nível exato podem mudar sem contar como troca.
    fn same_goal(&self, g: &Goal) -> bool {
        match (&self.prerequisite, &g.prerequisite) {
            (None, None) => self.code == g.achievement && self.objective == g.objective,
            (Some(a), Some(b)) => PrereqKey::of(a) == PrereqKey::of(b),
            _ => false,
        }
    }
    fn goal(&self, since: u64) -> Goal {
        Goal { achievement: self.code.clone(), objective: self.objective, kind: self.kind.clone(),
            prerequisite: self.prerequisite.clone(), value: self.value, since }
    }
}

// Peso de uma conquista para a distribuição: 1, ou HARD_PARTIAL_FACTOR se bloqueada de vez.
fn weight(r: &Ranked) -> f64 { if r.hard_blocked() { HARD_PARTIAL_FACTOR } else { 1.0 } }

// Um objetivo travado atrás de um pré-requisito, como membro do grupo do PrereqKey.
struct Member<'a> {
    code: &'a str,
    objective: usize,
    prereq: &'a Prereq,
    seconds: f64,
    guess: f64,
    points: f64,
}

// Opções de pré-requisito agrupadas por PrereqKey. Uma conquista entra 1x por grupo (o objetivo com o
// pré-requisito mais caro; palpites somados). Valor de um subconjunto C do grupo:
//   valor(C) = Σ_C pontos × 3600 / (max_C preço + Σ_C palpites)
// (subir ao maior nível pedido paga os menores). Para cada limiar de preço L (os preços distintos),
// os membros com preço ≤ L entram em ordem de pontos/palpite decrescente (empate → código) e cada
// prefixo é avaliado; fica o melhor (empate → o primeiro achado). Com preço fixo, o prefixo por razão
// é o subconjunto ótimo (argumento da mochila fracionária); assim um membro caríssimo (nível 40) ou
// de palpite grande e poucos pontos não dilui o destravamento barato. A meta aponta para o membro
// mais caro do subconjunto (prerequisite = o alvo mais alto necessário).
// PERF: O(membros² log membros) por grupo; ≤ ~20 membros, ≤ 5 personagens × poucos tipos.
fn prereq_options(ranked: &[Ranked]) -> Vec<(PrereqKey, Opt)> {
    let mut groups: BTreeMap<PrereqKey, Vec<Member>> = BTreeMap::new();
    for r in ranked {
        let mut mine: BTreeMap<PrereqKey, Member> = BTreeMap::new();
        for o in &r.objectives {
            let Estimate::Blocked { prerequisite: Some(p), prerequisite_seconds: Some(s), .. } = &o.estimate else { continue };
            // Gear contra um monstro é coleta para esta conquista; nível e skill servem para tudo.
            if r.hard_blocked() && matches!(p, Prereq::GetGear { .. }) {
                continue;
            }
            let guess = locked_work(&o.estimate, *s, o.remaining);
            let m = mine.entry(PrereqKey::of(p)).or_insert(Member {
                code: &r.code, objective: o.index, prereq: p, seconds: *s, guess: 0.0,
                points: r.points.max(0) as f64 * weight(r),
            });
            m.guess += guess;
            if *s > m.seconds {
                (m.seconds, m.prereq, m.objective) = (*s, p, o.index);
            }
        }
        for (k, m) in mine {
            groups.entry(k).or_default().push(m);
        }
    }
    let mut out = Vec::new();
    for (key, ms) in groups {
        let mut limits: Vec<f64> = ms.iter().map(|m| m.seconds).collect();
        limits.sort_by(f64::total_cmp);
        limits.dedup();
        // Razão pontos/palpite (palpite 0 → ∞: entra primeiro).
        let ratio = |m: &Member| if m.guess > 0.0 { m.points / m.guess } else { f64::INFINITY };
        let mut best: Option<(f64, usize)> = None; // (valor, índice do membro mais caro)
        for lim in limits {
            let mut el: Vec<usize> = (0..ms.len()).filter(|&i| ms[i].seconds <= lim).collect();
            el.sort_by(|&a, &b| ratio(&ms[b]).total_cmp(&ratio(&ms[a])).then_with(|| ms[a].code.cmp(ms[b].code)));
            let (mut pts, mut guess, mut top): (f64, f64, Option<usize>) = (0.0, 0.0, None);
            for i in el {
                pts += ms[i].points;
                guess += ms[i].guess;
                // Mais caro; empate de preço → o alvo mais alto (Ord do Prereq: mesmo dono/tipo, compara o nível).
                if top.is_none_or(|t| ms[i].seconds.total_cmp(&ms[t].seconds).then_with(|| ms[i].prereq.cmp(ms[t].prereq)).is_gt()) {
                    top = Some(i);
                }
                let t = top.expect("acabou de ser definido");
                let v = pts * 3600.0 / (ms[t].seconds + guess).max(MIN_SECONDS);
                if best.is_none_or(|(bv, _)| v > bv) {
                    best = Some((v, t));
                }
            }
        }
        let Some((value, i)) = best else { continue };
        if value <= 0.0 {
            continue;
        }
        let m = &ms[i];
        out.push((key.clone(), Opt { code: m.code.to_string(), objective: m.objective, kind: WorkKind::Unblock,
            prerequisite: Some(m.prereq.clone()), value, slot: Slot::Prereq(key) }));
    }
    out
}

// Opções de UM personagem, da melhor para a pior (valor desc, código, objetivo).
fn options_for(ranked: &[Ranked], prereqs: &[(PrereqKey, Opt)], who: &str) -> Vec<Opt> {
    let mut v = Vec::new();
    for r in ranked {
        let value = if r.hard_blocked() { r.priced_points_per_hour * HARD_PARTIAL_FACTOR } else { r.points_per_hour };
        if value <= 0.0 {
            continue;
        }
        for o in &r.objectives {
            if let Estimate::Work { executors, kind, .. } = &o.estimate
                && *kind != WorkKind::Done && executors.iter().any(|e| e == who)
                // Bloqueada de vez: trabalho direto só se ele próprio for nivelar.
                && (!r.hard_blocked() || *kind == WorkKind::LevelUp) {
                v.push(Opt { code: r.code.clone(), objective: o.index, kind: kind.clone(), prerequisite: None,
                    value, slot: Slot::of(kind, &r.code, o.index) });
            }
        }
    }
    v.extend(prereqs.iter().filter(|(k, _)| k.owner() == who).map(|(_, o)| o.clone()));
    v.sort_by(|x, y| y.value.total_cmp(&x.value).then_with(|| x.code.cmp(&y.code)).then(x.objective.cmp(&y.objective)));
    v
}

/// Por que a meta de um personagem foi escolhida.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Nenhuma opção vale estritamente mais (empate conta como a melhor). "Melhor" é entre as
    /// opções disponíveis para este personagem: metas puladas ficam de fora.
    Best,
    /// Manteve a meta atual: a alternativa livre que vale mais não chegou a SWITCH_FACTOR × ela.
    Kept,
    /// Trocou a meta atual (ainda válida) por uma que vale ≥ SWITCH_FACTOR × ela.
    Switched,
    /// Todas as opções que valem estritamente mais estavam com a vaga cheia.
    SlotsTaken,
    /// Fixado manualmente pelo operador.
    Pinned,
}

/// A explicação da meta de um personagem (só informa; não influencia a distribuição).
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub value: f64,
    /// Melhor opção de OUTRA conquista deste personagem (livre ou não). Em Kept: a melhor LIVRE de
    /// outra conquista que vale mais e a histerese recusou (None se só havia da própria conquista).
    pub runner_up: Option<(String, f64)>,
    pub decision: Decision,
    pub sharers: usize,                   // personagens na mesma vaga, contando este
}

// Resolve a opção fixada de `who` diretamente a partir de `ranked` (fallback quando o chamador
// não passou avaliação individual em `pin_overrides`).
fn resolve_pin_opt(
    ranked: &[Ranked],
    who: &str,
    achievement: &str,
    objective: usize,
    pin_overrides: &HashMap<String, Goal>,
) -> Option<Opt> {
    if let Some(g) = pin_overrides.get(who)
        && g.achievement == achievement
        && g.objective == objective
    {
        let slot = match &g.prerequisite {
            Some(p) => Slot::Prereq(PrereqKey::of(p)),
            None => Slot::of(&g.kind, &g.achievement, g.objective),
        };
        return Some(Opt {
            code: g.achievement.clone(),
            objective: g.objective,
            kind: g.kind.clone(),
            prerequisite: g.prerequisite.clone(),
            value: g.value,
            slot,
        });
    }
    let r = ranked.iter().find(|r| r.code == achievement)?;
    let o = r.objectives.iter().find(|o| o.index == objective)?;
    let value = if r.hard_blocked() {
        r.priced_points_per_hour * HARD_PARTIAL_FACTOR
    } else {
        r.points_per_hour
    };
    match &o.estimate {
        Estimate::Work { executors, kind, .. }
            if *kind != WorkKind::Done && executors.iter().any(|e| e == who) =>
        {
            Some(Opt {
                code: r.code.clone(),
                objective: o.index,
                kind: kind.clone(),
                prerequisite: None,
                value,
                slot: Slot::of(kind, &r.code, o.index),
            })
        }
        Estimate::Blocked { prerequisite: Some(p), prerequisite_seconds: Some(_), .. }
            if PrereqKey::of(p).owner() == who =>
        {
            Some(Opt {
                code: r.code.clone(),
                objective: o.index,
                kind: WorkKind::Unblock,
                prerequisite: Some(p.clone()),
                value,
                slot: Slot::Prereq(PrereqKey::of(p)),
            })
        }
        _ => None,
    }
}

/// Distribui metas (guloso com histerese, sem pins nem pausas). Personagens em ordem de NOME
/// (não da entrada), então o resultado não depende da ordem nem da posição deles. Passos:
/// 1. Cada meta atual ainda VÁLIDA (mesma conquista/objetivo entre as opções do personagem, ou mesmo
///    PrereqKey) reserva a sua vaga, se couber.
/// 2. Cada personagem pega a melhor opção com vaga livre (a própria vaga conta como livre). Com meta
///    atual, só troca se a nova valer ≥ SWITCH_FACTOR × a atual (valor do ranking NOVO); ao manter,
///    `since` fica e kind/prerequisite/value vêm do ranking novo. Sem opção → sem meta (L1 normal).
pub fn assign<S: AsRef<str>>(ranked: &[Ranked], chars: &[S], current: &HashMap<String, Goal>, now_tick: u64) -> HashMap<String, Goal> {
    // PERF: monta as explicações só para jogar fora; ≤ 5 personagens, e o refresh usa assign_explained.
    let empty_pins = HashMap::new();
    let empty_paused = HashSet::new();
    let empty_overrides = HashMap::new();
    assign_explained(ranked, chars, current, &empty_pins, &empty_paused, &empty_overrides, now_tick).0
}

/// `assign` mais o porquê de cada meta (mesmas chaves nos dois mapas), respeitando metas fixadas
/// (`pins` / `pin_overrides`) e personagens pausados (`paused`).
///
/// Ordem:
/// 0. Personagens em `paused` ficam de fora (liberando vagas, mantendo o pin em `Control`).
///    Personagens com pin válido reservam suas vagas primeiro (`Decision::Pinned`), ignorando
///    histerese; os demais planejam em volta das vagas reservadas.
/// 1. Reservas das metas atuais válidas (histerese) dos personagens não fixados.
/// 2. Escolha gulosa das melhores opções com vaga livre.
// PERF: O(personagens × opções) com clones de WorkKind/Prereq/String; 5 × ~centenas por refresh.
pub fn assign_explained<S: AsRef<str>>(
    ranked: &[Ranked],
    chars: &[S],
    current: &HashMap<String, Goal>,
    pins: &HashMap<String, (String, usize)>,
    paused: &HashSet<String>,
    pin_overrides: &HashMap<String, Goal>,
    now_tick: u64,
) -> (HashMap<String, Goal>, HashMap<String, Choice>) {
    let mut names: Vec<&str> = chars
        .iter()
        .map(|s| s.as_ref())
        .filter(|n| !paused.contains(*n))
        .collect();
    names.sort_unstable();
    names.dedup();
    let prereqs = prereq_options(ranked);
    let opts: Vec<Vec<Opt>> = names.iter().map(|n| options_for(ranked, &prereqs, n)).collect();
    let mut used: HashMap<Slot, usize> = HashMap::new();
    let mut out = HashMap::new();

    // 0. Personagens fixados reservam suas vagas antes da histerese.
    let mut pinned: Vec<Option<Opt>> = vec![None; names.len()];
    for (ci, n) in names.iter().enumerate() {
        let Some((ach, obj)) = pins.get(*n) else { continue };
        let Some(opt) = resolve_pin_opt(ranked, n, ach, *obj, pin_overrides) else { continue };
        *used.entry(opt.slot.clone()).or_insert(0) += 1;
        let since = current
            .get(*n)
            .filter(|g| opt.same_goal(g))
            .map_or(now_tick, |g| g.since);
        out.insert((*n).to_string(), opt.goal(since));
        pinned[ci] = Some(opt);
    }

    // 1. Reservas das metas atuais válidas (somente personagens sem pin ativo).
    let mut held: Vec<Option<usize>> = vec![None; names.len()];
    for (ci, n) in names.iter().enumerate() {
        if pinned[ci].is_some() { continue; }
        let Some(g) = current.get(*n) else { continue };
        if let Some(oi) = opts[ci].iter().position(|o| o.same_goal(g)) {
            let slot = &opts[ci][oi].slot;
            let c = used.entry(slot.clone()).or_insert(0);
            if *c < slot.cap() {
                *c += 1;
                held[ci] = Some(oi);
            }
        }
    }

    // 2. Escolha dos personagens sem pin ativo.
    // (personagem, índice da opção escolhida, motivo, alternativa recusada em Kept), para explicar
    // depois do laço.
    let mut picked: Vec<(usize, usize, Decision, Option<usize>)> = Vec::with_capacity(names.len());
    for (ci, n) in names.iter().enumerate() {
        if pinned[ci].is_some() { continue; }
        let mine = held[ci].map(|oi| (oi, &opts[ci][oi]));
        let free = |used: &HashMap<Slot, usize>, o: &Opt| {
            mine.is_some_and(|(_, m)| m.slot == o.slot) || used.get(&o.slot).copied().unwrap_or(0) < o.slot.cap()
        };
        let best = opts[ci].iter().enumerate().find(|(_, o)| free(&used, o));
        let pick = match (mine, best) {
            (Some((mi, m)), Some((bi, b))) if bi != mi && b.value >= SWITCH_FACTOR * m.value => {
                *used.get_mut(&m.slot).expect("vaga reservada") -= 1;
                *used.entry(b.slot.clone()).or_insert(0) += 1;
                picked.push((ci, bi, Decision::Switched, None));
                Some(b.goal(now_tick))
            }
            (Some((mi, m)), b) => {
                // Por VALOR estrito, não por posição: empate não é "recusada" nem "sem vaga".
                // opts está em ordem decrescente, então opts[0] tem o maior valor.
                let (decision, rejected) = if b.is_some_and(|(_, b)| b.value > m.value) {
                    // PERF: segunda varredura das opções só quando a histerese segurou a meta.
                    let other = opts[ci].iter().position(|o| o.value > m.value && o.code != m.code && free(&used, o));
                    (Decision::Kept, other)
                } else if opts[ci][0].value > m.value {
                    (Decision::SlotsTaken, None)
                } else {
                    (Decision::Best, None)
                };
                picked.push((ci, mi, decision, rejected));
                Some(m.goal(current[*n].since))
            }
            (None, Some((bi, b))) => {
                *used.entry(b.slot.clone()).or_insert(0) += 1;
                let decision = if opts[ci][0].value > b.value { Decision::SlotsTaken } else { Decision::Best };
                picked.push((ci, bi, decision, None));
                Some(b.goal(now_tick))
            }
            (None, None) => None,
        };
        if let Some(g) = pick {
            out.insert(n.to_string(), g);
        }
    }

    // 3. Explicações: só agora `used` tem a ocupação final de cada vaga.
    // PERF: 2 Strings por personagem por refresh; irrelevante.
    let mut choices: HashMap<String, Choice> = picked.into_iter().map(|(ci, oi, decision, rejected)| {
        let o = &opts[ci][oi];
        // Em Kept só vale a alternativa recusada; nos demais, a melhor de outra conquista.
        let other = match decision {
            Decision::Kept => rejected.map(|i| &opts[ci][i]),
            _ => opts[ci].iter().find(|r| r.code != o.code),
        };
        let runner_up = other.map(|r| (r.code.clone(), r.value));
        (names[ci].to_string(), Choice { value: o.value, runner_up, decision, sharers: used[&o.slot] })
    }).collect();
    for (ci, pin_opt) in pinned.into_iter().enumerate() {
        let Some(o) = pin_opt else { continue };
        let runner_up = opts[ci]
            .iter()
            .find(|r| r.code != o.code)
            .map(|r| (r.code.clone(), r.value));
        choices.insert(
            names[ci].to_string(),
            Choice { value: o.value, runner_up, decision: Decision::Pinned, sharers: used[&o.slot] },
        );
    }
    (out, choices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::cost::{BlockReason, Estimate, Prereq, WorkKind};
    use crate::world::models::{AccountAchievement, AccountObjective, Achievement, Objective};
    use std::cell::RefCell;
    use std::collections::HashMap;

    // ---- construtores ----

    fn obj(type_: &str, target: Option<&str>, total: i32) -> Objective {
        Objective { type_: type_.into(), target: target.map(Into::into), total }
    }
    fn ach(code: &str, points: i32, objs: Vec<Objective>) -> Achievement {
        Achievement { code: code.into(), name: code.into(), points, objectives: objs }
    }
    fn prog(a: &Achievement, progress: &[i32], completed: bool) -> AccountAchievement {
        AccountAchievement {
            code: a.code.clone(), name: a.name.clone(), points: a.points,
            objectives: a.objectives.iter().zip(progress).map(|(o, p)| AccountObjective {
                type_: o.type_.clone(), target: o.target.clone(), progress: *p, total: o.total,
            }).collect(),
            completed_at: completed.then(|| "2026-11-28T00:00:00Z".to_string()),
        }
    }
    fn kill(monster: &str) -> WorkKind { WorkKind::Kill { monster: monster.into() } }
    fn work(seconds: f64, execs: &[&str], kind: WorkKind) -> Estimate {
        Estimate::Work { seconds, executors: execs.iter().map(|s| s.to_string()).collect(), kind }
    }
    fn blk(reason: BlockReason, prereq: Option<Prereq>, secs: Option<f64>) -> Estimate {
        Estimate::Blocked { reason, prerequisite: prereq, prerequisite_seconds: secs, locked_seconds: None }
    }
    // Estimativas fixas por (conquista, objetivo); o que não estiver no mapa é um erro do teste.
    fn table(entries: &[(&str, usize, Estimate)]) -> HashMap<(String, usize), Estimate> {
        entries.iter().map(|(c, i, e)| (((*c).to_string(), *i), e.clone())).collect()
    }
    fn run(achs: &[Achievement], progress: &[AccountAchievement], t: &HashMap<(String, usize), Estimate>) -> Vec<Ranked> {
        rank(achs, progress, |a, i, _rem| t.get(&(a.code.clone(), i)).cloned()
            .unwrap_or_else(|| panic!("estimativa não esperada: {} #{i}", a.code)))
    }
    fn codes(r: &[Ranked]) -> Vec<&str> { r.iter().map(|x| x.code.as_str()).collect() }
    fn by<'a>(r: &'a [Ranked], code: &str) -> &'a Ranked { r.iter().find(|x| x.code == code).unwrap() }

    // ---- rank ----

    #[test]
    fn completed_and_finished_objectives_are_excluded() {
        let done = ach("done", 5, vec![obj("combat_kill", Some("chicken"), 10)]);
        let half = ach("half", 2, vec![obj("combat_kill", Some("chicken"), 10), obj("gathering", Some("copper_ore"), 100)]);
        let all_met = ach("all_met", 1, vec![obj("combat_kill", Some("cow"), 10)]); // progresso = total, sem completed_at
        let progress = vec![prog(&done, &[3], true), prog(&half, &[10, 40], false), prog(&all_met, &[10], false)];
        let calls = RefCell::new(Vec::new());
        let r = rank(&[done, half, all_met], &progress, |a, i, rem| {
            calls.borrow_mut().push((a.code.clone(), i, rem));
            work(600.0, &["Ana"], WorkKind::Gather { item: "copper_ore".into(), resource: "copper_rocks".into() })
        });
        assert_eq!(codes(&r), vec!["half"]);
        // Só o objetivo não terminado foi estimado, com restantes = total − progresso.
        assert_eq!(calls.into_inner(), vec![("half".to_string(), 1, 60)]);
        assert_eq!(r[0].objectives.len(), 1);
        assert_eq!(r[0].objectives[0].index, 1);
        assert_eq!(r[0].objectives[0].remaining, 60);
    }

    #[test]
    fn missing_progress_means_zero_progress() {
        let a = ach("a", 1, vec![obj("combat_kill", Some("chicken"), 10)]);
        let r = rank(&[a], &[], |_, _, rem| { assert_eq!(rem, 10); work(100.0, &["Ana"], kill("chicken")) });
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn multi_objective_seconds_are_summed() {
        let a = ach("colors", 4, vec![obj("combat_kill", Some("blue_slime"), 50), obj("combat_kill", Some("red_slime"), 50)]);
        let t = table(&[("colors", 0, work(1000.0, &["Ana"], kill("blue_slime"))), ("colors", 1, work(2600.0, &["Ana"], kill("red_slime")))]);
        let r = run(&[a], &[], &t);
        assert_eq!(r[0].seconds, 3600.0);
        assert_eq!(r[0].points_per_hour, 4.0);
        assert_eq!(r[0].blocked, None);
    }

    #[test]
    fn shared_grind_credit_changes_ordering() {
        // x: 1 pt, 100 chickens em 1000 s (3,6 pt/h sozinho). y: 1 pt em 900 s (4 pt/h).
        let x = ach("x", 1, vec![obj("combat_kill", Some("chicken"), 100)]);
        let y = ach("y", 1, vec![obj("combat_kill", Some("blue_slime"), 100)]);
        let base = table(&[("x", 0, work(1000.0, &["Ana"], kill("chicken"))), ("y", 0, work(900.0, &["Ana"], kill("blue_slime")))]);
        assert_eq!(codes(&run(&[x.clone(), y.clone()], &[], &base)), vec!["y", "x"]);

        // z: 3 pts, 1000 chickens em 10000 s. Fazer os 100 chickens de x também cobre 10% de z.
        let z = ach("z", 3, vec![obj("combat_kill", Some("chicken"), 1000)]);
        let mut t = base.clone();
        t.insert(("z".into(), 0), work(10000.0, &["Ana"], kill("chicken")));
        let r = run(&[x, y, z], &[], &t);
        let rx = by(&r, "x");
        assert!((rx.value - 1.3).abs() < 1e-9, "x vale 1 + 3 × 10% = 1,3; veio {}", rx.value);
        assert!((rx.points_per_hour - 4.68).abs() < 1e-9);
        // z completa x inteiro de brinde: 3 + 1.
        assert!((by(&r, "z").value - 4.0).abs() < 1e-9);
        assert_eq!(codes(&r), vec!["x", "y", "z"]);
    }

    #[test]
    fn blocked_with_priced_prerequisite_ranks_as_unblock_and_unpriced_goes_last() {
        let lvl = Prereq::LevelCharacter { name: "Ana".into(), level: 15 };
        let a = ach("goblin", 6, vec![obj("combat_drop", Some("goblin_tooth"), 30)]);
        let b = ach("gold", 9, vec![obj("gathering", Some("gold_ore"), 100)]);
        let c = ach("slow", 1, vec![obj("combat_kill", Some("cow"), 10)]);
        let t = table(&[
            ("goblin", 0, blk(BlockReason::MonsterTooStrong, Some(lvl.clone()), Some(1800.0))),
            ("gold", 0, blk(BlockReason::SkillTooLow, Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 30 }), None)),
            ("slow", 0, work(36000.0, &["Ana"], kill("cow"))),
        ]);
        let r = run(&[a, b, c], &[], &t);
        assert_eq!(codes(&r), vec!["goblin", "slow", "gold"]);
        let g = by(&r, "goblin");
        // Pré-requisito (1800 s) + palpite do trabalho travado: 1800 × min(1, 30/100) = 540.
        assert!((g.seconds - 2340.0).abs() < 1e-9, "{}", g.seconds);
        assert!((g.points_per_hour - 6.0 * 3600.0 / 2340.0).abs() < 1e-9);
        assert_eq!(g.blocked, Some(BlockReason::MonsterTooStrong));
        let gold = by(&r, "gold");
        assert_eq!(gold.blocked, Some(BlockReason::SkillTooLow));
        assert_eq!(gold.points_per_hour, 0.0);
        assert!(!gold.seconds.is_nan());
    }

    #[test]
    fn same_prerequisite_is_paid_once_per_achievement() {
        let lvl = Prereq::LevelCharacter { name: "Ana".into(), level: 15 };
        let a = ach("meat", 2, vec![obj("use", Some("wolf_meat"), 10), obj("use", Some("goblin_meat"), 10)]);
        let t = table(&[
            ("meat", 0, blk(BlockReason::LevelTooLow, Some(lvl.clone()), Some(1000.0))),
            ("meat", 1, blk(BlockReason::LevelTooLow, Some(lvl), Some(1000.0))),
        ]);
        let r = run(&[a], &[], &t);
        // 1 nível (1000) + palpite por objetivo (2 × 1000 × 10/100).
        assert!((r[0].seconds - 1200.0).abs() < 1e-9, "{}", r[0].seconds);
    }

    #[test]
    fn same_step_with_different_full_prices_pays_the_most_expensive() {
        // O passo (nível seguinte) é igual; o preço é o caminho até o que cada objetivo exige.
        let p = Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 2 };
        let a = ach("two", 2, vec![obj("gathering", Some("x"), 1), obj("gathering", Some("y"), 1)]);
        for (first, second) in [(100.0, 1000.0), (1000.0, 100.0)] {
            let t = table(&[("two", 0, blk(BlockReason::SkillTooLow, Some(p.clone()), Some(first))),
                ("two", 1, blk(BlockReason::SkillTooLow, Some(p.clone()), Some(second)))]);
            let r = run(std::slice::from_ref(&a), &[], &t);
            let expect = 1000.0 + locked_guess(first, 1) + locked_guess(second, 1);
            assert!((r[0].seconds - expect).abs() < 1e-9, "{} vs {expect}", r[0].seconds);
        }
    }

    #[test]
    fn ties_are_broken_by_code() {
        let mk = |c: &str| ach(c, 1, vec![obj("combat_kill", Some("chicken"), 10)]);
        let hard = |c: &str| ach(c, 1, vec![obj("favor", None, 10)]);
        let achs = vec![mk("b"), hard("zz"), mk("c"), hard("hh"), mk("a")];
        let r = rank(&achs, &[], |a, _, _| {
            if a.code.len() == 2 { blk(BlockReason::Unsupported, None, None) } else { work(100.0, &["Ana"], kill("chicken")) }
        });
        // Com o mesmo alvo os três se creditam por igual: empate exato, desempate pelo código.
        assert_eq!(codes(&r), vec!["a", "b", "c", "hh", "zz"]);
    }

    #[test]
    fn huge_infinite_and_nan_estimates_never_produce_nan() {
        let mk = |c: &str| ach(c, 1, vec![obj("combat_kill", Some(c), 10)]);
        let achs = vec![mk("inf"), mk("max"), mk("nan"), mk("zero"), mk("nanpre"), mk("neg")];
        let r = rank(&achs, &[], |a, _, _| match a.code.as_str() {
            "inf" => work(f64::INFINITY, &["Ana"], kill("inf")),
            "max" => work(f64::MAX, &["Ana"], kill("max")),
            "nan" => work(f64::NAN, &["Ana"], kill("nan")),
            "zero" => work(0.0, &["Ana"], kill("zero")),
            "neg" => work(-5.0, &["Ana"], kill("neg")),
            _ => blk(BlockReason::LevelTooLow, Some(Prereq::LevelCharacter { name: "Ana".into(), level: 2 }), Some(f64::NAN)),
        });
        assert_eq!(r.len(), 6);
        for x in &r {
            assert!(!x.seconds.is_nan() && !x.points_per_hour.is_nan() && !x.value.is_nan(), "{x:?}");
            assert!(x.points_per_hour.is_finite(), "{x:?}");
        }
        assert_eq!(by(&r, "inf").blocked, Some(BlockReason::NoData));
        assert_eq!(by(&r, "nan").blocked, Some(BlockReason::NoData));
        assert_eq!(by(&r, "nanpre").blocked, Some(BlockReason::LevelTooLow));
        assert_eq!(by(&r, "nanpre").points_per_hour, 0.0);
        assert!(by(&r, "max").points_per_hour > 0.0);
        assert!(by(&r, "zero").points_per_hour.is_finite());
        assert_eq!(codes(&r)[..3], ["neg", "zero", "max"]);
    }

    // ---- assign ----

    fn names(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    fn single(code: &str, points: i32, est: Estimate) -> (Achievement, Estimate) {
        (ach(code, points, vec![obj("x", Some(code), 10)]), est)
    }
    fn ranked(items: Vec<(Achievement, Estimate)>) -> Vec<Ranked> {
        let achs: Vec<Achievement> = items.iter().map(|(a, _)| a.clone()).collect();
        let t: HashMap<String, Estimate> = items.into_iter().map(|(a, e)| (a.code, e)).collect();
        rank(&achs, &[], |a, _, _| t[&a.code].clone())
    }
    fn goal_of<'a>(m: &'a HashMap<String, Goal>, who: &str) -> &'a str { m[who].achievement.as_str() }
    const ALL: [&str; 5] = ["Ana", "Bia", "Cid", "Dan", "Eva"];

    #[test]
    fn shareable_grind_takes_at_most_max_sharers_and_unshareable_one() {
        let r = ranked(vec![
            single("a_kill", 10, work(3600.0, &ALL, kill("chicken"))),
            single("b_buy", 9, work(3600.0, &ALL, WorkKind::NpcBuy { item: "x".into(), npc: "n".into() })),
            single("c_gather", 8, work(3600.0, &ALL, WorkKind::Gather { item: "o".into(), resource: "r".into() })),
        ]);
        let m = assign(&r, &names(&ALL), &HashMap::new(), 7);
        assert_eq!(MAX_SHARERS, 3);
        for who in ["Ana", "Bia", "Cid"] { assert_eq!(goal_of(&m, who), "a_kill"); }
        assert_eq!(goal_of(&m, "Dan"), "b_buy");
        assert_eq!(goal_of(&m, "Eva"), "c_gather");
        assert_eq!(m["Ana"].since, 7);
        assert_eq!(m["Ana"].kind, kill("chicken"));
        assert_eq!(m["Ana"].prerequisite, None);
    }

    #[test]
    fn two_achievements_on_the_same_grind_share_the_cap() {
        let r = ranked(vec![
            single("a1", 10, work(3600.0, &ALL, kill("chicken"))),
            single("a2", 9, work(3600.0, &ALL, kill("chicken"))),
            single("a3", 1, work(3600.0, &ALL, kill("cow"))),
        ]);
        let m = assign(&r, &names(&ALL), &HashMap::new(), 0);
        let on_chicken = m.values().filter(|g| g.kind == kill("chicken")).count();
        assert_eq!(on_chicken, MAX_SHARERS);
        assert_eq!(goal_of(&m, "Dan"), "a3");
    }

    #[test]
    fn level_up_and_use_are_not_shared() {
        let r = ranked(vec![
            single("lvl", 10, work(3600.0, &ALL, WorkKind::LevelUp)),
            single("use", 9, work(3600.0, &ALL, WorkKind::Use { item: "meat".into() })),
        ]);
        let m = assign(&r, &names(&ALL), &HashMap::new(), 0);
        assert_eq!(goal_of(&m, "Ana"), "lvl");
        assert_eq!(goal_of(&m, "Bia"), "use");
        assert_eq!(m.len(), 2, "os outros ficam sem meta: {m:?}");
    }

    #[test]
    fn hysteresis_keeps_below_switch_factor_and_switches_above() {
        let cur_goal = |value: f64| Goal { achievement: "old".into(), objective: 0, kind: kill("cow"), prerequisite: None, value, since: 3 };
        let current: HashMap<String, Goal> = [("Ana".to_string(), cur_goal(0.0))].into();
        // old 10 pt/h; new 11,9 pt/h (< 20% melhor) → mantém, com o valor atualizado e o `since` antigo.
        let r = ranked(vec![
            single("old", 10, work(3600.0, &["Ana"], kill("cow"))),
            single("new", 119, work(36000.0, &["Ana"], kill("chicken"))),
        ]);
        let m = assign(&r, &names(&["Ana"]), &current, 50);
        assert_eq!(goal_of(&m, "Ana"), "old");
        assert_eq!(m["Ana"].since, 3);
        assert!((m["Ana"].value - 10.0).abs() < 1e-9);
        // new 12,1 pt/h (≥ 20% melhor) → troca.
        let r = ranked(vec![
            single("old", 10, work(3600.0, &["Ana"], kill("cow"))),
            single("new", 121, work(36000.0, &["Ana"], kill("chicken"))),
        ]);
        let m = assign(&r, &names(&["Ana"]), &current, 50);
        assert_eq!(goal_of(&m, "Ana"), "new");
        assert_eq!(m["Ana"].since, 50);
    }

    #[test]
    fn invalid_current_goal_is_replaced() {
        let r = ranked(vec![
            single("best", 1, work(3600.0, &["Ana", "Bia", "Cid"], kill("chicken"))),
            single("blocked", 50, blk(BlockReason::NoSource, None, None)),
            single("other_kind", 1, work(7200.0, &["Ana", "Bia", "Cid"], kill("cow"))),
        ]);
        let g = |a: &str, kind: WorkKind| Goal { achievement: a.into(), objective: 0, kind, prerequisite: None, value: 1000.0, since: 1 };
        let current: HashMap<String, Goal> = [
            ("Ana".to_string(), g("gone", kill("chicken"))),              // concluída / sumiu do ranking
            ("Bia".to_string(), g("blocked", kill("chicken"))),           // ficou bloqueada
            ("Cid".to_string(), g("other_kind", kill("chicken"))),        // ainda válida, mas best vale 2×
        ].into();
        let m = assign(&r, &names(&["Ana", "Bia", "Cid"]), &current, 9);
        for who in ["Ana", "Bia", "Cid"] {
            assert_eq!(goal_of(&m, who), "best");
            assert_eq!(m[who].since, 9);
        }
    }

    #[test]
    fn current_goal_is_invalid_when_character_is_no_longer_an_executor() {
        let r = ranked(vec![
            single("a", 10, work(3600.0, &["Bia"], kill("chicken"))),
            single("b", 1, work(3600.0, &["Ana"], kill("cow"))),
        ]);
        let current: HashMap<String, Goal> = [("Ana".to_string(),
            Goal { achievement: "a".into(), objective: 0, kind: kill("chicken"), prerequisite: None, value: 10.0, since: 1 })].into();
        let m = assign(&r, &names(&["Ana", "Bia"]), &current, 2);
        assert_eq!(goal_of(&m, "Ana"), "b");
        assert_eq!(goal_of(&m, "Bia"), "a");
    }

    #[test]
    fn prerequisite_goes_only_to_the_named_character() {
        let p = Prereq::LevelCharacter { name: "Bia".into(), level: 15 };
        let r = ranked(vec![single("goblin", 100, blk(BlockReason::MonsterTooStrong, Some(p.clone()), Some(1800.0)))]);
        let m = assign(&r, &names(&["Ana", "Bia", "Cid"]), &HashMap::new(), 4);
        assert_eq!(m.len(), 1);
        let g = &m["Bia"];
        assert_eq!(g.achievement, "goblin");
        assert_eq!(g.prerequisite, Some(p));
        assert_eq!(g.kind, WorkKind::Unblock);
        assert_eq!(g.objective, 0);
    }

    #[test]
    fn character_with_nothing_executable_gets_no_goal() {
        let r = ranked(vec![
            single("a", 10, work(3600.0, &["Ana"], kill("chicken"))),
            single("hard", 10, blk(BlockReason::Unsupported, None, None)),
            single("done", 10, work(0.0, &["Zed"], WorkKind::Done)),
        ]);
        let m = assign(&r, &names(&["Ana", "Zed"]), &HashMap::new(), 0);
        assert_eq!(goal_of(&m, "Ana"), "a");
        assert!(!m.contains_key("Zed"));
    }

    #[test]
    fn assignment_is_deterministic_and_independent_of_input_order() {
        let r = ranked(vec![
            single("a_kill", 10, work(3600.0, &ALL, kill("chicken"))),
            single("b_buy", 10, work(3600.0, &ALL, WorkKind::NpcBuy { item: "x".into(), npc: "n".into() })),
            single("c_kill", 10, work(3600.0, &["Eva", "Ana"], kill("cow"))),
        ]);
        let m1 = assign(&r, &names(&ALL), &HashMap::new(), 0);
        let m2 = assign(&r, &names(&["Eva", "Cid", "Ana", "Dan", "Bia"]), &HashMap::new(), 0);
        assert_eq!(m1, m2);
        // Empate de valor → código da conquista: a_kill (3 vagas), b_buy (1), c_kill para Eva.
        assert_eq!(goal_of(&m1, "Dan"), "b_buy");
        assert_eq!(goal_of(&m1, "Eva"), "c_kill");
    }

    #[test]
    fn locked_work_guess_scales_with_remaining() {
        let p = Prereq::LevelCharacter { name: "Ana".into(), level: 15 };
        let one = ach("one", 1, vec![obj("combat_drop", Some("x"), 1)]);
        let many = ach("many", 1, vec![obj("combat_drop", Some("y"), 1000)]);
        let t = table(&[
            ("one", 0, blk(BlockReason::NotAfford, Some(p.clone()), Some(1000.0))),
            ("many", 0, blk(BlockReason::NotAfford, Some(p), Some(1000.0))),
        ]);
        let r = run(&[one, many], &[], &t);
        assert!((by(&r, "one").seconds - 1010.0).abs() < 1e-9);
        assert!((by(&r, "many").seconds - 2000.0).abs() < 1e-9);
    }

    // Decisão do operador (2026-12-05): conquista com uma parte impossível não recebe trabalho
    // direto (coleta, compra, luta): o ponto não vem e o material gasto faz falta.
    #[test]
    fn a_hard_blocked_achievement_gets_no_direct_work() {
        let a = ach("mixed", 4, vec![obj("combat_kill", Some("chicken"), 10), obj("favor", None, 10)]);
        let r = run(&[a], &[], &table(&[
            ("mixed", 0, work(3600.0, &["Ana"], kill("chicken"))),
            ("mixed", 1, blk(BlockReason::Unsupported, None, None)),
        ]));
        assert!(r[0].hard_blocked());
        assert_eq!(r[0].points_per_hour, 0.0);
        assert_eq!(r[0].blocked, Some(BlockReason::Unsupported));
        // O objetivo sem preço entra no tempo como o teto de treino (12 h).
        let rate = 4.0 * 3600.0 / (3600.0 + 12.0 * 3600.0);
        assert!((r[0].priced_points_per_hour - rate).abs() < 1e-9, "{}", r[0].priced_points_per_hour);
        assert!(assign(&r, &names(&["Ana"]), &HashMap::new(), 0).is_empty());
    }

    // Nível e treino de skill servem para tudo; gear contra um monstro não.
    #[test]
    fn a_hard_blocked_achievement_still_levels_and_trains_but_does_not_collect_gear() {
        let train = Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 5 };
        let gear = Prereq::GetGear { name: "Ana".into(), monster: "wolf".into() };
        for (p, allowed) in [(lvl("Ana", 5), true), (train, true), (gear, false)] {
            let a = ach("mixed", 4, vec![obj("combat_kill", Some("wolf"), 10), obj("favor", None, 10)]);
            let r = run(&[a], &[], &table(&[
                ("mixed", 0, blk(BlockReason::MonsterTooStrong, Some(p.clone()), Some(600.0))),
                ("mixed", 1, blk(BlockReason::Unsupported, None, None)),
            ]));
            assert!(r[0].hard_blocked());
            let m = assign(&r, &names(&["Ana"]), &HashMap::new(), 0);
            assert_eq!(m.get("Ana").and_then(|g| g.prerequisite.clone()), allowed.then_some(p));
        }
        // O próprio objetivo de nível é nivelar: continua.
        let a = ach("mixed", 4, vec![obj("combat_level", None, 20), obj("favor", None, 10)]);
        let r = run(&[a], &[], &table(&[
            ("mixed", 0, work(3600.0, &["Ana"], WorkKind::LevelUp)),
            ("mixed", 1, blk(BlockReason::Unsupported, None, None)),
        ]));
        assert_eq!(assign(&r, &names(&["Ana"]), &HashMap::new(), 0)["Ana"].kind, WorkKind::LevelUp);
    }

    // Ao vivo (2026-12-04): comprar couro (33 s) de uma conquista que não pode ser concluída
    // aparecia a 109 pontos/hora e passava na frente de tudo.
    #[test]
    fn a_quick_part_of_a_blocked_achievement_does_not_outrank_a_real_one() {
        let blocked_one = ach("tanners", 2, vec![obj("npc_buy", Some("leather"), 25), obj("npc_buy", Some("snakeskin"), 25)]);
        let real = ach("lumber", 1, vec![obj("gathering", Some("ash"), 100)]);
        let r = run(&[blocked_one, real], &[], &table(&[
            ("tanners", 0, work(33.0, &["Ana"], kill("chicken"))),
            ("tanners", 1, blk(BlockReason::NotAfford, None, None)),
            ("lumber", 0, work(36_000.0, &["Ana"], kill("wolf"))),
        ]));
        let m = assign(&r, &names(&["Ana"]), &HashMap::new(), 0);
        assert_eq!(m["Ana"].achievement, "lumber", "{r:?}");
    }

    // ---- assign: valor do pré-requisito, identidade da meta, vagas por spawn ----

    fn lvl(who: &str, level: i32) -> Prereq { Prereq::LevelCharacter { name: who.into(), level } }

    #[test]
    fn prerequisite_value_is_summed_over_the_achievements_it_unblocks() {
        // Três conquistas de 2 pt travadas no mesmo "subir Ana" (15 e 16: o nível exato não importa);
        // sozinha cada uma dá ~2 pt/h, menos que o grind de 4 pt/h; juntas, ~6 pt/h.
        let r = ranked(vec![
            single("grind", 4, work(3600.0, &["Ana"], kill("chicken"))),
            single("u1", 2, blk(BlockReason::MonsterTooStrong, Some(lvl("Ana", 15)), Some(3600.0))),
            single("u2", 2, blk(BlockReason::LevelTooLow, Some(lvl("Ana", 15)), Some(3600.0))),
            single("u3", 2, blk(BlockReason::MonsterTooStrong, Some(lvl("Ana", 16)), Some(3600.0))),
        ]);
        assert!(by(&r, "u1").points_per_hour < by(&r, "grind").points_per_hour);
        let m = assign(&r, &names(&["Ana"]), &HashMap::new(), 0);
        let g = &m["Ana"];
        assert_eq!(g.kind, WorkKind::Unblock);
        // Prefixo inteiro: 6 pt / (3600 + 3 × 360 de palpite) h.
        assert!((g.value - 6.0 * 3600.0 / (3600.0 + 3.0 * 360.0)).abs() < 1e-9, "{}", g.value);
        // O alvo do pré-requisito é o mais alto do grupo escolhido.
        assert_eq!(g.prerequisite, Some(lvl("Ana", 16)));
    }

    #[test]
    fn expensive_member_does_not_dilute_the_prerequisite_group() {
        let r = ranked(vec![
            single("cheap", 5, blk(BlockReason::LevelTooLow, Some(lvl("Ana", 15)), Some(3600.0))),
            single("far", 1, blk(BlockReason::LevelTooLow, Some(lvl("Ana", 40)), Some(1.0e6))),
        ]);
        let m = assign(&r, &names(&["Ana"]), &HashMap::new(), 0);
        assert_eq!(m["Ana"].prerequisite, Some(lvl("Ana", 15)));
        assert_eq!(m["Ana"].achievement, "cheap");
        assert!((m["Ana"].value - 5.0 * 3600.0 / 3960.0).abs() < 1e-9);
    }

    #[test]
    fn prerequisite_group_picks_the_best_subset_not_code_order() {
        // Mesmo preço (3600 s). "a_many" (1 pt, 1000 travados → palpite cheio) vem antes no código,
        // mas só "z_one" (4 pt, 1 travado) vale mais: 4 × 3600 / 3636.
        let r = ranked(vec![
            (ach("a_many", 1, vec![obj("x", Some("a"), 1000)]), blk(BlockReason::MonsterTooStrong, Some(lvl("Ana", 15)), Some(3600.0))),
            (ach("z_one", 4, vec![obj("x", Some("z"), 1)]), blk(BlockReason::NotAfford, Some(lvl("Ana", 15)), Some(3600.0))),
        ]);
        let m = assign(&r, &names(&["Ana"]), &HashMap::new(), 0);
        assert_eq!(m["Ana"].achievement, "z_one");
        assert!((m["Ana"].value - 4.0 * 3600.0 / 3636.0).abs() < 1e-9, "{}", m["Ana"].value);
    }

    #[test]
    fn goal_identity_ignores_kind_changes_so_hysteresis_holds() {
        let drop = |m: &str| WorkKind::Drop { item: "feather".into(), monster: m.into() };
        let current: HashMap<String, Goal> = [
            ("Ana".to_string(), Goal { achievement: "feathers".into(), objective: 0, kind: drop("chicken"),
                prerequisite: None, value: 10.0, since: 3 }),
            ("Bia".to_string(), Goal { achievement: "goblin".into(), objective: 0, kind: WorkKind::Unblock,
                prerequisite: Some(lvl("Bia", 15)), value: 10.0, since: 4 }),
        ].into();
        // O monstro do drop mudou (chicken → turkey) e o nível subiu um degrau (15 → 16);
        // uma alternativa só 10% melhor não tira ninguém da meta.
        let r = ranked(vec![
            single("feathers", 10, work(3600.0, &["Ana"], drop("turkey"))),
            single("goblin", 10, blk(BlockReason::MonsterTooStrong, Some(lvl("Bia", 16)), Some(3600.0 / 1.1 - 360.0))),
            single("other", 11, work(3600.0, &["Ana", "Bia"], kill("cow"))),
        ]);
        let m = assign(&r, &names(&["Ana", "Bia"]), &current, 50);
        assert_eq!(m["Ana"].achievement, "feathers");
        assert_eq!(m["Ana"].since, 3);
        assert_eq!(m["Ana"].kind, drop("turkey"));
        assert_eq!(m["Bia"].achievement, "goblin");
        assert_eq!(m["Bia"].since, 4);
        assert_eq!(m["Bia"].prerequisite, Some(lvl("Bia", 16)));
    }

    #[test]
    fn share_cap_is_per_spawn_across_kill_and_drop() {
        let r = ranked(vec![
            single("k", 10, work(3600.0, &ALL, kill("chicken"))),
            single("d", 9, work(3600.0, &ALL, WorkKind::Drop { item: "feather".into(), monster: "chicken".into() })),
            single("g1", 8, work(3600.0, &ALL, WorkKind::Gather { item: "copper_ore".into(), resource: "copper_rocks".into() })),
            single("g2", 7, work(3600.0, &ALL, WorkKind::Gather { item: "topaz".into(), resource: "copper_rocks".into() })),
        ]);
        let m = assign(&r, &names(&ALL), &HashMap::new(), 0);
        let chicken = m.values().filter(|g| matches!(&g.kind,
            WorkKind::Kill { monster } | WorkKind::Drop { monster, .. } if monster == "chicken")).count();
        assert_eq!(chicken, MAX_SHARERS);
        assert_eq!(goal_of(&m, "Dan"), "g1");
        assert_eq!(goal_of(&m, "Eva"), "g1");
    }

    // ---- assign_explained: o porquê de cada meta ----

    // Roda assign_explained e confere que as metas são exatamente as de assign.
    fn explained(r: &[Ranked], chars: &[&str], current: &HashMap<String, Goal>) -> (HashMap<String, Goal>, HashMap<String, Choice>) {
        let empty_pins = HashMap::new();
        let empty_paused = HashSet::new();
        let empty_overrides = HashMap::new();
        let out = assign_explained(r, &names(chars), current, &empty_pins, &empty_paused, &empty_overrides, 50);
        assert_eq!(out.0, assign(r, &names(chars), current, 50));
        assert_eq!(out.0.len(), out.1.len(), "uma explicação por meta");
        out
    }
    // Meta atual de Ana em "old"; "old" vale 1 pt/h e "new" `new_milli`/1000 pt/h.
    fn old_and_new(new_milli: i32) -> (Vec<Ranked>, HashMap<String, Goal>) {
        let r = ranked(vec![
            single("old", 1, work(3600.0, &["Ana"], kill("cow"))),
            single("new", new_milli, work(3_600_000.0, &["Ana"], kill("chicken"))),
        ]);
        let current = [("Ana".to_string(),
            Goal { achievement: "old".into(), objective: 0, kind: kill("cow"), prerequisite: None, value: 1.0, since: 3 })].into();
        (r, current)
    }

    #[test]
    fn choice_of_top_option_is_best_with_runner_up() {
        let r = ranked(vec![
            single("a", 2, work(3600.0, &["Ana"], kill("chicken"))),
            single("b", 1, work(3600.0, &["Ana"], kill("cow"))),
        ]);
        let (goals, choices) = explained(&r, &["Ana"], &HashMap::new());
        assert_eq!(goals["Ana"].achievement, "a");
        assert_eq!(choices["Ana"], Choice { value: 2.0, runner_up: Some(("b".into(), 1.0)), decision: Decision::Best, sharers: 1 });
        // Uma opção só: sem segunda colocada.
        let (_, choices) = explained(&r[..1], &["Ana"], &HashMap::new());
        assert_eq!(choices["Ana"].runner_up, None);
    }

    #[test]
    fn choice_held_under_switch_factor_is_kept() {
        let (r, current) = old_and_new(1100);
        let (goals, choices) = explained(&r, &["Ana"], &current);
        assert_eq!(goals["Ana"].achievement, "old");
        let c = &choices["Ana"];
        assert_eq!(c.decision, Decision::Kept);
        assert!((c.value - 1.0).abs() < 1e-9, "{}", c.value);
        let (code, v) = c.runner_up.as_ref().unwrap();
        assert_eq!(code, "new");
        assert!((v - 1.1).abs() < 1e-9, "{v}");
        // Meta atual que continua sendo a melhor opção é Best, não Kept.
        let (r, current) = old_and_new(900);
        assert_eq!(explained(&r, &["Ana"], &current).1["Ana"].decision, Decision::Best);
    }

    #[test]
    fn choice_replacing_current_is_switched() {
        let (r, current) = old_and_new(1300);
        let (goals, choices) = explained(&r, &["Ana"], &current);
        assert_eq!(goals["Ana"].achievement, "new");
        let c = &choices["Ana"];
        assert_eq!(c.decision, Decision::Switched);
        assert!((c.value - 1.3).abs() < 1e-9, "{}", c.value);
        assert_eq!(c.runner_up.as_ref().unwrap().0, "old");
    }

    #[test]
    fn choice_pushed_down_by_full_slots_is_slots_taken() {
        // "buy" é Slot::Own (cap 1): Ana leva, Bia desce para a segunda opção.
        let r = ranked(vec![
            single("buy", 10, work(3600.0, &["Ana", "Bia"], WorkKind::NpcBuy { item: "x".into(), npc: "n".into() })),
            single("cow", 1, work(3600.0, &["Ana", "Bia"], kill("cow"))),
        ]);
        let (goals, choices) = explained(&r, &["Ana", "Bia"], &HashMap::new());
        assert_eq!(goals["Bia"].achievement, "cow");
        assert_eq!(choices["Ana"].decision, Decision::Best);
        assert_eq!(choices["Bia"].decision, Decision::SlotsTaken);
        // A melhor OUTRA opção conta mesmo sem vaga livre.
        assert_eq!(choices["Bia"].runner_up, Some(("buy".into(), 10.0)));
        // Com a meta atual mantida e a única opção acima dela sem vaga: ainda SlotsTaken.
        let (_, again) = explained(&r, &["Ana", "Bia"], &goals);
        assert_eq!(again["Bia"].decision, Decision::SlotsTaken);
    }

    #[test]
    fn sharers_counts_everyone_in_the_slot() {
        let r = ranked(vec![
            single("chicken", 10, work(3600.0, &ALL, kill("chicken"))),
            single("cow", 1, work(3600.0, &ALL, kill("cow"))),
        ]);
        let (goals, choices) = explained(&r, &ALL, &HashMap::new());
        for (who, c) in &choices {
            let same = goals.values().filter(|g| g.achievement == goals[who].achievement).count();
            assert_eq!(c.sharers, same, "{who}");
        }
        assert_eq!(choices["Ana"].sharers, MAX_SHARERS);
        assert_eq!(choices["Eva"].sharers, ALL.len() - MAX_SHARERS);
        assert_eq!(choices["Eva"].decision, Decision::SlotsTaken);
    }

    #[test]
    fn kept_runner_up_is_the_free_alternative_hysteresis_rejected() {
        // Ana leva "buy" (10,0; vaga de 1). Bia tem "old" (1,0): "buy" está sem vaga e "new" (1,1) livre.
        let r = ranked(vec![
            single("buy", 10, work(3600.0, &["Ana", "Bia"], WorkKind::NpcBuy { item: "x".into(), npc: "n".into() })),
            single("old", 1, work(3600.0, &["Bia"], kill("cow"))),
            single("new", 1100, work(3_600_000.0, &["Bia"], kill("chicken"))),
        ]);
        let current = [("Bia".to_string(),
            Goal { achievement: "old".into(), objective: 0, kind: kill("cow"), prerequisite: None, value: 1.0, since: 3 })].into();
        let (goals, choices) = explained(&r, &["Ana", "Bia"], &current);
        assert_eq!(goals["Bia"].achievement, "old");
        assert_eq!(choices["Bia"].decision, Decision::Kept);
        let (code, v) = choices["Bia"].runner_up.as_ref().unwrap();
        assert_eq!(code, "new");
        assert!((v - 1.1).abs() < 1e-9, "{v}");
    }

    #[test]
    fn ties_are_best_and_runner_up_is_another_achievement() {
        // "two" tem dois objetivos de mesmo valor (2,0); "cow" vale 1,0.
        let two = ach("two", 4, vec![obj("combat_kill", Some("chicken"), 10), obj("combat_kill", Some("wolf"), 10)]);
        let cow = ach("cow", 1, vec![obj("combat_kill", Some("cow"), 10)]);
        let t = table(&[
            ("two", 0, work(3600.0, &["Ana"], kill("chicken"))),
            ("two", 1, work(3600.0, &["Ana"], kill("wolf"))),
            ("cow", 0, work(3600.0, &["Ana"], kill("cow"))),
        ]);
        let r = run(&[two, cow], &[], &t);
        // Meta atual no objetivo 1: o objetivo 0 vem antes na lista, mas empata → Best.
        let current = [("Ana".to_string(),
            Goal { achievement: "two".into(), objective: 1, kind: kill("wolf"), prerequisite: None, value: 2.0, since: 3 })].into();
        let (goals, choices) = explained(&r, &["Ana"], &current);
        assert_eq!(goals["Ana"].objective, 1);
        assert_eq!(choices["Ana"], Choice { value: 2.0, runner_up: Some(("cow".into(), 1.0)), decision: Decision::Best, sharers: 1 });
        // Empate com a vaga da primeira opção cheia (escolha nova): também é Best.
        let buy = |item: &str| WorkKind::NpcBuy { item: item.into(), npc: "n".into() };
        let r = ranked(vec![
            single("a", 1, work(3600.0, &["Ana", "Bia"], buy("x"))),
            single("b", 1, work(3600.0, &["Ana", "Bia"], buy("y"))),
        ]);
        let (goals, choices) = explained(&r, &["Ana", "Bia"], &HashMap::new());
        assert_eq!(goals["Bia"].achievement, "b");
        assert_eq!(choices["Bia"].decision, Decision::Best);
    }

    // ---- pins e pausas (Stage 3, Task 3) ----

    #[test]
    fn pinned_objective_wins_over_higher_pph_and_ignores_hysteresis() {
        let r = ranked(vec![
            single("best", 10, work(3600.0, &["Ana"], kill("chicken"))),
            single("cur", 9, work(3600.0, &["Ana"], kill("cow"))),
            single("low", 1, work(3600.0, &["Ana"], kill("sheep"))),
        ]);
        let current = [("Ana".to_string(),
            Goal { achievement: "cur".into(), objective: 0, kind: kill("cow"), prerequisite: None, value: 9.0, since: 3 })].into();
        let pins = [("Ana".to_string(), ("low".to_string(), 0usize))].into();
        let paused = std::collections::HashSet::new();
        let (goals, choices) = assign_explained(&r, &["Ana"], &current, &pins, &paused, &HashMap::new(), 50);
        assert_eq!(goals["Ana"].achievement, "low");
        assert_eq!(goals["Ana"].since, 50);
        assert_eq!(choices["Ana"].decision, Decision::Pinned);
        assert_eq!(choices["Ana"].runner_up, Some(("best".into(), 10.0)));
    }

    #[test]
    fn other_characters_plan_around_pinned_slot() {
        // "buy" tem vaga única (cap 1): Bia fixa "buy", Ana (mesmo vindo antes em ordem alfabética
        // e já segurando "buy" em current) precisa liberar a vaga e ir para "cow".
        let r = ranked(vec![
            single("buy", 10, work(3600.0, &["Ana", "Bia"], WorkKind::NpcBuy { item: "x".into(), npc: "n".into() })),
            single("cow", 1, work(3600.0, &["Ana", "Bia"], kill("cow"))),
        ]);
        let current = [("Ana".to_string(),
            Goal { achievement: "buy".into(), objective: 0, kind: WorkKind::NpcBuy { item: "x".into(), npc: "n".into() }, prerequisite: None, value: 10.0, since: 1 })].into();
        let pins = [("Bia".to_string(), ("buy".to_string(), 0usize))].into();
        let paused = std::collections::HashSet::new();
        let (goals, choices) = assign_explained(&r, &["Ana", "Bia"], &current, &pins, &paused, &HashMap::new(), 10);
        assert_eq!(goals["Bia"].achievement, "buy");
        assert_eq!(choices["Bia"].decision, Decision::Pinned);
        assert_eq!(choices["Bia"].sharers, 1);
        assert_eq!(goals["Ana"].achievement, "cow");
        assert_eq!(choices["Ana"].decision, Decision::SlotsTaken);
    }

    #[test]
    fn soft_blocked_pin_assigns_prerequisite_first_with_pinned_decision() {
        let prereq = lvl("Ana", 15);
        let r = ranked(vec![
            single("best", 100, work(3600.0, &["Ana"], kill("chicken"))),
            single("goblin", 1, blk(BlockReason::MonsterTooStrong, Some(prereq.clone()), Some(3600.0))),
        ]);
        let pins = [("Ana".to_string(), ("goblin".to_string(), 0usize))].into();
        let paused = std::collections::HashSet::new();
        let (goals, choices) = assign_explained(&r, &["Ana"], &HashMap::new(), &pins, &paused, &HashMap::new(), 12);
        assert_eq!(goals["Ana"].achievement, "goblin");
        assert_eq!(goals["Ana"].objective, 0);
        assert_eq!(goals["Ana"].kind, WorkKind::Unblock);
        assert_eq!(goals["Ana"].prerequisite, Some(prereq));
        assert_eq!(choices["Ana"].decision, Decision::Pinned);
    }

    #[test]
    fn paused_character_is_excluded_and_frees_slot_while_keeping_pin() {
        let r = ranked(vec![
            single("buy", 10, work(3600.0, &["Ana", "Bia"], WorkKind::NpcBuy { item: "x".into(), npc: "n".into() })),
            single("cow", 1, work(3600.0, &["Ana", "Bia"], kill("cow"))),
        ]);
        let pins = [("Ana".to_string(), ("buy".to_string(), 0usize))].into();
        let paused: std::collections::HashSet<String> = ["Ana".to_string()].into();
        let (goals, choices) = assign_explained(&r, &["Ana", "Bia"], &HashMap::new(), &pins, &paused, &HashMap::new(), 10);
        assert!(!goals.contains_key("Ana"), "pausado não recebe meta");
        assert!(!choices.contains_key("Ana"));
        assert_eq!(goals["Bia"].achievement, "buy", "vaga liberada para Bia");
        assert_eq!(choices["Bia"].decision, Decision::Best);
        // Pin de Ana permanece intacto no mapa de entrada.
        assert_eq!(pins.get("Ana"), Some(&("buy".to_string(), 0)));
    }
}
