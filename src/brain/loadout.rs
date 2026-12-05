// Busca de loadout guiada pelo simulador de combate (função pura, sem I/O, sem async).
//
// Fluxo: `build_pool` reúne o que o personagem POSSUI e pode vestir (vestido + inventário +
// banco); `best_loadout` escolhe, contra um monstro-alvo, o melhor conjunto por
// `estimate_fight` (semente gulosa por slot + hill-climb de trocas em pares), com histerese
// para não trocar gear por ganho irrisório; `plan_swap` traduz "atual → alvo" em ações
// (unequip / equip / saque do banco), nunca pedindo item que o pool não tem.
//
// Limitação v1 (consumíveis): utilities contam SÓ pelos efeitos que viram stat simples —
// os de `GearStats::from_effects` (hp, attack_*, dmg*, res_*, critical_strike...) e os
// `boost_<stat>` tratados como +<stat> durante a luta inteira (ver `item_stats`). Efeitos
// de uso condicional (restore/heal/antipoison...) são IGNORADOS — o simulador ainda não os
// modela, então uma poção de cura vale 0 aqui. Rune/bag contribuem apenas com os stats que
// de fato têm em `effects` (normalmente nenhum de combate).
use std::collections::BTreeMap;

use crate::gear::{GearStats, Loadout, Slot};
use crate::models::{Character, CombatStats, InventorySlot, ItemStack, Skills};
use crate::world::effects::{CombatEffect, Status};
use crate::world::combat::{estimate_fight, fight_progress, Outcome};
use crate::world::knowledge::Knowledge;
use crate::world::models::Monster;
use crate::world::resolver::{resolve_hunting, Hunt, HuntTable, MarketCtx, Need, Owned, HUNT_ACTIONS_PER_KILL};
use crate::world::skills::SkillXp;
use crate::brain::training::{best_training_hunting, retarget, TrainPlan};

// De onde vem uma unidade do pool. Worn = já vestido (conta na posse, então pode ficar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source { Worn, Inventory, Bank }

// Itens equipáveis possuídos: (código, quantidade, origem). O mesmo código pode aparecer
// em mais de uma linha (ex.: 1 vestido + 3 no banco).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GearPool {
    pub items: Vec<(String, i32, Source)>,
}

impl GearPool {
    // Quantidade de `code` vinda de `src`. PERF: O(pool) por consulta; pool tem dezenas de
    // linhas e isto roda poucas vezes por plano — um índice não compensa.
    fn qty(&self, code: &str, src: Source) -> i32 {
        self.items.iter().filter(|(c, _, s)| c == code && *s == src).map(|e| e.1.max(0)).sum()
    }
}

// Ações para ir do loadout atual ao alvo. `equip` substitui o que está no slot (sem unequip
// separado); `unequip` só para slots que precisam ficar VAZIOS. `withdraw` = saques do banco
// necessários ANTES dos equips (as unidades do inventário são usadas primeiro).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadoutPlan {
    pub unequip: Vec<Slot>,
    pub equip: Vec<(Slot, String, i32)>,
    pub withdraw: Vec<(String, i32)>,
}

// Pilha máxima de um slot utility no jogo.
const UTILITY_MAX_QTY: i32 = 100;
// Histerese: ganho mínimo de HP final (fração do HP máximo atual) para justificar a troca.
const HYSTERESIS_HP_FRAC: f64 = 0.05;
// Teto de rodadas do hill-climb. Cada rodada aceita só melhoria ESTRITA, então termina
// sozinho; o teto é cinto de segurança contra custo patológico.
const MAX_ROUNDS: usize = 50;

// Stats de um item para a busca: efeitos de gear + `boost_<stat>` como `<stat>`.
// PERF: aloca um Vec<Effect> por item — uma vez por candidato por busca, não por avaliação.
fn item_stats(it: &crate::world::models::Item) -> GearStats {
    let effects: Vec<crate::world::models::Effect> = it.effects.iter()
        .map(|e| crate::world::models::Effect {
            code: e.code.strip_prefix("boost_").unwrap_or(&e.code).to_string(),
            value: e.value,
        })
        .collect();
    GearStats::from_effects(&effects)
}

// Tipos que não podem repetir o mesmo código entre seus slots.
fn unique_type(type_: &str) -> bool { type_ == "artifact" || type_ == "utility" }

// Quantidade vestida num slot (utility tem pilha; o resto é 1).
fn worn_qty(l: &Loadout, slot: Slot) -> i32 {
    match slot {
        Slot::Utility1 => l.utility1_qty.max(1),
        Slot::Utility2 => l.utility2_qty.max(1),
        _ => 1,
    }
}

// Soma `q` à linha (code, src) existente ou cria uma nova.
fn push_merge(items: &mut Vec<(String, i32, Source)>, code: &str, q: i32, src: Source) {
    match items.iter_mut().find(|(c, _, s)| c == code && *s == src) {
        Some(e) => e.1 += q,
        None => items.push((code.to_string(), q, src)),
    }
}

// Pool de gear possuída e equipável no nível/skills atuais. Itens vestidos entram SEMPRE
// (o jogo já os aceitou — inclusive os de condição de conquista, que não sabemos checar);
// inventário/banco só entram se o catálogo os conhece, têm slot e `equippable` é true
// (condição de conquista ou código desconhecido → fora, conservador).
// PERF: O(inventário + banco) com push_merge linear → O(n·m) no pior caso; n ~ 100, cold path.
pub fn build_pool(k: &Knowledge, character: &Character, bank: &[ItemStack]) -> GearPool {
    let (level, skills) = (character.level, character.skills());
    let mut items = Vec::new();
    let current = character.loadout();
    for slot in Slot::ALL {
        let code = current.get(slot);
        if !code.is_empty() {
            push_merge(&mut items, code, worn_qty(&current, slot), Source::Worn);
        }
    }
    let usable = |code: &str| {
        k.item(code).is_some_and(|it| !Slot::for_item_type(&it.type_).is_empty() && it.equippable(level, &skills))
    };
    let owned = character.inventory.iter().map(|s| (s.code.as_str(), s.quantity, Source::Inventory))
        .chain(bank.iter().map(|s| (s.code.as_str(), s.quantity, Source::Bank)));
    for (code, q, src) in owned {
        if q > 0 && !code.is_empty() && usable(code) {
            push_merge(&mut items, code, q, src);
        }
    }
    GearPool { items }
}

// Candidato da busca: código + stats pré-computados. Trabalhamos com índices nesta tabela
// em vez de Strings, e só materializamos o Loadout vencedor no fim.
struct Cand<'a> {
    code: &'a str,
    stats: GearStats,
    owned: i32,
    unique: bool,
}

// Escolha por slot: índice em `cands` ou vazio. Copy (16 × 16 bytes) → trial barato.
type Pick = [Option<usize>; 16];

struct Search<'a> {
    cands: Vec<Cand<'a>>,
    slot_opts: Vec<Vec<usize>>, // por slot (ordem de Slot::ALL): candidatos possíveis
    base: GearStats,
    hp_base: i32,
    mob: &'a Monster,
}

impl Search<'_> {
    fn gear(&self, pick: &Pick) -> GearStats {
        pick.iter().flatten().fold(GearStats::default(), |acc, i| acc + self.cands[*i].stats)
    }

    // Stats de combate do loadout com HP CHEIO (o gate de HP atual é do L1, não daqui).
    // `base.hp` é ignorado: o HP sem gear vem de `hp_base` (evita contar duas vezes).
    fn stats(&self, pick: &Pick) -> CombatStats {
        let g = self.gear(pick);
        let t = self.base + g;
        let max_hp = (self.hp_base + g.hp).max(1);
        // Antídoto fica de fora: a busca não equipa nem repõe poções (não sabe a quantidade).
        CombatStats {
            attack: t.attack, res: t.res, hp: max_hp, dmg: t.dmg, dmg_el: t.dmg_el,
            crit: t.crit, initiative: t.initiative, max_hp, ..Default::default()
        }
    }

    // PERF: soma 16 GearStats + estimate_fight (O(1), sem alocação) por avaliação. A busca
    // faz O(rodadas × slots² × opções²) avaliações — milhares no pior caso, microssegundos
    // cada. Irrelevante: o bot é limitado pelo cooldown (CPU entre ações é de graça).
    // Resultado e progresso (1.0 quando vence; numa derrota, quanto da vida do monstro cai).
    fn eval(&self, pick: &Pick) -> Score {
        let stats = self.stats(pick);
        let out = estimate_fight(&stats, self.mob);
        let progress = if out.win { 1.0 } else { fight_progress(&stats, self.mob) };
        Score { out, progress }
    }

    // Respeita posse (anéis repetem só com qty ≥ 2) e unicidade (artifact/utility).
    // PERF: Vec de contagem alocado por chamada (cands ~ dezenas); poderia ser um buffer
    // reutilizado, mas é ruído perto do custo de alocação zero do resto — cold path.
    fn feasible(&self, pick: &Pick) -> bool {
        let mut used = vec![0i32; self.cands.len()];
        for i in pick.iter().flatten() {
            used[*i] += 1;
            let c = &self.cands[*i];
            if used[*i] > c.owned || (c.unique && used[*i] > 1) { return false; }
        }
        true
    }

    // Tenta `trial`; se viável e estritamente melhor, vira o novo `pick`.
    fn try_improve(&self, pick: &mut Pick, best: &mut Score, trial: Pick) -> bool {
        if trial == *pick || !self.feasible(&trial) { return false; }
        let out = self.eval(&trial);
        if key(&out) > key(best) {
            *pick = trial;
            *best = out;
            return true;
        }
        false
    }

    // Opções de um slot: vazio + candidatos.
    fn opts(&self, s: usize) -> impl Iterator<Item = Option<usize>> + '_ {
        std::iter::once(None).chain(self.slot_opts[s].iter().map(|i| Some(*i)))
    }
}

#[derive(Clone, Copy)]
struct Score {
    out: Outcome,
    progress: f64,
}

// Ordem: vitória primeiro, depois mais HP final, depois mais progresso (só varia em derrotas),
// depois menos turnos.
fn key(s: &Score) -> (bool, i32, i64, i32) {
    (s.out.win, s.out.hp_final, (s.progress * 1e6) as i64, -s.out.turns)
}

// Entre duas derrotas, troca de equipamento só por este ganho de progresso (histerese).
const PROGRESS_HYSTERESIS: f64 = 0.05;

// Vitória "segura" (SAFE_FINAL_HP_FRAC do HP máximo do loadout) — a régua que safe_win e a
// escolha de alvo usam. `max_hp` é o do loadout que produziu `o`.
fn is_safe(o: &Outcome, max_hp: i32) -> bool {
    o.win && o.hp_final as f64 >= crate::world::knowledge::SAFE_FINAL_HP_FRAC * max_hp as f64
}

// Histerese: `best` só substitui `cur` se virar derrota em vitória, ou cruzar o limiar de
// vitória SEGURA (o atual não é seguro e o novo é — sem isso o alvo nunca seria escolhido
// por um ganho < 5%), ou ganhar ≥ 5% do HP máximo em HP final, ou (ambos vencendo) cortar
// ≥ 1 turno sem perder HP. Cruzar o limiar só vale num sentido (inseguro → seguro), então
// não reintroduz flip-flop: do lado seguro, a volta precisaria de ganho ≥ 5% de novo.
fn better_by_margin(best: &Score, best_max_hp: i32, cur: &Score, cur_max_hp: i32) -> bool {
    // Entre derrotas, só um progresso claramente maior justifica trocar (é assim que um
    // conjunto que só vence junto se forma peça a peça).
    if !best.out.win { return !cur.out.win && best.progress - cur.progress >= PROGRESS_HYSTERESIS; }
    let (best, cur) = (&best.out, &cur.out);
    if !cur.win { return true; }
    if is_safe(best, best_max_hp) && !is_safe(cur, cur_max_hp) { return true; }
    let margin = ((cur_max_hp as f64 * HYSTERESIS_HP_FRAC).ceil() as i32).max(1);
    best.hp_final - cur.hp_final >= margin
        || (best.turns < cur.turns && best.hp_final >= cur.hp_final)
}

// Melhor loadout possuído contra `mob`. `base` = stats sem gear (Character::base_stats),
// `hp_base` = HP máximo sem gear. Devolve `current` intacto se o melhor não supera a margem.
pub fn best_loadout(k: &Knowledge, base: &GearStats, hp_base: i32, current: &Loadout, pool: &GearPool, mob: &Monster) -> (Loadout, Outcome) {
    // Posse por código. BTreeMap → ordem determinística (desempates estáveis entre execuções).
    // Códigos fora do catálogo ou sem slot (recursos, consumíveis comuns) são ignorados.
    let mut owned: BTreeMap<&str, i32> = BTreeMap::new();
    for (code, q, _) in &pool.items {
        if k.item(code).is_some_and(|it| !Slot::for_item_type(&it.type_).is_empty()) {
            *owned.entry(code.as_str()).or_default() += (*q).max(0);
        }
    }
    // O que está vestido sempre é possuído, mesmo se o pool não listar (ou for desconhecido):
    // posse = max(pool, vezes vestido) → o loadout atual é sempre viável.
    let mut worn_count: BTreeMap<&str, i32> = BTreeMap::new();
    for s in Slot::ALL {
        let c = current.get(s);
        if !c.is_empty() { *worn_count.entry(c).or_default() += 1; }
    }
    for (c, n) in &worn_count {
        let e = owned.entry(c).or_default();
        *e = (*e).max(*n);
    }

    let mut cands: Vec<Cand> = Vec::with_capacity(owned.len());
    let mut slot_opts: Vec<Vec<usize>> = vec![Vec::new(); Slot::ALL.len()];
    for (code, n) in &owned {
        let it = k.item(code);
        let idx = cands.len();
        cands.push(Cand {
            code,
            stats: it.map(item_stats).unwrap_or_default(),
            owned: *n,
            unique: it.is_some_and(|i| unique_type(&i.type_)),
        });
        if let Some(it) = it {
            for s in Slot::for_item_type(&it.type_) { slot_opts[*s as usize].push(idx); }
        }
    }
    let idx_of = |code: &str| cands.iter().position(|c| c.code == code);
    // Item vestido de tipo desconhecido/fora do catálogo: só pode ficar onde já está.
    let mut cur_pick: Pick = [None; 16];
    for (si, s) in Slot::ALL.iter().enumerate() {
        let c = current.get(*s);
        if c.is_empty() { continue; }
        let i = idx_of(c).expect("vestido sempre entra em cands");
        cur_pick[si] = Some(i);
        if !slot_opts[si].contains(&i) { slot_opts[si].push(i); }
    }

    let search = Search { cands, slot_opts, base: *base, hp_base, mob };
    let cur_out = search.eval(&cur_pick);

    // Semente gulosa: parte do atual e, slot a slot, fica com a opção estritamente melhor.
    let mut pick = cur_pick;
    let mut best = cur_out;
    for si in 0..Slot::ALL.len() {
        for o in search.opts(si) {
            let mut t = pick;
            t[si] = o;
            search.try_improve(&mut pick, &mut best, t);
        }
    }
    // Hill-climb: movimentos de 1 slot e de PARES de slots (captura trocas que só valem
    // juntas, ex.: mover um anel e pôr outro) até não haver melhoria.
    // PERF: O(slots² × opções²) avaliações por rodada; ok (bot limitado por cooldown).
    for _ in 0..MAX_ROUNDS {
        let mut improved = false;
        for a in 0..Slot::ALL.len() {
            for oa in search.opts(a) {
                let mut t = pick;
                t[a] = oa;
                improved |= search.try_improve(&mut pick, &mut best, t);
                for b in (a + 1)..Slot::ALL.len() {
                    for ob in search.opts(b) {
                        let mut t2 = t;
                        t2[b] = ob;
                        improved |= search.try_improve(&mut pick, &mut best, t2);
                    }
                }
            }
        }
        if !improved { break; }
    }

    let cur_max_hp = search.stats(&cur_pick).max_hp;
    let best_max_hp = search.stats(&pick).max_hp;
    if pick == cur_pick || !better_by_margin(&best, best_max_hp, &cur_out, cur_max_hp) {
        return (current.clone(), cur_out.out);
    }
    align_groups(&mut pick, &cur_pick);
    (materialize(&search, &pick, current), best.out)
}

// Dentro de um grupo (anéis, artifacts, utilities) os stats somam igual em qualquer slot;
// mantém cada item já vestido no MESMO slot para o plano não mover itens à toa (e não
// precisar de um item "liberado" de outro slot — ver plan_swap).
fn align_groups(pick: &mut Pick, cur: &Pick) {
    let groups: [&[Slot]; 3] = [
        &[Slot::Ring1, Slot::Ring2],
        &[Slot::Artifact1, Slot::Artifact2, Slot::Artifact3],
        &[Slot::Utility1, Slot::Utility2],
    ];
    for g in groups {
        let idx: Vec<usize> = g.iter().map(|s| *s as usize).collect();
        let mut pending: Vec<Option<usize>> = idx.iter().map(|i| pick[*i]).collect();
        let mut out: Vec<Option<Option<usize>>> = vec![None; idx.len()];
        // 1º: itens do alvo que já estão vestidos num slot do grupo ficam lá.
        for (k, si) in idx.iter().enumerate() {
            if cur[*si].is_some()
                && let Some(p) = pending.iter().position(|x| *x == cur[*si])
            {
                out[k] = Some(pending.remove(p));
            }
        }
        // 2º: o resto ocupa os slots livres na ordem.
        let mut rest = pending.into_iter();
        for (k, si) in idx.iter().enumerate() {
            pick[*si] = out[k].unwrap_or_else(|| rest.next().flatten());
        }
    }
}

// Pick → Loadout. Utility nova leva toda a posse (até a pilha máxima); a mesma utility que
// já está no slot mantém a quantidade atual (sem "top-up" que geraria ação extra).
fn materialize(search: &Search, pick: &Pick, current: &Loadout) -> Loadout {
    let mut l = Loadout::default();
    for (si, s) in Slot::ALL.iter().enumerate() {
        let Some(i) = pick[si] else { continue };
        let c = &search.cands[i];
        l.set(*s, c.code.to_string());
        let qty = if c.code == current.get(*s) { worn_qty(current, *s) } else { c.owned.min(UTILITY_MAX_QTY) };
        match s {
            Slot::Utility1 => l.utility1_qty = qty,
            Slot::Utility2 => l.utility2_qty = qty,
            _ => {}
        }
    }
    l
}

// Alvo de luta escolhido pelo gear POTENCIAL (o melhor que o pool permite), com o loadout
// que o vence. `loadout == current` quando o gear atual já é o melhor (pela histerese).
#[derive(Debug, Clone, PartialEq)]
pub struct PotentialTarget {
    pub code: String,
    pub tile: (i32, i32),
    pub loadout: Loadout,
    pub outcome: Outcome,
}

// HP máximo de um loadout: HP sem gear + `hp` dos itens (mesma conta de Search::stats).
fn loadout_max_hp(k: &Knowledge, hp_base: i32, l: &Loadout) -> i32 {
    let gear_hp: i32 = Slot::ALL.iter().filter_map(|s| k.item(l.get(*s))).map(|it| item_stats(it).hp).sum();
    (hp_base + gear_hp).max(1)
}

// Stats de combate de um Loadout já materializado, a HP CHEIO (mesma conta de Search::stats:
// `base.hp` ignorado, HP sem gear vem de `hp_base`). Alimenta o Monte Carlo do alvo potencial.
// PERF: 16 lookups no catálogo + item_stats (aloca 1 Vec por item); 1x por candidato que já
// passou no valor esperado — cold path. Pública: o modelo de custo (planner) roda o mesmo
// Monte Carlo sobre o loadout que best_loadout escolheu.
pub fn loadout_stats(k: &Knowledge, base: &GearStats, hp_base: i32, l: &Loadout) -> CombatStats {
    let g = Slot::ALL.iter().filter_map(|s| k.item(l.get(*s))).fold(GearStats::default(), |acc, it| acc + item_stats(it));
    let t = *base + g;
    let max_hp = (hp_base + g.hp).max(1);
    // Antídoto equipado: o efeito vem do item, os usos da quantidade no slot. Só conta depois
    // de provado: antes disso a previsão ignora a ajuda (conservador).
    let proven = k.effects().status(CombatEffect::Antipoison) == Status::Trusted;
    let (antipoison, antipoison_uses) = [(Slot::Utility1, l.utility1_qty), (Slot::Utility2, l.utility2_qty)]
        .into_iter()
        .filter(|_| proven)
        .filter(|(_, qty)| *qty > 0)
        .find_map(|(slot, qty)| {
            let e = k.item(l.get(slot))?.effects.iter().find(|e| e.code == "antipoison")?;
            Some((e.value, qty))
        })
        .unwrap_or((0, 0));
    CombatStats {
        attack: t.attack, res: t.res, hp: max_hp, dmg: t.dmg, dmg_el: t.dmg_el,
        crit: t.crit, initiative: t.initiative, max_hp, antipoison, antipoison_uses,
    }
}

// Vitória com margem: mesma regra de Knowledge::best_fightable (SAFE_FINAL_HP_FRAC), mas
// medida a HP CHEIO do loadout candidato (o gate de HP atual é do Fight, no L1).
fn safe_win(k: &Knowledge, hp_base: i32, l: &Loadout, out: &Outcome) -> bool {
    is_safe(out, loadout_max_hp(k, hp_base, l))
}

// Escolha de alvo pelo gear potencial (sem estado; recalculada a cada tick):
// 1º o monstro da task, se vencível com margem usando o melhor loadout do pool; senão o de
// MAIOR nível vencível (empate → mais perto), como `fight_target`/`best_fightable` — só que
// cada monstro é avaliado com o seu melhor loadout, não com o gear vestido.
// `base` = stats sem gear (Character::base_stats); `base.hp` é o HP máximo sem gear.
// PERF: até 1 best_loadout por monstro (milhares de estimate_fight cada), mas para no 1º
// vencível na ordem de prioridade (níveis altos primeiro). Pior caso (nada vencível):
// O(monstros × busca) ≈ dezenas de ms por tick — irrelevante frente ao cooldown (ADR-0004);
// se pesar, dá para cachear por (pool, loadout) já que ambos mudam raramente.
pub fn potential_target(
    k: &Knowledge, base: &GearStats, current: &Loadout, pool: &GearPool,
    task_monster: Option<&str>, pos: (i32, i32),
) -> Option<PotentialTarget> {
    potential_target_excluding(k, base, current, pool, task_monster, pos, &[])
}

// Como `potential_target`, mas pula o monstro cujo MELHOR loadout tem assinatura registrada em
// `lost` (code, gear_signature): já perdemos com exatamente esse equipamento. Comparar a
// assinatura do loadout PROPOSTO (não a do vestido) deixa o monstro elegível enquanto a
// busca achar outro loadout (a troca muda a assinatura); se o melhor é o que já perdeu,
// sai — sem laço de EquipLoadout atrás de um monstro que não vencemos.
pub fn potential_target_excluding(
    k: &Knowledge, base: &GearStats, current: &Loadout, pool: &GearPool,
    task_monster: Option<&str>, pos: (i32, i32), lost: &[(String, u64)],
) -> Option<PotentialTarget> {
    let hp_base = base.hp;
    let eval = |mob: &Monster, tile: (i32, i32)| {
        let (loadout, outcome) = best_loadout(k, base, hp_base, current, pool, mob);
        if !lost.is_empty() {
            let sig = crate::gear::gear_signature(&loadout);
            if lost.iter().any(|(c, s)| *c == mob.code && *s == sig) { return None; }
        }
        // Gate barato (valor esperado) antes; Monte Carlo + efeitos (fight_accepted) só se passou.
        (safe_win(k, hp_base, &loadout, &outcome)
            && crate::world::knowledge::fight_accepted(k, &loadout_stats(k, base, hp_base, &loadout), mob))
            .then(|| PotentialTarget { code: mob.code.clone(), tile, loadout, outcome })
    };
    if let Some(code) = task_monster
        && let (Some(mob), Some(tile)) = (k.monster(code), k.nearest_monster_tile(code, pos))
        && let Some(t) = eval(mob, tile)
    {
        return Some(t);
    }
    k.monsters_by_priority(pos).into_iter().find_map(|(mob, tile)| eval(mob, tile))
}

// ---- AcquireGear: qual gear vale a pena FABRICAR agora (cadeia de qualquer profundidade) ----

// Item de gear a perseguir, o ganho simulado que ele traz (escala do score na L1) e o
// esforço total (cadeia + treino) que justificou a escolha.
// `blocked_by` = 1ª lacuna de skill da cadeia em ordem estável (skill, nível); `train` = o
// plano de treino dessa lacuna (None ⇔ blocked_by None). A Task 5 transforma isso em
// candidatos Train/Gather/Craft/Withdraw.
#[derive(Debug, Clone, PartialEq)]
pub struct GearGoal {
    pub item: String,
    pub gain: f64,
    pub effort: f64,
    pub blocked_by: Option<(String, i32)>,
    pub train: Option<TrainPlan>,
}

// Entradas "tipo estado" de best_gear_goal (evita 11 parâmetros soltos).
pub struct GearCtx<'a> {
    pub base: &'a GearStats,      // stats sem gear; base.hp = HP máximo sem gear
    pub current: &'a Loadout,     // gear vestido agora
    pub pool: &'a GearPool,       // gear possuída (vestido + inventário + banco)
    pub target: Option<&'a PotentialTarget>, // alvo do EquipLoadout (None = nada vencível)
    pub level: i32,
    pub skills: &'a Skills,
    pub skill_xp: &'a SkillXp,    // XP atual por skill (custo do treino das lacunas)
    pub inventory: &'a [InventorySlot],
    pub bank: &'a [ItemStack],    // estoque do banco que o resolvedor desconta da cadeia
    pub pos: (i32, i32),
    pub skip: &'a [String], // metas de gear que falharam ao vivo (live_loop): fora da escolha
    // Mercado (snapshot + ouro + gasto do dia): o resolvedor compara fabricar × comprar em cada
    // nó da cadeia, e o esforço da meta cai quando comprar vence. None = slice 3 exata.
    pub market: Option<&'a MarketCtx<'a>>,
    // O que o personagem sabe caçar (vazia = nenhuma peça depende de luta).
    pub hunts: &'a HuntTable,
}

// Teto de esforço de uma meta de gear, em AÇÕES esperadas (coletas + crafts + TREINO). Com
// cooldown típico de ~25–30 s por ação, 150 ações ≈ 1 h de jogo: o quanto um upgrade de gear
// vale antes de ser melhor simplesmente lutar/coletar pelo XP. Acima disso o item não vira
// meta (evita "2 gemas 1-em-500" = ~1000 coletas, ou treinar 20 níveis por uma espada).
pub const GEAR_MAX_EFFORT_ACTIONS: f64 = 150.0;

// Posição fixa passada a best_training só para ele escolher um tile: a ESCOLHA da meta não
// pode variar com a posição do personagem (classe de bug flip-flop da slice 2). O tile real
// do treino é escolhido de novo, com o `pos` verdadeiro, por quem executa (Task 5).
const TRAIN_PROBE_POS: (i32, i32) = (0, 0);

// Custo total de obter 1 unidade de um item de gear.
#[derive(Debug, Clone, PartialEq)]
pub struct ChainEffort {
    pub effort: f64,
    pub blocked_by: Option<(String, i32)>,
    pub train: Option<TrainPlan>,
}

// Esforço esperado (ações) para obter 1 `item` a partir do estoque (inventário + banco):
// cadeia inteira do resolvedor (coletas + 1 por craft, qualquer profundidade; saques não
// contam) + as ações de TREINO de cada lacuna de skill da cadeia (best_training rumo ao nível
// exigido). None se a cadeia é inresolvível (esforço infinito) ou alguma lacuna não tem
// treino possível / tem custo infinito.
// Independe da posição: fontes por eficiência (resolvedor) e treino com TRAIN_PROBE_POS.
// Limitação v1: cada lacuna é treinada a partir dos níveis ATUAIS, independente das outras
// (treinar mining para uma lacuna não barateia outra lacuna de mining — o resolvedor já
// agrega o maior nível por skill, então isso só importa entre skills diferentes, que não
// interagem). O deslocamento não entra (pequeno frente às coletas).
// PERF: 1 resolve (O(nós × recursos)) + 1 best_training por lacuna (O(receitas × resolve)).
// Por item candidato, por tick — dezenas de itens no máximo depois dos filtros baratos.
pub fn chain_effort(k: &Knowledge, skills: &Skills, xp: &SkillXp, owned: &Owned, item: &str) -> Option<ChainEffort> {
    chain_effort_cached(k, skills, xp, owned, item, None, &mut TrainCache::new(), &HuntTable::new())
}

// Plano de treino por SKILL (a atividade de best_training independe do nível-alvo; só
// `actions_to_target` muda, e training::retarget o recalcula). None = skill sem treino possível.
type TrainCache = BTreeMap<String, Option<TrainPlan>>;

// chain_effort com o cache de treino compartilhado entre os candidatos de best_gear_goal.
// PERF: sem o cache, best_gear_goal rodava best_training (O(receitas × resolve)) por candidato
// × lacuna — ~1e4 resolves por tick; com ele, 1 best_training por skill por tick.
// `market`: com Some, o resolvedor pode trocar nós da cadeia por compra (esforço menor e, se a
// compra cobre o nó com lacuna de skill, sem o treino dela). A escolha continua independente
// da posição: o esforço de compra é 1 ação + ouro/GOLD_PER_ACTION, sem deslocamento.
// Agrupar os argumentos num struct seria uma refatoração à parte.
#[allow(clippy::too_many_arguments)]
fn chain_effort_cached(k: &Knowledge, skills: &Skills, xp: &SkillXp, owned: &Owned, item: &str, market: Option<&MarketCtx>, cache: &mut TrainCache, hunts: &HuntTable) -> Option<ChainEffort> {
    let res = resolve_hunting(k, skills, owned, item, 1, market, hunts);
    if !res.effort.is_finite() || matches!(res.next, Need::Unresolvable) { return None; }
    let mut gaps = res.needs_skills;
    // Ordem estável (skill, nível): blocked_by não depende da ordem da DFS do resolvedor.
    gaps.sort();
    let mut effort = res.effort;
    let mut first: Option<((String, i32), TrainPlan)> = None;
    for (skill, level) in gaps {
        let cached = cache.entry(skill.clone())
            .or_insert_with(|| best_training_hunting(k, skills, xp, &skill, level, owned.inventory, owned.bank, TRAIN_PROBE_POS, hunts));
        let plan = retarget(cached.as_ref()?, skills, xp, level);
        if !plan.actions_to_target.is_finite() { return None; }
        effort += plan.actions_to_target;
        if first.is_none() { first = Some(((skill, level), plan)); }
    }
    let (blocked_by, train) = match first {
        Some((b, t)) => (Some(b), Some(t)),
        None => (None, None),
    };
    Some(ChainEffort { effort, blocked_by, train })
}

// Ganho de destravar um monstro (derrota/vitória apertada → vitória com margem). Domina os
// ganhos de margem, que são frações do HP máximo e ficam limitados a MAX_MARGIN_GAIN.
const UNLOCK_GAIN: f64 = 1.0;
const MAX_MARGIN_GAIN: f64 = 0.9;
// Peso de cada turno a menos (desempate fino quando o HP final não muda).
const TURN_GAIN: f64 = 0.01;

// Ganho de acrescentar `code` ao pool contra `mob`, dado o melhor do pool SEM ele
// (`base_l`/`base_o`). 0 se o melhor loadout com o item nem o usa ou se a melhora não
// passa da histerese (better_by_margin) — evita fabricar por ganho irrisório.
fn gain_vs(k: &Knowledge, ctx: &GearCtx, mob: &Monster, base_l: &Loadout, base_o: &Outcome, pool_x: &GearPool, code: &str) -> f64 {
    let hp_base = ctx.base.hp;
    let (l, o) = best_loadout(k, ctx.base, hp_base, ctx.current, pool_x, mob);
    if !Slot::ALL.iter().any(|s| l.get(*s) == code) { return 0.0; }
    if safe_win(k, hp_base, &l, &o) && !safe_win(k, hp_base, base_l, base_o) { return UNLOCK_GAIN; }
    let max_hp = loadout_max_hp(k, hp_base, base_l);
    let score = |l: &Loadout, out: Outcome| Score {
        out,
        progress: if out.win { 1.0 } else { fight_progress(&loadout_stats(k, ctx.base, hp_base, l), mob) },
    };
    let (new, old) = (score(&l, o), score(base_l, *base_o));
    if !better_by_margin(&new, loadout_max_hp(k, hp_base, &l), &old, max_hp) { return 0.0; }
    let dhp = (o.hp_final - base_o.hp_final).max(0) as f64 / max_hp as f64;
    let dturns = (base_o.turns - o.turns).max(0) as f64 * TURN_GAIN;
    // Partindo de uma derrota, o que se ganha é progresso rumo à vitória.
    let dprogress = if base_o.win { 0.0 } else { (new.progress - old.progress).max(0.0) };
    (dhp + dturns + dprogress).min(MAX_MARGIN_GAIN)
}

// Melhor gear a fabricar agora. Candidatos: itens com slot, nível ≤ personagem, equipáveis
// com as skills atuais, NÃO possuídos (vestido/inventário/banco), fora do skip-list (falhou
// ao vivo), com receita, e esforço total (`chain_effort`: cadeia de qualquer profundidade +
// treino das lacunas de skill) ≤ GEAR_MAX_EFFORT_ACTIONS. A skill de craft abaixo da receita
// e ingredientes não-crus NÃO excluem mais (slice 3): o resolvedor e o treino os custeiam.
// Avaliação: o pool + o item contra (a) o monstro do NÍVEL do alvo atual do EquipLoadout
// (melhora de margem) e (b) o "próximo degrau" — o de menor nível ACIMA dele (ou o de menor
// nível, se nada é vencível): destravá-lo vale UNLOCK_GAIN. gain = soma dos dois.
// Estabilidade: NADA na escolha depende de `pos` — monstros de mesmo nível desempatam pelo
// CÓDIGO (não pela distância, senão a meta alternaria conforme o bot anda entre mina e
// árvore), o custo usa a fonte mais eficiente, não a mais próxima, e o treino é avaliado numa
// posição fixa (TRAIN_PROBE_POS). O nível do alvo atual também independe da posição.
// Escolha: maior gain / max(esforço, 1); empate → menor código (lista ordenada; nada depende
// da ordem do HashMap).
// PERF: filtros baratos primeiro (slot, nível, equipável, posse, skip, receita: O(1) cada),
// depois chain_effort (resolve + best_training por lacuna) e por fim até 2 best_loadout por
// item que passou (milhares de estimate_fight cada) — o mais caro só para quem sobreviveu.
// Roda 1x por tick (decide() reusa o resultado no score, ver utility::TickCache): dezenas de
// ms no pior caso — irrelevante frente ao cooldown (ADR-0004); se pesar, cachear por (pool,
// loadout, skills, estoque), que mudam raramente.
pub fn best_gear_goal(k: &Knowledge, ctx: &GearCtx) -> Option<GearGoal> {
    gear_goal_core(k, ctx, None)
}

/// Como `best_gear_goal`, mas o ganho é medido SÓ contra `mob` (não contra o alvo atual e o
/// degrau seguinte): serve para precificar o gear que vence um monstro específico.
pub fn best_gear_goal_against(k: &Knowledge, ctx: &GearCtx, mob: &Monster) -> Option<GearGoal> {
    gear_goal_core(k, ctx, Some(mob))
}

fn gear_goal_core(k: &Knowledge, ctx: &GearCtx, only: Option<&Monster>) -> Option<GearGoal> {
    let owned = |code: &str| {
        ctx.pool.items.iter().any(|(c, q, _)| c == code && *q > 0) || Slot::ALL.iter().any(|s| ctx.current.get(*s) == code)
    };
    let stock = Owned { inventory: ctx.inventory, bank: ctx.bank };
    let mut train_cache = TrainCache::new();
    // Gear comum tem teto curto; o de uma conquista vale até o limite de treino do planejador.
    let cap = match only {
        None => GEAR_MAX_EFFORT_ACTIONS,
        Some(_) => crate::planner::cost::TRAINING_BOUND_SECONDS / crate::planner::cost::SecondsPerAction::V1.gather,
    };
    let mut cands: Vec<(&crate::world::models::Item, ChainEffort)> = k.items()
        .filter(|it| !Slot::for_item_type(&it.type_).is_empty()
            && it.craft.is_some()
            // Para vencer um monstro específico só vale equipamento durável.
            && !(only.is_some() && is_consumable(k, &it.code))
            && it.level <= ctx.level
            && it.equippable(ctx.level, ctx.skills)
            && !owned(&it.code)
            && !ctx.skip.contains(&it.code))
        .filter_map(|it| {
            let c = chain_effort_cached(k, ctx.skills, ctx.skill_xp, &stock, &it.code, ctx.market, &mut train_cache, ctx.hunts)?;
            (c.effort <= cap).then_some((it, c))
        })
        .collect();
    if cands.is_empty() { return None; }
    cands.sort_by(|a, b| a.0.code.cmp(&b.0.code));

    // Monstros avaliados, escolhidos por (nível, código) — nunca pela posição. O `pos` aqui
    // só alimenta monsters_by_priority, cujo CONJUNTO (monstros com stats e tile) não depende
    // dele; a ordem por distância é descartada.
    let hp_base = ctx.base.hp;
    let mut evals: Vec<(&Monster, Loadout, Outcome)> = Vec::with_capacity(2);
    if let Some(m) = only {
        let (l, o) = best_loadout(k, ctx.base, hp_base, ctx.current, ctx.pool, m);
        evals.push((m, l, o));
    } else {
        let known: Vec<&Monster> = k.monsters_by_priority(ctx.pos).into_iter().map(|(m, _)| m).collect();
        let first_at = |lv: i32| known.iter().filter(|m| m.level == lv).min_by(|a, b| a.code.cmp(&b.code)).copied();
        let floor = ctx.target.and_then(|t| k.monster(&t.code)).map(|m| m.level);
        let step_lvl = known.iter().map(|m| m.level).filter(|l| floor.is_none_or(|f| *l > f)).min();
        for m in [floor.and_then(first_at), step_lvl.and_then(first_at)].into_iter().flatten() {
            let (l, o) = best_loadout(k, ctx.base, hp_base, ctx.current, ctx.pool, m);
            evals.push((m, l, o));
        }
    }
    if evals.is_empty() { return None; }

    let mut best: Option<(f64, GearGoal)> = None;
    for (it, c) in cands {
        // PERF: clona o pool (dezenas de linhas) por candidato; ruído perto da busca.
        let mut pool_x = ctx.pool.clone();
        pool_x.items.push((it.code.clone(), 1, Source::Inventory));
        let gain: f64 = evals.iter().map(|(m, l, o)| gain_vs(k, ctx, m, l, o, &pool_x, &it.code)).sum();
        if gain <= 0.0 { continue; }
        let ratio = gain / c.effort.max(1.0);
        // Estritamente maior: empate mantém o de menor código (lista já ordenada).
        if best.as_ref().is_none_or(|(r, _)| ratio > *r) {
            // PERF: move (não clona) o TrainPlan do candidato para a meta.
            best = Some((ratio, GearGoal { item: it.code.clone(), gain, effort: c.effort, blocked_by: c.blocked_by, train: c.train }));
        }
    }
    best.map(|(_, g)| g)
}

// ---- gear_plan: o que conseguir para vencer UM monstro ----

/// Teto de peças de um plano de gear (um por slot é o máximo útil; sobra folga para anéis).
pub const GEAR_PLAN_MAX_ITEMS: usize = 12;

/// Peças a conseguir (na ordem) e o esforço total em ações (cadeia + treino de cada peça).
#[derive(Debug, Clone, PartialEq)]
pub struct GearPlan {
    pub items: Vec<String>,
    pub actions: f64,
}

/// O recorte de um personagem que `gear_plan` precisa (os mesmos campos do `GearCtx`).
pub struct GearPlanInput<'a> {
    pub base: &'a GearStats,
    pub current: &'a Loadout,
    pub pool: &'a GearPool,
    pub level: i32,
    pub skills: &'a Skills,
    pub skill_xp: &'a SkillXp,
    pub inventory: &'a [InventorySlot],
    pub bank: &'a [ItemStack],
}

// Consumível de slot utility: gasto nas lutas, não é equipamento.
fn is_consumable(k: &Knowledge, code: &str) -> bool {
    k.item(code).is_some_and(|i| Slot::for_item_type(&i.type_).contains(&Slot::Utility1))
}

// O pool e o loadout só com equipamento durável (sem poções).
// PERF: clona o pool (dezenas de linhas) e o loadout; roda onde já há um best_loadout, bem mais caro.
fn durable(k: &Knowledge, current: &Loadout, pool: &GearPool) -> (Loadout, GearPool) {
    let mut loadout = current.clone();
    for slot in [Slot::Utility1, Slot::Utility2] {
        loadout.set(slot, String::new());
    }
    loadout.utility1_qty = 0;
    loadout.utility2_qty = 0;
    let mut kept = pool.clone();
    kept.items.retain(|(code, _, _)| !is_consumable(k, code));
    (loadout, kept)
}

/// O que se possui já tem um loadout DURÁVEL (sem contar poções) que passa a régua normal contra
/// `mob`?
// PERF: um best_loadout + Monte Carlo; microssegundos a poucos milissegundos.
pub fn pool_beats(k: &Knowledge, base: &GearStats, current: &Loadout, pool: &GearPool, mob: &Monster) -> bool {
    let hp_base = base.hp;
    let (current, pool) = durable(k, current, pool);
    let (lo, out) = best_loadout(k, base, hp_base, &current, &pool, mob);
    safe_win(k, hp_base, &lo, &out)
        && crate::world::knowledge::fight_accepted(k, &loadout_stats(k, base, hp_base, &lo), mob)
}

/// O que este personagem sabe caçar agora: para cada material de receita que cai de monstro, o
/// mais barato entre os que ele vence pela régua normal com o que POSSUI (nunca um banido).
// PERF: um pool_beats por monstro com drop útil (~30), milissegundos cada; o chamador calcula
// 1x por tick ou por refresh. Se pesar, pular os muito acima do nível.
pub fn hunt_table(
    k: &Knowledge, base: &GearStats, current: &Loadout, pool: &GearPool, banned: &dyn Fn(&str) -> bool,
) -> HuntTable {
    let used: std::collections::HashSet<&str> = k.items()
        .filter_map(|i| i.craft.as_ref())
        .flat_map(|c| c.items.iter().map(|x| x.code.as_str()))
        .collect();
    let mut mobs: Vec<&Monster> = k.monsters()
        .filter(|m| !banned(&m.code) && !k.monster_tiles(&m.code).is_empty() && k.allows(m))
        .filter(|m| m.drops.iter().any(|d| used.contains(d.code.as_str())))
        .collect();
    mobs.sort_by(|a, b| a.code.cmp(&b.code));
    let mut table = HuntTable::new();
    for mob in mobs {
        if !pool_beats(k, base, current, pool, mob) {
            continue;
        }
        for d in &mob.drops {
            let average = (d.min_quantity.max(0) + d.max_quantity.max(0)) as f64 / 2.0;
            if d.rate <= 0 || average <= 0.0 || !used.contains(d.code.as_str()) {
                continue;
            }
            let actions_per_unit = d.rate as f64 / average * HUNT_ACTIONS_PER_KILL;
            if table.get(&d.code).is_none_or(|h| actions_per_unit < h.actions_per_unit) {
                table.insert(d.code.clone(), Hunt { monster: mob.code.clone(), actions_per_unit });
            }
        }
    }
    table
}

/// Some(plano) quando um loadout alcançável por fabricação passa a régua normal contra `mob`
/// (plano vazio, esforço 0, se o que já se tem basta); None quando nenhum passa, ou o preço
/// estoura o teto do planejador. Guloso e determinístico: repete a melhor peça contra `mob`
/// (ganho por esforço) até a régua passar.
// PERF: cada volta custa um best_gear_goal (milhares de estimate_fight por candidato); no
// máximo GEAR_PLAN_MAX_ITEMS voltas, e o chamador guarda o resultado por (personagem, monstro).
pub fn gear_plan(k: &Knowledge, input: &GearPlanInput, mob: &Monster) -> Option<GearPlan> {
    let seconds_per_action = crate::planner::cost::SecondsPerAction::V1.gather;
    let skip: Vec<String> = Vec::new();
    // Um plano que dependesse de poção deixaria de vencer depois de poucas lutas.
    let (current, mut pool) = durable(k, input.current, input.pool);
    let mut items: Vec<String> = Vec::new();
    let mut actions = 0.0;
    loop {
        if pool_beats(k, input.base, &current, &pool, mob) {
            return Some(GearPlan { items, actions });
        }
        if items.len() >= GEAR_PLAN_MAX_ITEMS {
            return None;
        }
        // Cada peça nova pode abrir monstros mais fortes (e os materiais deles).
        let hunts = hunt_table(k, input.base, &current, &pool, &|_| false);
        let ctx = GearCtx {
            hunts: &hunts, base: input.base, current: &current, pool: &pool, target: None, level: input.level,
            skills: input.skills, skill_xp: input.skill_xp, inventory: input.inventory, bank: input.bank,
            pos: (0, 0), skip: &skip, market: None,
        };
        let goal = best_gear_goal_against(k, &ctx, mob)?;
        actions += goal.effort;
        if actions * seconds_per_action > crate::planner::cost::TRAINING_BOUND_SECONDS {
            return None;
        }
        pool.items.push((goal.item.clone(), 1, Source::Inventory));
        items.push(goal.item);
    }
}

// Diferença atual → alvo em ações. Fontes: inventário primeiro, depois banco (vira saque).
// Itens vestidos em OUTRO slot não contam como disponíveis (conservador: dependeria da ordem
// de execução); `best_loadout` alinha grupos para isso não ocorrer. Item sem posse
// suficiente → o equip é pulado (slot fica como está), nunca pedido.
pub fn plan_swap(current: &Loadout, target: &Loadout, pool: &GearPool) -> LoadoutPlan {
    let mut plan = LoadoutPlan::default();
    // Estoque consumível por código: (inventário, banco).
    let mut stock: BTreeMap<&str, (i32, i32)> = BTreeMap::new();
    for s in Slot::ALL {
        let tgt = target.get(s);
        if !tgt.is_empty() {
            stock.entry(tgt).or_insert_with(|| (pool.qty(tgt, Source::Inventory), pool.qty(tgt, Source::Bank)));
        }
    }
    for s in Slot::ALL {
        let (cur, tgt) = (current.get(s), target.get(s));
        if cur == tgt { continue; }
        if tgt.is_empty() {
            plan.unequip.push(s);
            continue;
        }
        let want = worn_qty(target, s);
        let st = stock.get_mut(tgt).expect("estoque pré-carregado");
        let q = want.min(st.0 + st.1);
        if q <= 0 { continue; }
        let from_inv = q.min(st.0);
        let from_bank = q - from_inv;
        st.0 -= from_inv;
        st.1 -= from_bank;
        if from_bank > 0 {
            match plan.withdraw.iter_mut().find(|(c, _)| c == tgt) {
                Some(w) => w.1 += from_bank,
                None => plan.withdraw.push((tgt.to_string(), from_bank)),
            }
        }
        plan.equip.push((s, tgt.to_string(), q));
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gear::Condition;
    use crate::models::InventorySlot;
    use crate::world::models::{Effect, Item};
    use crate::world::resolver::Owned;
    use crate::world::skills::SkillXp;

    const HP_BASE: i32 = 100;

    fn item(code: &str, ty: &str, effects: &[(&str, i32)], conditions: Vec<Condition>) -> Item {
        Item {
            code: code.into(), name: code.into(), level: 1, type_: ty.into(), subtype: String::new(),
            craft: None,
            effects: effects.iter().map(|(c, v)| Effect { code: (*c).into(), value: *v }).collect(),
            conditions,
        }
    }

    fn gear(code: &str, ty: &str, effects: &[(&str, i32)]) -> Item { item(code, ty, effects, vec![]) }

    fn cond(code: &str, operator: &str, value: i32) -> Condition {
        Condition { code: code.into(), operator: operator.into(), value }
    }

    // Monstro só com ataque earth e resistências dadas [fire, earth, water, air].
    fn mob(hp: i32, attack_earth: i32, res: [i32; 4]) -> Monster {
        Monster {
            code: "mob".into(), name: "mob".into(), level: 1, hp,
            attack_fire: 0, attack_earth, attack_water: 0, attack_air: 0,
            res_fire: res[0], res_earth: res[1], res_water: res[2], res_air: res[3],
            min_gold: 0, max_gold: 0, drops: vec![], critical_strike: 0, initiative: 0, effects: vec![],
        }
    }

    fn kn(items: Vec<Item>) -> Knowledge { Knowledge::build(vec![], vec![], vec![], items) }

    fn pool(entries: &[(&str, i32, Source)]) -> GearPool {
        GearPool { items: entries.iter().map(|(c, q, s)| ((*c).to_string(), *q, *s)).collect() }
    }

    fn count_in(l: &Loadout, slots: &[Slot], code: &str) -> usize {
        slots.iter().filter(|s| l.get(**s) == code).count()
    }

    const RINGS: [Slot; 2] = [Slot::Ring1, Slot::Ring2];
    const ARTIFACTS: [Slot; 3] = [Slot::Artifact1, Slot::Artifact2, Slot::Artifact3];

    #[test]
    fn picks_weapon_with_matching_element_against_resistant_mob() {
        let k = kn(vec![
            gear("fire_sword", "weapon", &[("attack_fire", 20)]),
            gear("earth_sword", "weapon", &[("attack_earth", 15)]),
        ]);
        let p = pool(&[("fire_sword", 1, Source::Inventory), ("earth_sword", 1, Source::Inventory)]);
        let m = mob(60, 5, [80, 0, 0, 0]);
        let (l, out) = best_loadout(&k, &GearStats::default(), HP_BASE, &Loadout::default(), &p, &m);
        assert_eq!(l.get(Slot::Weapon), "earth_sword");
        assert!(out.win);
    }

    #[test]
    fn respects_level_condition() {
        let k = kn(vec![
            item("high_sword", "weapon", &[("attack_earth", 50)], vec![cond("level", "gt", 9)]),
            gear("low_sword", "weapon", &[("attack_earth", 10)]),
            item("ach_ring", "ring", &[("attack_earth", 30)], vec![cond("some_ach", "achievement_unlocked", 0)]),
            item("weird_ring", "ring", &[("attack_earth", 30)], vec![cond("bogus_level", "gt", 0)]),
            item("skill_ring", "ring", &[("attack_earth", 2)], vec![cond("mining_level", "gt", 4)]),
            gear("copper_ore", "resource", &[]),
        ]);
        let inv = |slot: i32, code: &str| InventorySlot { slot, code: code.into(), quantity: 1 };
        let ch = Character {
            level: 5, mining_level: 5,
            inventory: vec![inv(0, "high_sword"), inv(1, "low_sword"), inv(2, "ach_ring"), inv(3, "copper_ore"),
                            inv(4, ""), inv(5, "weird_ring")],
            ..Default::default()
        };
        let bank = vec![ItemStack { code: "skill_ring".into(), quantity: 1 }];
        let p = build_pool(&k, &ch, &bank);
        let codes: Vec<&str> = p.items.iter().map(|(c, _, _)| c.as_str()).collect();
        assert!(codes.contains(&"low_sword"));
        assert!(codes.contains(&"skill_ring"));
        for banned in ["high_sword", "ach_ring", "weird_ring", "copper_ore", ""] {
            assert!(!codes.contains(&banned), "{banned} não deveria estar no pool");
        }
        let (l, _) = best_loadout(&k, &GearStats::default(), HP_BASE, &Loadout::default(), &p, &mob(60, 1, [0; 4]));
        assert_eq!(l.get(Slot::Weapon), "low_sword");
        assert_eq!(count_in(&l, &RINGS, "ach_ring") + count_in(&l, &RINGS, "weird_ring"), 0);
    }

    #[test]
    fn build_pool_counts_worn_items_with_utility_quantity() {
        let k = kn(vec![gear("potion", "utility", &[("hp", 10)]), gear("stick", "weapon", &[("attack_earth", 1)])]);
        let ch = Character {
            weapon_slot: "stick".into(), utility1_slot: "potion".into(), utility1_slot_quantity: 7,
            inventory: vec![InventorySlot { slot: 0, code: "potion".into(), quantity: 3 }],
            ..Default::default()
        };
        let p = build_pool(&k, &ch, &[]);
        assert!(p.items.contains(&("stick".to_string(), 1, Source::Worn)));
        assert!(p.items.contains(&("potion".to_string(), 7, Source::Worn)));
        assert!(p.items.contains(&("potion".to_string(), 3, Source::Inventory)));
    }

    #[test]
    fn does_not_use_same_artifact_twice() {
        let k = kn(vec![
            gear("lucky", "artifact", &[("attack_earth", 10)]),
            gear("meh", "artifact", &[("attack_earth", 2)]),
        ]);
        let p = pool(&[("lucky", 3, Source::Inventory), ("meh", 1, Source::Bank)]);
        let (l, out) = best_loadout(&k, &GearStats::default(), HP_BASE, &Loadout::default(), &p, &mob(100, 1, [0; 4]));
        assert!(out.win);
        assert_eq!(count_in(&l, &ARTIFACTS, "lucky"), 1);
        assert_eq!(count_in(&l, &ARTIFACTS, "meh"), 1);
    }

    #[test]
    fn ring_duplicate_only_with_two_copies() {
        let k = kn(vec![gear("r", "ring", &[("attack_earth", 10)])]);
        let m = mob(100, 1, [0; 4]);
        let (one, _) = best_loadout(&k, &GearStats::default(), HP_BASE, &Loadout::default(),
                                    &pool(&[("r", 1, Source::Inventory)]), &m);
        assert_eq!(count_in(&one, &RINGS, "r"), 1);
        // Uma cópia vestida + uma no banco = 2 → pode repetir.
        let mut cur = Loadout::default();
        cur.set(Slot::Ring1, "r".into());
        let (two, _) = best_loadout(&k, &GearStats::default(), HP_BASE, &cur,
                                    &pool(&[("r", 1, Source::Worn), ("r", 1, Source::Bank)]), &m);
        assert_eq!(count_in(&two, &RINGS, "r"), 2);
        assert_eq!(two.get(Slot::Ring1), "r");
    }

    #[test]
    fn unknown_code_in_pool_is_ignored() {
        let k = kn(vec![gear("earth_sword", "weapon", &[("attack_earth", 15)]), gear("copper_ore", "resource", &[])]);
        let p = pool(&[("ghost", 3, Source::Inventory), ("copper_ore", 5, Source::Inventory),
                       ("earth_sword", 1, Source::Bank), ("mystery_old", 1, Source::Worn)]);
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "mystery_old".into()); // vestido mas fora do catálogo
        let (l, out) = best_loadout(&k, &GearStats::default(), HP_BASE, &cur, &p, &mob(60, 1, [0; 4]));
        assert!(out.win);
        assert_eq!(l.get(Slot::Weapon), "earth_sword");
        for s in Slot::ALL {
            assert!(l.get(s) != "ghost" && l.get(s) != "copper_ore");
        }
        let plan = plan_swap(&cur, &l, &p);
        assert_eq!(plan.equip, vec![(Slot::Weapon, "earth_sword".to_string(), 1)]);
        assert_eq!(plan.withdraw, vec![("earth_sword".to_string(), 1)]);
    }

    #[test]
    fn hysteresis_keeps_current_when_gain_is_tiny() {
        let k = kn(vec![
            gear("sword_a", "weapon", &[("attack_earth", 10)]),
            gear("sword_b", "weapon", &[("attack_earth", 11)]), // mesmos 10 turnos que sword_a
            gear("cap", "helmet", &[("hp", 2)]),                // +2 HP = 2% < 5%
            gear("sword_c", "weapon", &[("attack_earth", 50)]),
        ]);
        let m = mob(100, 1, [0; 4]);
        let base = GearStats::default();
        let mut cur_a = Loadout::default();
        cur_a.set(Slot::Weapon, "sword_a".into());
        let p = pool(&[("sword_a", 1, Source::Worn), ("sword_b", 1, Source::Inventory), ("cap", 1, Source::Inventory)]);
        let (l, _) = best_loadout(&k, &base, HP_BASE, &cur_a, &p, &m);
        assert_eq!(l, cur_a, "ganho mínimo não justifica troca");

        // Sem flip-flop: partindo de sword_b, sword_a também não é melhor o bastante.
        let mut cur_b = Loadout::default();
        cur_b.set(Slot::Weapon, "sword_b".into());
        let p_b = pool(&[("sword_b", 1, Source::Worn), ("sword_a", 1, Source::Inventory)]);
        assert_eq!(best_loadout(&k, &base, HP_BASE, &cur_b, &p_b, &m).0, cur_b);

        // Controle positivo: ganho grande (10 → 2 turnos) troca.
        let p_c = pool(&[("sword_a", 1, Source::Worn), ("sword_c", 1, Source::Inventory)]);
        let (l, out) = best_loadout(&k, &base, HP_BASE, &cur_a, &p_c, &m);
        assert_eq!(l.get(Slot::Weapon), "sword_c");
        assert!(out.win);
    }

    #[test]
    fn swap_accepted_when_it_crosses_safe_win_threshold() {
        // Mob 100 HP / 22 earth; espada 20 earth → 5 golpes meus, 4 dele (eu ajo 1º).
        // Atual (só espada): 100 - 4×22 = 12 → vitória, mas abaixo de 15% (não "segura").
        // Com botas res_earth 5%: dano 21 → 100 - 4×21 = 16 → vitória SEGURA. Ganho de 4 HP
        // (< 5% de histerese), mas cruza o limiar: sem a troca o alvo nunca seria escolhido.
        let k = kn(vec![
            gear("sword", "weapon", &[("attack_earth", 20)]),
            gear("boots", "boots", &[("res_earth", 5)]),
        ]);
        let m = mob(100, 22, [0; 4]);
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "sword".into());
        let p = pool(&[("sword", 1, Source::Worn), ("boots", 1, Source::Inventory)]);
        let (l, out) = best_loadout(&k, &GearStats::default(), HP_BASE, &cur, &p, &m);
        assert_eq!(out.hp_final, 16);
        assert_eq!(l.get(Slot::Boots), "boots", "troca que torna a vitória segura deve ser aceita");
        // O alvo potencial agora é vencível com margem (antes: None, gear atual "bom o bastante").
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut tm = m.clone();
        tm.code = "wolf".into();
        use crate::world::models::{MapContent, MapInteractions, MapTile};
        let tile = MapTile { x: 1, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "monster".into(), code: "wolf".into() }) }, ..Default::default() };
        let kw = Knowledge::build(vec![], vec![tile], vec![tm], vec![
            gear("sword", "weapon", &[("attack_earth", 20)]),
            gear("boots", "boots", &[("res_earth", 5)]),
        ]);
        let t = potential_target(&kw, &base, &cur, &p, None, (0, 0)).expect("vencível com segurança usando as botas");
        assert_eq!(t.loadout.get(Slot::Boots), "boots");
    }

    #[test]
    fn plan_swap_withdraws_bank_items_and_unequips_replaced_slots() {
        let p = pool(&[
            ("old_sword", 1, Source::Worn), ("old_helm", 1, Source::Worn), ("new_sword", 1, Source::Bank),
            ("inv_ring", 1, Source::Inventory), ("potion", 2, Source::Inventory), ("potion", 3, Source::Bank),
        ]);
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "old_sword".into());
        cur.set(Slot::Helmet, "old_helm".into());
        let mut tgt = Loadout::default();
        tgt.set(Slot::Weapon, "new_sword".into()); // substituído: equip troca, sem unequip
        tgt.set(Slot::Ring1, "inv_ring".into());
        tgt.set(Slot::Utility1, "potion".into());
        tgt.utility1_qty = 5;
        let plan = plan_swap(&cur, &tgt, &p);
        assert_eq!(plan.unequip, vec![Slot::Helmet]); // esvaziado → unequip
        assert_eq!(plan.equip, vec![
            (Slot::Weapon, "new_sword".to_string(), 1),
            (Slot::Ring1, "inv_ring".to_string(), 1),
            (Slot::Utility1, "potion".to_string(), 5),
        ]);
        assert_eq!(plan.withdraw, vec![("new_sword".to_string(), 1), ("potion".to_string(), 3)]);
    }

    #[test]
    fn plan_swap_never_requires_unowned_item() {
        let p = pool(&[("r", 1, Source::Inventory), ("pot", 2, Source::Bank)]);
        let mut tgt = Loadout::default();
        tgt.set(Slot::Weapon, "ghost".into());
        tgt.set(Slot::Ring1, "r".into());
        tgt.set(Slot::Ring2, "r".into()); // só 1 cópia
        tgt.set(Slot::Utility2, "pot".into());
        tgt.utility2_qty = 10; // só 2 existem
        let plan = plan_swap(&Loadout::default(), &tgt, &p);
        assert_eq!(plan.equip, vec![(Slot::Ring1, "r".to_string(), 1), (Slot::Utility2, "pot".to_string(), 2)]);
        assert_eq!(plan.withdraw, vec![("pot".to_string(), 2)]);
        assert!(plan.unequip.is_empty());
    }

    #[test]
    fn utility_boost_effects_count_as_stats_restore_is_ignored() {
        let k = kn(vec![
            gear("boost_pot", "utility", &[("boost_attack_earth", 10)]),
            gear("heal_pot", "utility", &[("restore", 50)]),
        ]);
        let p = pool(&[("boost_pot", 5, Source::Inventory), ("heal_pot", 5, Source::Inventory)]);
        let (l, out) = best_loadout(&k, &GearStats::default(), HP_BASE, &Loadout::default(), &p, &mob(60, 1, [0; 4]));
        assert!(out.win);
        let utils = [Slot::Utility1, Slot::Utility2];
        assert_eq!(count_in(&l, &utils, "boost_pot"), 1);
        assert_eq!(count_in(&l, &utils, "heal_pot"), 0, "restore é ignorado no v1 → sem ganho, não equipa");
        assert_eq!(l.utility1_qty, 5);
    }

    #[test]
    fn plan_of_best_loadout_only_uses_owned_items() {
        // Propriedade: o plano gerado a partir de best_loadout nunca pede mais do que o pool tem.
        let k = kn(vec![
            gear("r", "ring", &[("attack_earth", 5)]),
            gear("a1", "artifact", &[("attack_earth", 4)]),
            gear("pot", "utility", &[("hp", 30)]),
            gear("w", "weapon", &[("attack_earth", 8)]),
        ]);
        let p = pool(&[("r", 3, Source::Bank), ("a1", 2, Source::Inventory), ("pot", 150, Source::Bank),
                       ("w", 1, Source::Inventory)]);
        let (l, out) = best_loadout(&k, &GearStats::default(), HP_BASE, &Loadout::default(), &p, &mob(100, 3, [0; 4]));
        assert!(out.win);
        assert_eq!(count_in(&l, &ARTIFACTS, "a1"), 1);
        assert_eq!(count_in(&l, &RINGS, "r"), 2);
        let plan = plan_swap(&Loadout::default(), &l, &p);
        let pot = plan.equip.iter().find(|(_, c, _)| c == "pot").expect("utility equipada");
        assert_eq!(pot.2, 100); // limite de pilha da utility
        for (code, q) in &plan.withdraw {
            let bank: i32 = p.items.iter().filter(|(c, _, s)| c == code && *s == Source::Bank).map(|e| e.1).sum();
            assert!(*q <= bank, "{code}: saque {q} > banco {bank}");
        }
    }

    // Mundo com tiles: chicken (nv 1) perto e wolf (nv 5) longe, ambos 5 earth.
    fn target_world(items: Vec<Item>) -> Knowledge {
        use crate::world::models::{MapContent, MapInteractions, MapTile};
        let tile = |x, y, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: "monster".into(), code: c.into() }) }, ..Default::default() };
        let mut chicken = mob(30, 5, [0; 4]);
        chicken.code = "chicken".into();
        let mut wolf = mob(100, 5, [0; 4]);
        wolf.code = "wolf".into();
        wolf.level = 5;
        Knowledge::build(vec![], vec![tile(1, 0, "chicken"), tile(9, 9, "wolf")], vec![chicken, wolf], items)
    }

    #[test]
    fn potential_target_picks_highest_level_beatable_with_owned_gear() {
        let k = target_world(vec![gear("stick", "weapon", &[("attack_earth", 4)]), gear("sword", "weapon", &[("attack_earth", 20)])]);
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        let only_stick = pool(&[("stick", 1, Source::Worn)]);
        let t = potential_target(&k, &base, &cur, &only_stick, None, (0, 0)).expect("chicken é vencível");
        assert_eq!((t.code.as_str(), t.tile), ("chicken", (1, 0)));
        assert_eq!(t.loadout, cur);
        let with_sword = pool(&[("stick", 1, Source::Worn), ("sword", 1, Source::Bank)]);
        let t = potential_target(&k, &base, &cur, &with_sword, None, (0, 0)).unwrap();
        assert_eq!((t.code.as_str(), t.tile), ("wolf", (9, 9)));
        assert_eq!(t.loadout.get(Slot::Weapon), "sword");
        // Monstro da task vencível com o gear potencial tem prioridade sobre o de maior nível.
        let t = potential_target(&k, &base, &cur, &with_sword, Some("chicken"), (0, 0)).unwrap();
        assert_eq!(t.code, "chicken");
        // Nada vencível nem com o melhor gear → None.
        let weak = GearStats { hp: 1, ..Default::default() };
        assert!(potential_target(&k, &weak, &Loadout::default(), &pool(&[]), None, (0, 0)).is_none());
    }

    #[test]
    fn potential_target_applies_monte_carlo_and_effects_gates() {
        use crate::world::models::{MapContent, MapInteractions, MapTile};
        let tile = |x, y, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: "monster".into(), code: c.into() }) }, ..Default::default() };
        // brute (nv 5): EV diz vitória segura com o machado (40 fogo, 50% crit → 50 esperado),
        // mas sem crítico são 3 golpes e ele mata em 2 (50/golpe em 100 HP): P ≈ 0.75.
        let mut brute = mob(100, 0, [0; 4]);
        brute.code = "brute".into();
        brute.level = 5;
        brute.attack_fire = 50;
        // vampire (nv 9): vitória trivial, mas tem lifesteal (efeito não simulado) → fora.
        let mut vamp = mob(10, 0, [0; 4]);
        vamp.code = "vampire".into();
        vamp.level = 9;
        vamp.effects = vec![Effect { code: "lifesteal".into(), value: 10 }];
        let mut chicken = mob(30, 0, [0; 4]);
        chicken.code = "chicken".into();
        let k = Knowledge::build(vec![], vec![tile(1, 0, "brute"), tile(2, 0, "vampire"), tile(3, 0, "chicken")],
            vec![brute, vamp, chicken], vec![gear("axe", "weapon", &[("attack_fire", 40), ("critical_strike", 50)])]);
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "axe".into());
        let p = pool(&[("axe", 1, Source::Worn)]);
        let t = potential_target(&k, &base, &cur, &p, Some("brute"), (0, 0)).expect("chicken passa");
        assert_eq!(t.code, "chicken");
        // Sem task: o de maior nível (vampire) e o brute caem; sobra o chicken.
        assert_eq!(potential_target(&k, &base, &cur, &p, None, (0, 0)).unwrap().code, "chicken");
    }

    // --- AcquireGear (Task 7) ---
    // Item de gear craftável: receita em `skill` nível `skill_lvl` com ingredientes `ings`.
    fn craftable(code: &str, ty: &str, effects: &[(&str, i32)], level: i32, skill: &str, skill_lvl: i32, ings: &[(&str, i32)]) -> Item {
        use crate::world::models::{CraftInfo, RecipeItem};
        let mut it = gear(code, ty, effects);
        it.level = level;
        it.craft = Some(CraftInfo {
            skill: skill.into(), level: skill_lvl, quantity: 1,
            items: ings.iter().map(|(c, q)| RecipeItem { code: (*c).into(), quantity: *q }).collect(),
        });
        it
    }

    // Mundo do target_world + mina de cobre (mining 1 → copper_ore) e workshop de armas.
    // Graveto (4 earth) vence só o chicken; espada de 20 earth destrava o wolf.
    fn goal_world(items: Vec<Item>) -> Knowledge { goal_world_with(items, vec![]) }

    // `extra`: drops adicionais da mina de cobre (ex.: gema rara 1-em-N).
    fn goal_world_with(mut items: Vec<Item>, extra: Vec<crate::world::models::DropRate>) -> Knowledge {
        use crate::world::models::{DropRate, MapContent, MapInteractions, MapTile, Resource};
        let mut drops = vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }];
        drops.extend(extra);
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mut chicken = mob(30, 5, [0; 4]);
        chicken.code = "chicken".into();
        let mut wolf = mob(100, 5, [0; 4]);
        wolf.code = "wolf".into();
        wolf.level = 5;
        items.push(gear("stick", "weapon", &[("attack_earth", 4)]));
        items.push(gear("copper_ore", "resource", &[]));
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1, drops }],
            vec![tile(1, 0, "monster", "chicken"), tile(9, 9, "monster", "wolf"),
                 tile(2, 0, "resource", "copper_rocks"), tile(4, 0, "workshop", "weaponcrafting")],
            vec![chicken, wolf], items,
        )
    }

    fn sword(code: &str, atk: i32, ore: i32) -> Item {
        craftable(code, "weapon", &[("attack_earth", atk)], 1, "weaponcrafting", 1, &[("copper_ore", ore)])
    }

    // Graveto vestido; resolve o alvo potencial como a L1 faz e pergunta pelo objetivo.
    fn goal_for(k: &Knowledge, p: &GearPool, level: i32, skills: &Skills, inventory: &[InventorySlot]) -> Option<GearGoal> {
        goal_at(k, p, level, skills, inventory, (0, 0), &[])
    }

    fn goal_at(k: &Knowledge, p: &GearPool, level: i32, skills: &Skills, inventory: &[InventorySlot], pos: (i32, i32), skip: &[String]) -> Option<GearGoal> {
        goal_full(k, p, level, skills, inventory, &[], pos, skip)
    }

    // Como goal_at, com banco explícito (o resolvedor enxerga o estoque do banco). XP de skill
    // zerado com max_xp 0 → best_training usa a curva do modelo (max_xp_at).
    #[allow(clippy::too_many_arguments)]
    fn goal_full(k: &Knowledge, p: &GearPool, level: i32, skills: &Skills, inventory: &[InventorySlot], bank: &[ItemStack], pos: (i32, i32), skip: &[String]) -> Option<GearGoal> {
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        let pt = potential_target(k, &base, &cur, p, None, pos);
        let xp = SkillXp::default();
        best_gear_goal(k, &GearCtx {
            base: &base, current: &cur, pool: p, target: pt.as_ref(), level, skills, skill_xp: &xp,
            inventory, bank, pos, skip, market: None, hunts: &HuntTable::new(),
        })
    }

    fn crafter() -> Skills { Skills { mining: 1, weaponcrafting: 1, ..Default::default() } }

    // ---- gear_plan: o que falta conseguir para vencer UM monstro ----

    fn plan_for(k: &Knowledge, p: &GearPool, level: i32, skills: &Skills, bank: &[ItemStack], mob: &Monster) -> Option<GearPlan> {
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        let xp = SkillXp::default();
        gear_plan(k, &GearPlanInput { base: &base, current: &cur, pool: p, level, skills, skill_xp: &xp, inventory: &[], bank }, mob)
    }

    fn wolf(k: &Knowledge) -> Monster { k.monster("wolf").unwrap().clone() }
    fn worn_stick() -> GearPool { pool(&[("stick", 1, Source::Worn)]) }

    #[test]
    fn a_craftable_weapon_turns_a_loss_into_a_priced_win() {
        let k = goal_world(vec![sword("copper_sword", 20, 10)]);
        let plan = plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)).expect("a espada destrava o wolf");
        assert_eq!(plan.items, vec!["copper_sword".to_string()]);
        assert!(plan.actions >= 10.0 && plan.actions < GEAR_MAX_EFFORT_ACTIONS, "{}", plan.actions);
    }

    #[test]
    fn a_chain_with_a_training_gap_includes_the_training_actions() {
        let k = deep_world(vec![sword_r("skill_sword", "weaponcrafting", 2, &[("copper_ore", 5)])]);
        let p = stick_pool();
        let trained = plan_for(&k, &p, 1, &crafter(), &[], &wolf(&k)).expect("treina e fabrica");
        let ready = Skills { mining: 1, weaponcrafting: 2, ..Default::default() };
        let direct = plan_for(&k, &p, 1, &ready, &[], &wolf(&k)).unwrap();
        assert_eq!(trained.items, vec!["skill_sword".to_string()]);
        assert!(trained.actions > direct.actions, "{} > {}", trained.actions, direct.actions);
    }

    #[test]
    fn two_pieces_are_needed_and_both_are_listed_in_order() {
        // Sozinha, nenhuma peça vence; a espada fraca e a armadura juntas vencem.
        let mut hard = mob(100, 14, [0; 4]);
        hard.code = "hard".into();
        let tile = |x, y, t: &str, c: &str| crate::world::models::MapTile { x, y, interactions: crate::world::models::MapInteractions { content: Some(crate::world::models::MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let rocks = crate::world::models::Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
            drops: vec![crate::world::models::DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] };
        let k = Knowledge::build(vec![rocks], vec![tile(2, 0, "resource", "copper_rocks"), tile(4, 0, "workshop", "weaponcrafting"), tile(1, 0, "monster", "hard")],
            vec![hard.clone()], vec![gear("stick", "weapon", &[("attack_earth", 4)]), gear("copper_ore", "resource", &[]),
            sword("copper_sword", 14, 6), craftable("iron_armor", "body_armor", &[("res_earth", 60)], 1, "weaponcrafting", 1, &[("copper_ore", 4)])]);
        let plan = plan_for(&k, &worn_stick(), 1, &crafter(), &[], &hard).expect("as duas peças");
        assert_eq!(plan.items.len(), 2, "{:?}", plan.items);
        assert!(plan.items.contains(&"copper_sword".to_string()) && plan.items.contains(&"iron_armor".to_string()));
    }

    // ---- caça de drops e progresso em luta perdida ----

    // chicken (fraco) dropa pena; wolf só cai com a espada de penas. `rate` = 1 em N.
    fn hunt_world(rate: i32, chicken_placed: bool) -> Knowledge {
        use crate::world::models::{DropRate, MapContent, MapInteractions, MapTile};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mut chicken = mob(30, 5, [0; 4]);
        chicken.code = "chicken".into();
        chicken.drops = vec![DropRate { code: "feather".into(), rate, min_quantity: 1, max_quantity: 1 }];
        let mut wolf = mob(100, 5, [0; 4]);
        wolf.code = "wolf".into();
        wolf.level = 5;
        let mut maps = vec![tile(9, 9, "monster", "wolf"), tile(4, 0, "workshop", "weaponcrafting")];
        if chicken_placed {
            maps.push(tile(1, 0, "monster", "chicken"));
        }
        Knowledge::build(vec![], maps, vec![chicken, wolf], vec![
            gear("stick", "weapon", &[("attack_earth", 4)]), gear("feather", "resource", &[]),
            craftable("feather_sword", "weapon", &[("attack_earth", 20)], 1, "weaponcrafting", 1, &[("feather", 3)]),
        ])
    }

    #[test]
    fn hunt_table_lists_only_beatable_allowed_placed_monsters() {
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        let k = hunt_world(8, true);
        let table = hunt_table(&k, &base, &cur, &worn_stick(), &|_| false);
        assert_eq!(table.get("feather").map(|h| (h.monster.as_str(), h.actions_per_unit)), Some(("chicken", 16.0)));
        assert_eq!(table.len(), 1);
        assert!(hunt_table(&k, &base, &cur, &worn_stick(), &|m| m == "chicken").is_empty(), "banido");
        assert!(hunt_table(&hunt_world(8, false), &base, &cur, &worn_stick(), &|_| false).is_empty(), "sem tile");
    }

    #[test]
    fn gear_plan_bootstraps_through_a_weaker_monsters_drop() {
        let k = hunt_world(8, true);
        let plan = plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)).expect("caça penas e faz a espada");
        assert_eq!(plan.items, vec!["feather_sword".to_string()]);
        assert!((plan.actions - 49.0).abs() < 1e-9, "3 penas × 16 + 1 craft: {}", plan.actions);
        let nowhere = hunt_world(8, false);
        assert_eq!(plan_for(&nowhere, &worn_stick(), 1, &crafter(), &[], &wolf(&nowhere)), None);
    }

    #[test]
    fn achievement_gear_ignores_the_per_piece_cap() {
        // 3 penas a 1 em 100 = 601 ações: acima dos 150 do gear comum, dentro do teto do planejador.
        let k = hunt_world(100, true);
        let plan = plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)).expect("vale para uma conquista");
        assert!(plan.actions > GEAR_MAX_EFFORT_ACTIONS);
    }

    fn brute_stats() -> (GearStats, Loadout) {
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        (GearStats { hp: HP_BASE, ..Default::default() }, cur)
    }

    #[test]
    fn a_lost_fight_prefers_the_loadout_with_more_progress_but_not_a_negligible_one() {
        let (base, cur) = brute_stats();
        let m = mob(1000, 20, [0; 4]);
        let run = |res: i32| {
            let k = kn(vec![gear("stick", "weapon", &[("attack_earth", 10)]), gear("armor", "body_armor", &[("res_earth", res)])]);
            let p = pool(&[("stick", 1, Source::Worn), ("armor", 1, Source::Inventory)]);
            best_loadout(&k, &base, HP_BASE, &cur, &p, &m).0.get(Slot::BodyArmor).to_string()
        };
        assert_eq!(run(60), "armor", "sobrevive mais: tira mais vida do monstro antes de cair");
        assert_eq!(run(2), "", "ganho desprezível não troca");
    }

    #[test]
    fn two_pieces_that_only_win_together_are_planned() {
        use crate::world::models::{DropRate, MapContent, MapInteractions, MapTile, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mut hard = mob(100, 20, [0; 4]);
        hard.code = "hard".into();
        let rocks = Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
            drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] };
        let k = Knowledge::build(vec![rocks], vec![tile(2, 0, "resource", "copper_rocks"), tile(4, 0, "workshop", "weaponcrafting"), tile(1, 0, "monster", "hard")],
            vec![hard.clone()], vec![gear("stick", "weapon", &[("attack_earth", 4)]), gear("copper_ore", "resource", &[]),
            sword("copper_sword", 14, 6), craftable("iron_armor", "body_armor", &[("res_earth", 60)], 1, "weaponcrafting", 1, &[("copper_ore", 4)])]);
        let plan = plan_for(&k, &worn_stick(), 1, &crafter(), &[], &hard).expect("nenhuma vence sozinha; juntas sim");
        assert_eq!(plan.items.len(), 2, "{:?}", plan.items);
    }

    // Poção é gasta na luta: um plano que dependa dela deixaria de vencer depois de poucas.
    #[test]
    fn a_consumable_potion_is_not_gear_for_a_plan() {
        let potion = craftable("war_potion", "utility", &[("attack_earth", 30)], 1, "weaponcrafting", 1, &[("copper_ore", 2)]);
        let k = goal_world(vec![potion]);
        assert_eq!(plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)), None, "não se fabrica poção como gear");
        let mut owned = worn_stick();
        owned.items.push(("war_potion".into(), 5, Source::Inventory));
        assert_eq!(plan_for(&k, &owned, 1, &crafter(), &[], &wolf(&k)), None, "nem as que já se tem contam");
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        assert!(!pool_beats(&k, &base, &cur, &owned, &wolf(&k)));
    }

    #[test]
    fn already_beating_the_monster_costs_nothing() {
        let k = goal_world(vec![]);
        let chicken = k.monster("chicken").unwrap().clone();
        assert_eq!(plan_for(&k, &worn_stick(), 1, &crafter(), &[], &chicken), Some(GearPlan { items: vec![], actions: 0.0 }));
    }

    #[test]
    fn no_craftable_item_helps_returns_none() {
        let k = goal_world(vec![sword("tiny_sword", 5, 2)]);
        assert_eq!(plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)), None);
    }

    #[test]
    fn items_above_the_character_level_or_conditions_are_ignored() {
        let high = craftable("high_sword", "weapon", &[("attack_earth", 30)], 10, "weaponcrafting", 1, &[("copper_ore", 5)]);
        let k = goal_world(vec![high]);
        assert_eq!(plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)), None);
        assert!(plan_for(&k, &worn_stick(), 10, &crafter(), &[], &wolf(&k)).is_some());
    }

    #[test]
    fn an_owned_piece_in_the_bank_is_free() {
        let k = goal_world(vec![sword("copper_sword", 20, 10)]);
        let mut p = worn_stick();
        p.items.push(("copper_sword".into(), 1, Source::Bank));
        let plan = plan_for(&k, &p, 1, &crafter(), &[], &wolf(&k)).expect("já tem");
        assert_eq!(plan, GearPlan { items: vec![], actions: 0.0 });
    }

    #[test]
    fn result_is_deterministic_and_capped() {
        let k = goal_world(vec![sword("copper_sword", 20, 10), sword("big_sword", 20, 30)]);
        let first = plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k));
        for _ in 0..5 {
            assert_eq!(plan_for(&k, &worn_stick(), 1, &crafter(), &[], &wolf(&k)), first);
        }
        assert!(first.unwrap().items.len() <= GEAR_PLAN_MAX_ITEMS);
    }

    #[test]
    fn gear_goal_picks_craftable_upgrade_with_best_gain_per_ingredient() {
        // Mesma espada a 10 vs 30 minérios; uma um pouco melhor custa 40 → a de 10 vence.
        let k = goal_world(vec![sword("copper_sword", 20, 10), sword("big_sword", 20, 30), sword("fancy_sword", 22, 40)]);
        let p = pool(&[("stick", 1, Source::Worn)]);
        let g = goal_for(&k, &p, 1, &crafter(), &[]).expect("espada destrava o wolf");
        assert_eq!(g.item, "copper_sword");
        assert!(g.gain >= 1.0, "destravar um monstro vale ≥ 1 (gain = {})", g.gain);
    }

    #[test]
    fn gear_goal_ignores_items_above_skill_or_level() {
        // Slice 3: lacuna de skill de craft não exclui por si só (o treino entra no esforço);
        // weaponcrafting 30 a partir de 1 custa milhares de ações de treino → acima do teto.
        let high = craftable("high_sword", "weapon", &[("attack_earth", 20)], 10, "weaponcrafting", 1, &[("copper_ore", 5)]);
        let skilled = craftable("skill_sword", "weapon", &[("attack_earth", 20)], 1, "weaponcrafting", 30, &[("copper_ore", 5)]);
        let k = goal_world(vec![high, skilled]);
        let p = pool(&[("stick", 1, Source::Worn)]);
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &[]), None);
        // Controle: com nível 10 e weaponcrafting 30 ambos viram candidatos.
        let pro = Skills { mining: 1, weaponcrafting: 30, ..Default::default() };
        assert!(goal_for(&k, &p, 10, &pro, &[]).is_some());
    }

    #[test]
    fn gear_goal_none_when_no_craftable_improves() {
        // Pior que o graveto → nenhum ganho.
        let k = goal_world(vec![sword("weak_sword", 3, 2)]);
        let p = pool(&[("stick", 1, Source::Worn)]);
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &[]), None);
        // Já possuída (no banco) → não fabrica de novo.
        let k = goal_world(vec![sword("copper_sword", 20, 10)]);
        let owned = pool(&[("stick", 1, Source::Worn), ("copper_sword", 1, Source::Bank)]);
        assert_eq!(goal_for(&k, &owned, 1, &crafter(), &[]), None);
        // Ingrediente sem fonte crua nem posse (cadeia de 2 níveis) → fora.
        let deep = craftable("bar_sword", "weapon", &[("attack_earth", 20)], 1, "weaponcrafting", 1, &[("copper_bar", 6)]);
        let k = goal_world(vec![deep]);
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &[]), None);
        // ...mas com as barras no inventário a receita é de 1 nível de novo.
        let bars = vec![InventorySlot { slot: 0, code: "copper_bar".into(), quantity: 6 }];
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &bars).map(|g| g.item), Some("bar_sword".to_string()));
    }

    fn drop(code: &str, rate: i32, min: i32, max: i32) -> crate::world::models::DropRate {
        crate::world::models::DropRate { code: code.into(), rate, min_quantity: min, max_quantity: max }
    }

    fn ring(code: &str, ings: &[(&str, i32)]) -> Item {
        craftable(code, "ring", &[("attack_earth", 20)], 1, "weaponcrafting", 1, ings)
    }

    // Mundo com DOIS monstros nível 5 em cantos opostos: wolf resiste a fogo, spider a terra.
    // A espada de terra destrava só o wolf; a de fogo, só a spider. Mesmo custo.
    fn twin_world() -> Knowledge {
        use crate::world::models::{MapContent, MapInteractions, MapTile, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mut chicken = mob(30, 5, [0; 4]);
        chicken.code = "chicken".into();
        let mut wolf = mob(100, 5, [80, 0, 0, 0]);
        wolf.code = "wolf".into();
        wolf.level = 5;
        let mut spider = mob(100, 5, [0, 80, 0, 0]);
        spider.code = "spider".into();
        spider.level = 5;
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1, drops: vec![drop("copper_ore", 1, 1, 1)] }],
            vec![tile(1, 0, "monster", "chicken"), tile(20, 0, "monster", "wolf"), tile(-20, 0, "monster", "spider"),
                 tile(2, 0, "resource", "copper_rocks"), tile(4, 0, "workshop", "weaponcrafting")],
            vec![chicken, wolf, spider],
            vec![gear("stick", "weapon", &[("attack_earth", 4)]), gear("copper_ore", "resource", &[]),
                 sword("earth_sword", 20, 10),
                 craftable("fire_sword", "weapon", &[("attack_fire", 20)], 1, "weaponcrafting", 1, &[("copper_ore", 10)])],
        )
    }

    #[test]
    fn gear_goal_is_independent_of_position() {
        let p = pool(&[("stick", 1, Source::Worn)]);
        // Mundo comum: mesma meta de qualquer ponto do mapa.
        let k = goal_world(vec![sword("copper_sword", 20, 10), sword("big_sword", 20, 30)]);
        let here = goal_at(&k, &p, 1, &crafter(), &[], (0, 0), &[]);
        assert!(here.is_some());
        for pos in [(9, 9), (2, 0), (-30, 40)] {
            assert_eq!(goal_at(&k, &p, 1, &crafter(), &[], pos, &[]), here, "pos {pos:?}");
        }
        // Dois monstros de mesmo nível: andar entre eles não alterna espada ↔ espada.
        let k = twin_world();
        let near_wolf = goal_at(&k, &p, 1, &crafter(), &[], (19, 0), &[]).expect("alguma espada destrava um nv 5");
        let near_spider = goal_at(&k, &p, 1, &crafter(), &[], (-19, 0), &[]).unwrap();
        assert_eq!(near_wolf, near_spider);
    }

    #[test]
    fn cost_uses_drop_rate() {
        // Gema 1-em-10, 1–3 por coleta (média 2): 3 gemas ≈ 3 × 10 / 2 = 15 coletas + 1 craft.
        let k = goal_world_with(vec![ring("gem_ring", &[("gem", 3)])], vec![drop("gem", 10, 1, 3)]);
        let xp = SkillXp::default();
        let eff = |inventory: &[InventorySlot], bank: &[ItemStack]| {
            chain_effort(&k, &crafter(), &xp, &Owned { inventory, bank }, "gem_ring").unwrap().effort
        };
        assert!((eff(&[], &[]) - 16.0).abs() < 1e-9);
        // O que já está no inventário (ou no banco) não custa: falta 1 gema → 5 + 1.
        let one = vec![InventorySlot { slot: 0, code: "gem".into(), quantity: 2 }];
        assert!((eff(&one, &[]) - 6.0).abs() < 1e-9);
        assert!((eff(&[], &[ItemStack { code: "gem".into(), quantity: 2 }]) - 6.0).abs() < 1e-9);
        // Na escolha: 2 gemas raras (1-em-20 → 41 ações) perdem para 5 minérios comuns (6),
        // embora a QUANTIDADE crua de ingredientes seja menor.
        let k = goal_world_with(vec![sword("ore_sword", 20, 5),
            craftable("gem_sword", "weapon", &[("attack_earth", 20)], 1, "weaponcrafting", 1, &[("rare_gem", 2)])],
            vec![drop("rare_gem", 20, 1, 1)]);
        let p = pool(&[("stick", 1, Source::Worn)]);
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &[]).map(|g| g.item), Some("ore_sword".to_string()));
    }

    #[test]
    fn high_rarity_ingredient_makes_goal_too_expensive() {
        // 2 rubis a 1-em-500 ≈ 1000 coletas: acima de GEAR_MAX_EFFORT_ACTIONS → não é meta.
        let k = goal_world_with(vec![ring("ruby_ring", &[("ruby", 2)])], vec![drop("ruby", 500, 1, 1)]);
        let p = pool(&[("stick", 1, Source::Worn)]);
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &[]), None);
    }

    #[test]
    fn common_ingredient_stays_a_goal() {
        let k = goal_world(vec![ring("copper_ring", &[("copper_ore", 2)])]);
        let p = pool(&[("stick", 1, Source::Worn)]);
        assert_eq!(goal_for(&k, &p, 1, &crafter(), &[]).map(|g| g.item), Some("copper_ring".to_string()));
        // Item no skip-list (falhou ao vivo) sai da escolha.
        assert_eq!(goal_at(&k, &p, 1, &crafter(), &[], (0, 0), &["copper_ring".to_string()]), None);
    }

    // --- Slice 3: metas com cadeias profundas e treino ---

    // goal_world + workshop de mining (barras), um 2º workshop de armas LONGE (testa que o
    // tile do treino não depende de `pos`), workshop de gearcrafting sem nenhuma receita
    // treinável, ferro (mining 5) e a adaga de treino (weaponcrafting 1, pior que o graveto).
    fn deep_world(mut items: Vec<Item>) -> Knowledge {
        use crate::world::models::{MapContent, MapInteractions, MapTile, Resource};
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        let mut chicken = mob(30, 5, [0; 4]);
        chicken.code = "chicken".into();
        let mut wolf = mob(100, 5, [0; 4]);
        wolf.code = "wolf".into();
        wolf.level = 5;
        items.push(gear("stick", "weapon", &[("attack_earth", 4)]));
        items.push(gear("copper_ore", "resource", &[]));
        items.push(gear("iron_ore", "resource", &[]));
        items.push(craftable("copper_bar", "resource", &[], 1, "mining", 1, &[("copper_ore", 3)]));
        items.push(sword("training_dagger", 1, 1));
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1, drops: vec![drop("copper_ore", 1, 1, 1)] },
                 Resource { code: "iron_rocks".into(), skill: "mining".into(), level: 5, drops: vec![drop("iron_ore", 1, 1, 1)] }],
            vec![tile(1, 0, "monster", "chicken"), tile(9, 9, "monster", "wolf"),
                 tile(2, 0, "resource", "copper_rocks"), tile(3, 0, "resource", "iron_rocks"),
                 tile(4, 0, "workshop", "weaponcrafting"), tile(-50, -50, "workshop", "weaponcrafting"),
                 tile(5, 0, "workshop", "mining"), tile(6, 0, "workshop", "gearcrafting")],
            vec![chicken, wolf], items,
        )
    }

    // Espada de 20 earth (destrava o wolf) com receita arbitrária.
    fn sword_r(code: &str, skill: &str, skill_lvl: i32, ings: &[(&str, i32)]) -> Item {
        craftable(code, "weapon", &[("attack_earth", 20)], 1, skill, skill_lvl, ings)
    }

    fn stick_pool() -> GearPool { pool(&[("stick", 1, Source::Worn)]) }

    #[test]
    fn depth2_gear_becomes_a_goal() {
        // bar_sword = 2 barras; barra = 3 minérios (mining 1). Esforço: 1 + 2 crafts de barra
        // + 6 coletas = 9 — cadeia de 2 níveis que a slice 2 recusava.
        let k = deep_world(vec![sword_r("bar_sword", "weaponcrafting", 1, &[("copper_bar", 2)])]);
        let g = goal_for(&k, &stick_pool(), 1, &crafter(), &[]).expect("cadeia funda resolvível vira meta");
        assert_eq!(g.item, "bar_sword");
        assert!((g.effort - 9.0).abs() < 1e-9, "effort = {}", g.effort);
        assert_eq!((g.blocked_by, g.train), (None, None));
        // Barra no BANCO conta (o resolvedor saca em vez de refazer): 1 + 1 craft + 3 coletas.
        let bank = vec![ItemStack { code: "copper_bar".into(), quantity: 1 }];
        let g = goal_full(&k, &stick_pool(), 1, &crafter(), &[], &bank, (0, 0), &[]).unwrap();
        assert!((g.effort - 5.0).abs() < 1e-9, "effort = {}", g.effort);
    }

    #[test]
    fn skill_gated_gear_is_goal_when_training_fits_effort_cap() {
        // weaponcrafting 2 exigido, personagem tem 1: treino pela adaga (61 XP / 2 ações)
        // ≈ 150 / 30.5 ≈ 5 ações + cadeia 6 → bem abaixo do teto.
        let k = deep_world(vec![sword_r("skill_sword", "weaponcrafting", 2, &[("copper_ore", 5)])]);
        let g = goal_for(&k, &stick_pool(), 1, &crafter(), &[]).expect("lacuna treinável dentro do teto");
        assert_eq!(g.item, "skill_sword");
        assert_eq!(g.blocked_by, Some(("weaponcrafting".to_string(), 2)));
        let t = g.train.expect("plano de treino da lacuna");
        assert_eq!(t.skill, "weaponcrafting");
        assert_eq!(t.action, crate::brain::training::TrainAction::Craft { item: "training_dagger".into(), tile: (4, 0) });
        // Lacuna de skill de COLETA (iron_ore exige mining 3) também é treinável.
        let k = deep_world(vec![sword_r("iron_sword", "weaponcrafting", 1, &[("iron_ore", 2)])]);
        let g = goal_for(&k, &stick_pool(), 1, &Skills { mining: 3, ..crafter() }, &[]).expect("treino de mining 3→5 cabe no teto");
        assert_eq!(g.blocked_by, Some(("mining".to_string(), 5)));
        assert_eq!(g.train.map(|t| t.skill), Some("mining".to_string()));
    }

    #[test]
    fn training_cost_sums_xp_per_level_and_drops_goal_at_start() {
        // Review final (I2): o XP por coleta CAI com o nível da skill (copper_rocks: 13/9/8/7 XP com
        // mining 1/2/3/4 — fixture + modelo). Mining 1→5 custa 150/13 + 250/9 + 350/8 + 450/7 ≈ 147.4
        // coletas, não 1200/13 ≈ 92.3. iron_sword (cadeia 3 + treino 147.4 > 150) sai JÁ no início,
        // em vez de virar meta e estourar o teto no meio do treino.
        let k = deep_world(vec![sword_r("iron_sword", "weaponcrafting", 1, &[("iron_ore", 2)])]);
        assert_eq!(goal_for(&k, &stick_pool(), 1, &crafter(), &[]), None);
        // GearGoal.effort usa a soma por nível: mine_sword (craft de mining 3, 5 minérios).
        let k = deep_world(vec![sword_r("mine_sword", "mining", 3, &[("copper_ore", 5)])]);
        let g = goal_for(&k, &stick_pool(), 1, &crafter(), &[]).expect("mining 1→3 cabe");
        let train = 150.0 / 13.0 + 250.0 / 9.0;
        assert!((g.effort - (6.0 + train)).abs() < 1e-9, "effort = {}", g.effort);
        // Consistência: o custo estimado só cai conforme a skill sobe (nunca cruza o teto no meio).
        let k = deep_world(vec![sword_r("deep_sword", "mining", 5, &[("copper_ore", 1)])]);
        let xp = SkillXp::default();
        let none: (&[InventorySlot], &[ItemStack]) = (&[], &[]);
        let mut last = f64::INFINITY;
        for lv in 1..5 {
            let s = Skills { mining: lv, ..crafter() };
            let e = chain_effort(&k, &s, &xp, &Owned { inventory: none.0, bank: none.1 }, "deep_sword").unwrap().effort;
            assert!(e < last, "nível {lv}: {e} ≥ {last}");
            last = e;
        }
    }

    #[test]
    fn skill_gated_gear_dropped_when_training_exceeds_cap() {
        // weaponcrafting 10: (150 + Σ max_xp 2..9 = 4950 XP) / XP-por-ação de cada nível ≥ 162 ações > 150.
        let k = deep_world(vec![sword_r("far_sword", "weaponcrafting", 10, &[("copper_ore", 5)])]);
        assert_eq!(goal_for(&k, &stick_pool(), 1, &crafter(), &[]), None);
        // Controle: weaponcrafting 3 ((150 + 250) / 30.5 ≈ 13 ações) cabe.
        let k = deep_world(vec![sword_r("near_sword", "weaponcrafting", 3, &[("copper_ore", 5)])]);
        assert!(goal_for(&k, &stick_pool(), 1, &crafter(), &[]).is_some());
        // Lacuna sem NENHUMA atividade que treine a skill (gearcrafting sem receita ≤ nível) → fora.
        let k = deep_world(vec![sword_r("gc_sword", "gearcrafting", 2, &[("copper_ore", 5)])]);
        let s = Skills { gearcrafting: 1, ..crafter() };
        assert_eq!(goal_for(&k, &stick_pool(), 1, &s, &[]), None);
    }

    #[test]
    fn goal_includes_training_actions_in_effort() {
        let k = deep_world(vec![sword_r("skill_sword", "weaponcrafting", 2, &[("copper_ore", 5)])]);
        // Sem lacuna: só a cadeia (1 craft + 5 coletas).
        let ok = Skills { weaponcrafting: 2, ..crafter() };
        let g = goal_for(&k, &stick_pool(), 1, &ok, &[]).unwrap();
        assert!((g.effort - 6.0).abs() < 1e-9);
        // Com lacuna: cadeia + ações de treino do plano.
        let g = goal_for(&k, &stick_pool(), 1, &crafter(), &[]).unwrap();
        let t = g.train.clone().unwrap();
        assert!(t.actions_to_target > 0.0);
        assert!((g.effort - (6.0 + t.actions_to_target)).abs() < 1e-9, "effort = {}", g.effort);
        // Na escolha: espada SEM lacuna de 7 minérios (8 ações) vence a com lacuna de 5 (6 + ~5),
        // embora a cadeia desta seja menor — o treino pesa no ratio.
        let k = deep_world(vec![sword_r("skill_sword", "weaponcrafting", 2, &[("copper_ore", 5)]),
                                sword_r("plain_sword", "weaponcrafting", 1, &[("copper_ore", 7)])]);
        assert_eq!(goal_for(&k, &stick_pool(), 1, &crafter(), &[]).map(|g| g.item), Some("plain_sword".to_string()));
    }

    #[test]
    fn unresolvable_item_never_a_goal() {
        // Ingrediente sem fonte; receita cujo workshop não existe no mapa (cooking).
        let k = deep_world(vec![sword_r("myst_sword", "weaponcrafting", 1, &[("mystery_ore", 1)]),
                                sword_r("cook_sword", "cooking", 1, &[("copper_ore", 1)])]);
        let s = Skills { cooking: 1, ..crafter() };
        assert_eq!(goal_for(&k, &stick_pool(), 1, &s, &[]), None);
        let xp = SkillXp::default();
        let none = Owned { inventory: &[], bank: &[] };
        assert!(chain_effort(&k, &s, &xp, &none, "myst_sword").is_none());
        assert!(chain_effort(&k, &s, &xp, &none, "cook_sword").is_none());
    }

    #[test]
    fn goal_choice_independent_of_position() {
        // Meta com lacuna (treino pela adaga): dois workshops de armas, um em (4,0) e outro em
        // (-50,-50). A meta — inclusive o tile do plano de treino — não muda com a posição.
        let k = deep_world(vec![sword_r("skill_sword", "weaponcrafting", 2, &[("copper_ore", 5)]),
                                sword_r("bar_sword", "weaponcrafting", 1, &[("copper_bar", 4)])]);
        let p = stick_pool();
        let here = goal_at(&k, &p, 1, &crafter(), &[], (0, 0), &[]);
        assert!(here.as_ref().is_some_and(|g| g.train.is_some()), "{here:?}");
        for pos in [(-49, -49), (9, 9), (5, 0), (-30, 40)] {
            assert_eq!(goal_at(&k, &p, 1, &crafter(), &[], pos, &[]), here, "pos {pos:?}");
        }
    }

    // --- Slice 4 (Task 3): mercado no esforço da meta ---

    #[test]
    fn effort_drops_when_buy_wins_and_goal_enters_cap() {
        use crate::world::market::Market;
        use crate::world::models::NpcItem;
        use crate::world::resolver::MarketCtx;
        use std::collections::HashMap;
        // bar_sword = 40 barras; barra = 3 minérios: 1 + 40 crafts + 120 coletas = 161 > 150 → fora.
        let k = deep_world(vec![sword_r("bar_sword", "weaponcrafting", 1, &[("copper_bar", 40)])]);
        assert_eq!(goal_for(&k, &stick_pool(), 1, &crafter(), &[]), None);
        // Barra a 2 ouro no NPC: comprar 40 = 1 + 80 = 81 ações (contra 160 fabricando) → 82 ≤ 150.
        let npc = NpcItem { code: "copper_bar".into(), npc: "merchant".into(), currency: "gold".into(), buy_price: Some(2), sell_price: None };
        let m = Market::build(&[], &[npc], &HashMap::new(), "me", None, &HashMap::from([("merchant".to_string(), (7, 7))]));
        let mc = MarketCtx { market: &m, gold: 1_000, spent_today: 0 };
        let base = GearStats { hp: HP_BASE, ..Default::default() };
        let mut cur = Loadout::default();
        cur.set(Slot::Weapon, "stick".into());
        let p = stick_pool();
        let xp = SkillXp::default();
        let goal_at_pos = |pos: (i32, i32), market: Option<&MarketCtx>| {
            let pt = potential_target(&k, &base, &cur, &p, None, pos);
            best_gear_goal(&k, &GearCtx {
                hunts: &HuntTable::new(),
                base: &base, current: &cur, pool: &p, target: pt.as_ref(), level: 1, skills: &crafter(), skill_xp: &xp,
                inventory: &[], bank: &[], pos, skip: &[], market,
            })
        };
        assert_eq!(goal_at_pos((0, 0), None), None);
        let g = goal_at_pos((0, 0), Some(&mc)).expect("comprar as barras põe a meta sob o teto");
        assert_eq!(g.item, "bar_sword");
        assert!((g.effort - 82.0).abs() < 1e-9, "effort = {}", g.effort);
        // A escolha continua independente da posição.
        for pos in [(-49, -49), (9, 9), (7, 7)] {
            assert_eq!(goal_at_pos(pos, Some(&mc)), Some(g.clone()), "pos {pos:?}");
        }
        // Sem ouro acima da reserva: volta ao esforço de fabricar (fora do teto).
        let poor = MarketCtx { market: &m, gold: 300, spent_today: 0 };
        assert_eq!(goal_at_pos((0, 0), Some(&poor)), None);
    }
}
